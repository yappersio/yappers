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
/// -- here the next free odd code (77 is `CREATION_BUCKET_OPENED`), as an
/// older build reads 69 or 71 -- stores
/// the record without effect and keeps every member's standing.
#[test]
fn an_older_build_stores_a_moderation_pack_record_without_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 464, member_bits());
    let (member, third) = join_both(&mut story);
    let (unknown, input) = unknown_record(&mut story, 79, vec![member, third]);
    let mut inputs = story.inputs();
    inputs.push(input);
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, unknown),
        no_effect(ScopedRejectReason::UnknownToThisBuild)
    );
    assert_eq!(evaluator.membership(MEMBER), Some(member));
    assert!(evaluator.state().moderation().is_empty());
}

/// `author`'s `THREAD_CREATED` in `channel`.
fn thread_record(
    story: &mut Story<'_>,
    author: usize,
    channel: RoomChannelId,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    use hub_core::room_scoped_control::{
        RoomThreadCreatedAction, ThreadAutoArchive, ThreadTags, ThreadTitle,
    };
    story.tick();
    let action = RoomThreadCreatedAction {
        version: WireVersion::new(),
        anchor: RoomOperationId::from_bytes([7; 32]),
        title: ThreadTitle::new("Thread".to_string()).unwrap(),
        auto_archive: ThreadAutoArchive::DAY,
        tags: ThreadTags::default(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::thread_created(&action).unwrap();
    story.channel_record(author, channel, &control, parents)
}

/// What one `THREAD_UPDATED` sets.
#[derive(Default)]
struct ThreadChange {
    title: Option<&'static str>,
    archived: Option<bool>,
    locked: Option<bool>,
    hidden: Option<bool>,
}

/// `author`'s `THREAD_UPDATED` of `thread` in `channel`.
fn thread_update(
    story: &mut Story<'_>,
    author: usize,
    channel: RoomChannelId,
    thread: RoomOperationId,
    change: ThreadChange,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    use hub_core::room_scoped_control::{RoomThreadUpdatedAction, ThreadTitle};
    story.tick();
    let action = RoomThreadUpdatedAction {
        version: WireVersion::new(),
        thread_id: thread,
        title: change
            .title
            .map(|title| ThreadTitle::new(title.to_string()).unwrap()),
        archived: change.archived,
        locked: change.locked,
        hidden: change.hidden,
        auto_archive: None,
        tags: None,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::thread_updated(&action).unwrap();
    story.channel_record(author, channel, &control, parents)
}

fn rename(title: &'static str) -> ThreadChange {
    ThreadChange {
        title: Some(title),
        ..ThreadChange::default()
    }
}

/// A channel every member reads and writes, the owner creates. Returns the
/// channel and the grant.
fn open_channel(story: &mut Story<'_>) -> (RoomChannelId, RoomOperationId) {
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    (channel, grant)
}

/// A thread's creator without `manage_threads` changes its own open thread,
/// but nothing of one that is locked or hidden as its record had seen it --
/// neither its title nor reopening it -- until a moderator lifts that; an
/// update concurrent with the lock, which had not seen it, stands. The same
/// in every order.
#[test]
fn a_creator_changes_no_thread_it_had_seen_locked_or_hidden() {
    let cast = cast();
    let bits = member_bits().union(RoomPermissions::CREATE_THREADS);
    let mut story = Story::new(&cast, 470, bits);
    join_both(&mut story);
    let (channel, grant) = open_channel(&mut story);
    // Thread A, MEMBER's: locked, renamed concurrently, refused while
    // locked, renamed again once unlocked, refused once hidden. A refused
    // record ends its device chain, which nothing then rests on.
    let thread = thread_record(&mut story, 2, channel, vec![grant]);
    let open_rename = thread_update(&mut story, 2, channel, thread, rename("A"), vec![thread]);
    let lock = ThreadChange {
        locked: Some(true),
        ..ThreadChange::default()
    };
    let lock = thread_update(&mut story, 0, channel, thread, lock, vec![open_rename]);
    let concurrent = thread_update(
        &mut story,
        3,
        channel,
        thread,
        rename("B"),
        vec![open_rename],
    );
    let locked_rename = thread_update(
        &mut story,
        3,
        channel,
        thread,
        rename("C"),
        vec![lock, concurrent],
    );
    let unlock = ThreadChange {
        locked: Some(false),
        ..ThreadChange::default()
    };
    let unlock = thread_update(&mut story, 0, channel, thread, unlock, vec![lock]);
    let unlocked_rename = thread_update(&mut story, 2, channel, thread, rename("D"), vec![unlock]);
    let hide = ThreadChange {
        hidden: Some(true),
        ..ThreadChange::default()
    };
    let hide = thread_update(&mut story, 0, channel, thread, hide, vec![unlocked_rename]);
    let hidden_rename = thread_update(&mut story, 2, channel, thread, rename("E"), vec![hide]);
    // Thread B, THIRD's: a moderator archives and locks it; its creator
    // cannot reopen it.
    let other = thread_record(&mut story, 4, channel, vec![grant]);
    let close = ThreadChange {
        archived: Some(true),
        locked: Some(true),
        ..ThreadChange::default()
    };
    let close = thread_update(&mut story, 0, channel, other, close, vec![other, hide]);
    let reopen = ThreadChange {
        archived: Some(false),
        ..ThreadChange::default()
    };
    let locked_reopen = thread_update(&mut story, 4, channel, other, reopen, vec![close]);

    let evaluator = assert_order_independent(&story, 470);
    for effective in [
        thread,
        open_rename,
        lock,
        concurrent,
        unlock,
        unlocked_rename,
        hide,
        other,
        close,
    ] {
        assert_eq!(verdict(&evaluator, effective), GovernanceVerdict::Effective);
    }
    for refused in [locked_rename, locked_reopen, hidden_rename] {
        assert_eq!(
            verdict(&evaluator, refused),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::ThreadPermissionDenied,
            ))
        );
    }
    let governance = evaluator.state();
    let shown = governance.thread(channel, thread).unwrap();
    assert_eq!(shown.title.as_str(), "D");
    assert!(shown.hidden && !shown.locked);
}

/// A timed-out member's thread records -- a new thread, or a change to its
/// own -- signed while the timeout lasts have no effect; what it signed
/// before the timeout, and after a lift, stands. Judged by signed time in
/// every order, a timeout arriving after the records included.
#[test]
fn a_timed_out_members_thread_records_have_no_effect() {
    let cast = cast();
    let bits = member_bits().union(RoomPermissions::CREATE_THREADS);
    let mut story = Story::new(&cast, 471, bits);
    join_both(&mut story);
    let (channel, grant) = open_channel(&mut story);
    let before = thread_record(&mut story, 4, channel, vec![grant]);
    // Past the allowed skew after the thread.
    story.builder.step += PHASE;
    let until = story.builder.clock() + 3_600_000;
    let timeout = timeout_record(&mut story, 0, THIRD, until, vec![]);
    let during = thread_record(&mut story, 4, channel, vec![before]);
    let during_update = thread_update(&mut story, 4, channel, before, rename("X"), vec![during]);
    // A lift signed within the skew of a record would be in force for it.
    story.builder.step += PHASE;
    let lift = timeout_record(&mut story, 0, THIRD, 0, vec![timeout]);
    let after = thread_record(&mut story, 4, channel, vec![during_update]);
    let after_update = thread_update(&mut story, 4, channel, before, rename("Y"), vec![after]);

    let evaluator = assert_order_independent(&story, 471);
    for effective in [before, timeout, lift, after, after_update] {
        assert_eq!(verdict(&evaluator, effective), GovernanceVerdict::Effective);
    }
    for covered in [during, during_update] {
        assert_eq!(
            verdict(&evaluator, covered),
            no_effect(ScopedRejectReason::AuthorTimedOut)
        );
    }
    let governance = evaluator.state();
    assert!(governance.thread(channel, during).is_none());
    assert_eq!(
        governance.thread(channel, before).unwrap().title.as_str(),
        "Y"
    );
}

/// Swarm 2026-12-05: a timeout never reaches back. Thread records its
/// subject signed moments before the timeout -- well within the allowed
/// skew, from a past that does not hold it -- stay in effect in every
/// order; what it signs after the timeout has none.
#[test]
fn a_timeout_leaves_thread_records_signed_just_before_it() {
    let cast = cast();
    let bits = member_bits().union(RoomPermissions::CREATE_THREADS);
    let mut story = Story::new(&cast, 473, bits);
    join_both(&mut story);
    let (channel, grant) = open_channel(&mut story);
    let just_before = thread_record(&mut story, 4, channel, vec![grant]);
    let renamed = thread_update(
        &mut story,
        4,
        channel,
        just_before,
        rename("Z"),
        vec![just_before],
    );
    let until = story.builder.clock() + 60_000;
    let timeout = timeout_record(&mut story, 0, THIRD, until, vec![]);
    let during = thread_record(&mut story, 4, channel, vec![renamed]);

    let evaluator = assert_order_independent(&story, 473);
    for effective in [just_before, renamed, timeout] {
        assert_eq!(verdict(&evaluator, effective), GovernanceVerdict::Effective);
    }
    assert_eq!(
        verdict(&evaluator, during),
        no_effect(ScopedRejectReason::AuthorTimedOut)
    );
    let governance = evaluator.state();
    assert_eq!(
        governance
            .thread(channel, just_before)
            .unwrap()
            .title
            .as_str(),
        "Z"
    );
}

/// The judgments that inserting each of `renames` creator renames of one
/// thread costs, one at a time after everything before it, summed.
fn thread_rename_judgments(renames: usize) -> u64 {
    let cast = cast();
    let bits = member_bits().union(RoomPermissions::CREATE_THREADS);
    let mut story = Story::new(&cast, 472, bits);
    join_both(&mut story);
    let (channel, grant) = open_channel(&mut story);
    let thread = thread_record(&mut story, 2, channel, vec![grant]);
    let lock = ThreadChange {
        locked: Some(false),
        ..ThreadChange::default()
    };
    let lock = thread_update(&mut story, 0, channel, thread, lock, vec![thread]);
    let mut last = lock;
    let mut ids = Vec::with_capacity(renames);
    for _ in 0..renames {
        last = thread_update(&mut story, 2, channel, thread, rename("R"), vec![last]);
        ids.push(last);
    }
    let inputs = story.inputs();
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let mut pending = Vec::new();
    let mut judgments = 0;
    for input in inputs {
        if !ids.contains(&input.operation.unsigned.operation_id) {
            pending.push(input);
            continue;
        }
        let report = evaluator.insert(std::mem::take(&mut pending));
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        let before = evaluator.judgments();
        let report = evaluator.insert(vec![input]);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        judgments += evaluator.judgments() - before;
    }
    for id in &ids {
        assert_eq!(verdict(&evaluator, *id), GovernanceVerdict::Effective);
    }
    judgments
}

/// No super-linear governance: a creator's rename reads only the thread's
/// lock and hide writes, never its every update, so twice the renames cost
/// about twice the judgments.
#[test]
fn creator_renames_of_one_thread_cost_linear_judgments() {
    let few = thread_rename_judgments(100);
    let many = thread_rename_judgments(200);
    eprintln!("thread rename judgments, 100 and 200 renames: {few} {many}");
    assert!(
        many * 2 <= few * 5,
        "thread rename judgments grew faster than 2.5x: {few} -> {many}"
    );
}

/// GOV-01: FOURTH joins honestly. Much later a `manage_space` holder signs a lockdown whose
/// causal parents leave that join out. A later guard that has seen both the lagging guard and
/// the join, and does not refuse it by its own values, takes the refusal back.
#[test]
fn a_lagging_lockdown_voids_no_honest_join_for_good() {
    let cast = cast_with_fourth();
    let mut story = Story::new(
        &cast,
        9_101,
        member_bits()
            .union(RoomPermissions::INVITE)
            .union(RoomPermissions::MANAGE_SPACE),
    );
    let (member, third) = join_both(&mut story);
    let invite = invite_under(&mut story, 0, FOURTH, 0, vec![member, third]);
    let joined = story.accept(5, invite, vec![invite]);
    assert_eq!(evaluate(&story.inputs()).membership(FOURTH), Some(joined));

    // Well past the allowed skew: the join is old news.
    story.builder.step += PHASE;
    // MEMBER (device 2) names only the invite, never the join it has long held.
    let lagging = guard_record(&mut story, 2, true, 0, vec![invite]);
    story.builder.step += PHASE;
    let lifted = guard_record(&mut story, 0, false, 0, vec![lagging, joined]);

    let evaluator = assert_order_independent(&story, 9_101);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, lagging, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(&evaluator, &state, lifted, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(&evaluator, &state, joined, GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(FOURTH), Some(joined));
}

/// GOV-01a: after a handover to THIRD, a lagging lockdown by another `manage_space` holder
/// that had not seen THIRD's join leaves the new owner's own join, and its ownership, alone.
#[test]
fn a_lagging_lockdown_leaves_the_heirs_join_alone() {
    let cast = cast_with_fourth();
    let mut story = Story::new(
        &cast,
        9_102,
        member_bits()
            .union(RoomPermissions::INVITE)
            .union(RoomPermissions::MANAGE_SPACE),
    );
    let (member, third) = join_both(&mut story);
    story.builder.step += PHASE;
    let handover = story.hand_over(0, 4, THIRD, third, vec![third]);
    story.builder.step += PHASE;
    let lagging = guard_record(&mut story, 2, true, 0, vec![member]);
    // The fold oracle does not model the handover shield (as it models no
    // onboarding): the evaluator alone, in every order.
    let evaluator = assert_order_independent(&story, 9_102);
    for effective in [lagging, handover, third] {
        assert_eq!(verdict(&evaluator, effective), GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.owner(), Some(THIRD));
    assert_eq!(evaluator.membership(THIRD), Some(third));
}

/// GOV-06: a guard may raise the invite generation by one step only; one jumping to the last
/// generation has no effect, so a later lockdown still kills the invites minted before it.
#[test]
fn a_guard_at_the_last_generation_leaves_no_raise_for_a_lockdown() {
    let cast = cast_with_fourth();
    let mut story = Story::new(
        &cast,
        9_401,
        member_bits()
            .union(RoomPermissions::INVITE)
            .union(RoomPermissions::MANAGE_SPACE),
    );
    let (member, third) = join_both(&mut story);
    let jumped = guard_record(&mut story, 2, false, u32::MAX, vec![member, third]);
    story.builder.step += PHASE;
    let invite = invite_under(&mut story, 0, FOURTH, u32::MAX, vec![jumped]);
    story.builder.step += PHASE;
    let lockdown = guard_record(&mut story, 0, true, 1, vec![invite]);
    story.builder.step += PHASE;
    let lifted = guard_record(&mut story, 0, false, 1, vec![lockdown]);
    let joined = story.accept(5, invite, vec![invite, lifted]);
    let evaluator = assert_order_independent(&story, 9_401);
    let state = fold(&story);
    assert!(!verdict(&evaluator, jumped).is_effective());
    for effective in [lockdown, lifted] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        joined,
        no_effect(ScopedRejectReason::InviteFromBeforeLockdown),
    );
    assert_eq!(evaluator.membership(FOURTH), None);
}

fn onboarding_on() -> RoomScopedControlAction {
    use hub_core::room_onboarding::RoomOnboardingSetAction;
    RoomScopedControlAction::onboarding_set(&RoomOnboardingSetAction {
        version: WireVersion::new(),
        enabled: true,
        required_version: 1,
        applies_from_ms: 0,
        welcome: BoundedString::new("Welcome".to_owned()).unwrap(),
        rules: BoundedVec::new(Vec::new()).unwrap(),
        questions: BoundedVec::new(Vec::new()).unwrap(),
        self_roles: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

/// GOV-10: an Admin's onboarding version is never dated before its author's own previous
/// record: one backdated past it is refused, and THIRD's invite from between the two and
/// FOURTH's join through it keep their effect.
#[test]
fn an_onboarding_version_reaches_back_no_further_than_its_chain() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 9_901, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, MEMBER, member, vec![member, third]);
    let claimed = story.builder.step;
    story.builder.step += PHASE;
    let invite = story.invite(4, FOURTH, vec![third]);
    let joined = story.accept(5, invite, vec![invite]);
    // MEMBER's own chain moves on after the invite.
    let own = invite_under(
        &mut story,
        2,
        AccountId::from_bytes([0xb7; 32]),
        0,
        vec![appointment],
    );
    let now = story.builder.step;
    story.builder.step = claimed;
    story.tick();
    let backdated = story.space_record(2, &onboarding_on(), vec![appointment]);
    story.builder.step = now;
    let evaluator = assert_order_independent(&story, 9_901);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, own, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        backdated,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ClockBeforeParent,
        )),
    );
    assert_eq!(verdict(&evaluator, invite), GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(FOURTH), Some(joined));
}

/// GOV-10, GOV-01: the owner voids a backdated onboarding version of an Admin and a lagging
/// guard that raised the invite generation over a join it had not seen: what they held
/// stands again.
#[test]
fn the_owner_voids_a_reaching_back_onboarding_version_and_guard() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 9_902, member_bits().union(RoomPermissions::INVITE));
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, MEMBER, member, vec![member, third]);
    let claimed = story.builder.step;
    story.builder.step += PHASE;
    let invite = story.invite(4, FOURTH, vec![third]);
    let joined = story.accept(5, invite, vec![invite]);
    let now = story.builder.step;
    story.builder.step = claimed;
    story.tick();
    let backdated = story.space_record(2, &onboarding_on(), vec![appointment]);
    story.builder.step = now + PHASE;
    let held = evaluate(&story.inputs());
    assert_eq!(verdict(&held, backdated), GovernanceVerdict::Effective);
    let raise = guard_record(&mut story, 2, false, 1, vec![backdated]);

    let void = |target| {
        RoomScopedControlAction::loss_voided(&hub_core::room_scoped_control::RoomLossVoidedAction {
            version: WireVersion::new(),
            loss_operation_id: target,
            ext: Default::default(),
        })
        .unwrap()
    };
    story.tick();
    let first = story.space_record(0, &void(backdated), vec![raise, joined]);
    story.tick();
    let second = story.space_record(0, &void(raise), vec![first]);
    let evaluator = assert_order_independent(&story, 9_902);
    for effective in [first, second, invite, joined] {
        assert_eq!(verdict(&evaluator, effective), GovernanceVerdict::Effective);
    }
    for voided in [backdated, raise] {
        assert_eq!(
            verdict(&evaluator, voided),
            no_effect(ScopedRejectReason::LossVoided)
        );
    }
    assert_eq!(evaluator.membership(FOURTH), Some(joined));
}

/// GOV-06: a member's guards raise the generation one step at a time, within the skew after the
/// invite that admitted the member. A guard that had seen that invite is not in force for it, so
/// the raise never voids its own author's join (which flipped both verdicts without end), and
/// every order and the fold agree.
#[test]
fn a_stepped_raise_right_after_its_authors_invite_settles() {
    let cast = cast_with_fourth();
    let mut story = Story::new(
        &cast,
        9_402,
        member_bits()
            .union(RoomPermissions::INVITE)
            .union(RoomPermissions::MANAGE_SPACE),
    );
    let (member, third) = join_both(&mut story);
    let one = guard_record(&mut story, 2, false, 1, vec![member, third]);
    story.builder.step += PHASE;
    let jumped = guard_record(&mut story, 2, false, 2, vec![one]);
    story.builder.step += PHASE;
    let invite = invite_under(&mut story, 0, FOURTH, 2, vec![jumped]);
    story.builder.step += PHASE;
    let lockdown = guard_record(&mut story, 0, true, 1, vec![invite]);
    story.builder.step += PHASE;
    let lifted = guard_record(&mut story, 0, false, 1, vec![lockdown]);
    let joined = story.accept(5, invite, vec![invite, lifted]);
    let evaluator = assert_order_independent(&story, 9_402);
    let state = fold(&story);
    for record in [one, jumped, lockdown, lifted] {
        assert_verdict_matches_fold(&evaluator, &state, record, GovernanceVerdict::Effective);
    }
    let expected = verdict(&evaluator, joined);
    assert_verdict_matches_fold(&evaluator, &state, joined, expected);
    assert_eq!(verdict(&evaluator, member), GovernanceVerdict::Effective);
}
