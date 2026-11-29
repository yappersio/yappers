//! Deep audit 2026-11-12 (H1, H2, M3, L3) and the adversarial review of the
//! lagging-denial fix (G1, G3, G5): one incarnation model, judged by causal
//! facts. Linked as a child of governance/tests.rs.
use hub_core::room_scoped_control::RoomSpaceUpdatedAction;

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

impl Story<'_> {
    /// [`Story::accept`] at `place` on `device`'s chain.
    fn accept_at(
        &mut self,
        device: usize,
        invite: RoomOperationId,
        parents: Vec<RoomOperationId>,
        place: (u64, Option<RoomOperationId>),
    ) -> RoomOperationId {
        self.tick();
        let requester = &self.builder.cast[device];
        let request = requester
            .key
            .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                room_id: self.builder.room,
                invite_operation_id: invite,
                requester_account_id: requester.account,
                requester_device_id: requester.key.device_id(),
                requester_device_generation: requester.key.generation(),
                requester_manifest_id: requester.manifest,
                request_nonce: self.builder.nonce(),
                requested_at_ms: self.builder.clock(),
            })
            .unwrap();
        let action = RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id: invite,
            target_account_id: requester.account,
            request,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_accepted(&action).unwrap();
        let draft = self.builder.space_draft(&control);
        self.sign(device, draft, parents, Some(place))
    }

    /// [`Story::cancel`] at `place` on `author`'s chain.
    fn cancel_at(
        &mut self,
        author: usize,
        invite: RoomOperationId,
        parents: Vec<RoomOperationId>,
        place: (u64, Option<RoomOperationId>),
    ) -> RoomOperationId {
        self.tick();
        let action = RoomTargetInviteCancellationAction {
            version: WireVersion::new(),
            invite_operation_id: invite,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_cancelled(&action).unwrap();
        let draft = self.builder.space_draft(&control);
        self.sign(author, draft, parents, Some(place))
    }
}

/// MEMBER accepts the owner's invite, then answers it `repeats` times more
/// from one device, each answer a fork right after the first, so each had
/// seen the first and none the others; the owner's other device cancels an
/// invite of THIRD as often. Returns the story and the answers, the first
/// acceptance first and the first cancellation `repeats + 1` later.
fn repeated_answers(cast: &[Author], repeats: usize) -> (Story<'_>, Vec<RoomOperationId>) {
    let mut story = Story::new(cast, 9601, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let invite_third = story.invite(1, THIRD, vec![genesis]);
    let mut answers = Vec::new();
    let first = story.accept(2, invite_member, vec![invite_member]);
    answers.push(first);
    for _ in 0..repeats {
        answers.push(story.accept_at(2, invite_member, vec![invite_member], (2, Some(first))));
    }
    let first = story.cancel(1, invite_third, vec![invite_third]);
    let (seq, _) = story.next(1, &story.space());
    answers.push(first);
    for _ in 0..repeats {
        answers.push(story.cancel_at(1, invite_third, vec![invite_third], (seq, Some(first))));
    }
    (story, answers)
}

/// Deep audit 2026-11-12, H2: an acceptance or cancellation that had seen
/// one of the same invite by its own account is refused -- never stored,
/// charged to its sender -- and judging k of them, arriving one by one and
/// each refused one removed as the room removes it, costs work that grows
/// with k, not with its square. The fold agrees.
#[test]
fn repeated_answers_to_an_invite_are_refused_at_linear_cost() {
    let cast = cast();
    let cost = |repeats: usize| {
        let (story, answers) = repeated_answers(&cast, repeats);
        let state = fold(&story);
        let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
        let mut verdicts = BTreeMap::new();
        for input in story.inputs() {
            let id = input.operation.unsigned.operation_id;
            let report = evaluator.insert(vec![input]);
            assert!(report.refused.is_empty(), "refused {:?}", report.refused);
            let judged = verdict(&evaluator, id);
            if matches!(judged, GovernanceVerdict::Reject(_)) {
                evaluator.remove(&[id]);
                assert_eq!(
                    evaluator.verdict(id),
                    None,
                    "a refused answer is not stored"
                );
            }
            verdicts.insert(id, judged);
        }
        let (accepted, cancelled) = answers.split_at(repeats + 1);
        for (first, repeated, reason) in [
            (
                accepted[0],
                &accepted[1..],
                ScopedRejectReason::TargetInviteAlreadyAccepted,
            ),
            (
                cancelled[0],
                &cancelled[1..],
                ScopedRejectReason::TargetInviteAlreadyCancelled,
            ),
        ] {
            assert_eq!(verdicts[&first], GovernanceVerdict::Effective);
            assert!(state.is_effective(first));
            for answer in repeated {
                assert_eq!(
                    verdicts[answer],
                    GovernanceVerdict::Reject(GovernanceRejectReason::Rule(reason))
                );
                assert_eq!(state.rejection_reason(*answer), Some(&reason));
            }
        }
        (evaluator.judgments(), evaluator.causal_tests())
    };
    let (judged_small, tested_small) = cost(16);
    let (judged_large, tested_large) = cost(64);
    eprintln!(
        "H2 cost: 16 repeats {judged_small} judgments, {tested_small} causal tests;          64 repeats {judged_large} judgments, {tested_large} causal tests"
    );
    // Four times the answers cost at most about four times the work.
    assert!(
        judged_large <= 5 * judged_small,
        "judgments grew from {judged_small} to {judged_large}"
    );
    assert!(
        tested_large <= 5 * tested_small,
        "causal tests grew from {tested_small} to {tested_large}"
    );
}

/// `author`'s unban of `subject`, naming `bans` (ADR 0055 owner decision 28).
fn unban(
    story: &mut Story<'_>,
    author: usize,
    subject: AccountId,
    bans: Vec<RoomOperationId>,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = hub_core::room_scoped_control::RoomObservedUnbanAction {
        version: WireVersion::new(),
        subject_account_id: subject,
        observed_ban_ids: BoundedVec::new(bans).unwrap(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::observed_unban(&action).unwrap();
    story.space_record(author, &control, parents)
}

/// Deep audit 2026-11-12, L3: MEMBER joins through an invite the owner
/// issued before its other device bans MEMBER, neither the ban nor the join
/// having seen the other, and the owner then unbans MEMBER. The unban
/// restores no membership (ADR 0055 owner decision 28): the ban ended the
/// concurrent join, so MEMBER is no member before or after it, and only a
/// new invite after the unban brings it back. The fold agrees, in every
/// order.
#[test]
fn an_unban_revives_no_join_concurrent_with_its_ban() {
    let cast = cast();
    let mut story = Story::new(&cast, 9701, member_bits());
    let genesis = story.genesis;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    let ban = story.deny(
        1,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![genesis],
    );
    let join = story.accept(2, invite, vec![invite]);
    let unban = unban(&mut story, 1, MEMBER, vec![ban], vec![ban]);
    let evaluator = assert_order_independent(&story, 9701);
    let state = fold(&story);
    for effective in [ban, join, unban] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.membership(MEMBER), None);
    assert_eq!(state.membership(MEMBER), None);

    let invite_again = story.invite(0, MEMBER, vec![unban, join]);
    let rejoin = story.accept(3, invite_again, vec![invite_again]);
    let evaluator = assert_order_independent(&story, 9702);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, rejoin, GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(MEMBER), Some(rejoin));
    assert_eq!(state.membership(MEMBER), Some(rejoin));
}

/// THIRD (X) joins and the owner assigns it a moderator role; MEMBER (M)
/// joins and the owner then appoints M an Admin, after the assignment, so
/// neither X's join nor its role had seen the appointment. Returns the story,
/// the appointment and M's incarnation.
fn moderator_and_later_admin(cast: &[Author], seed: u64) -> (Story<'_>, [RoomOperationId; 3]) {
    let bits = member_bits().difference(RoomPermissions::KICK);
    let mut story = Story::new(cast, seed, bits);
    let genesis = story.genesis;
    let invite_third = story.invite(0, THIRD, vec![genesis]);
    let third = story.accept(4, invite_third, vec![invite_third]);
    let moderator = RoomPermissions::KICK
        .union(RoomPermissions::BAN)
        .union(RoomPermissions::DELETE_OTHERS_MESSAGES);
    let role = story.define_role(0, moderator, vec![third]);
    let assignment = story.assign(0, role, THIRD, third, vec![role]);
    let invite_member = story.invite(0, MEMBER, vec![assignment]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let appointment = story.appoint(0, MEMBER, member, vec![member]);
    (story, [assignment, appointment, member])
}

/// Adversarial review 2026-11-12, G1: a moderator's kick, ban or purge of an
/// Admin whose appointment it had not seen, and that had not seen it, has no
/// effect -- an Admin is protected from a lagging frontier as the owner is.
/// The kick, ban and purge each name only the moderator's assignment as
/// parent. The fold agrees, in every order.
#[test]
fn a_lagging_moderator_cannot_deny_or_purge_a_concurrent_admin() {
    let cast = cast();
    let (mut story, [assignment, appointment, member]) = moderator_and_later_admin(&cast, 9801);
    let kick = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![assignment, member],
    );
    let ban = story.deny(
        4,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![assignment, member],
    );
    let purge = purge_record(&mut story, 4, MEMBER, vec![assignment, member]);
    let evaluator = assert_order_independent(&story, 9801);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        appointment,
        GovernanceVerdict::Effective,
    );
    for denied in [kick, ban, purge] {
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            denied,
            no_effect(ScopedRejectReason::PrivilegedSubject),
        );
    }
    assert_eq!(evaluator.membership(MEMBER), Some(member));
    assert!(state.is_member(MEMBER));
}

/// The story of adversarial review 2026-11-12, G3: THIRD (X) joins and holds
/// `kick` through a role; MEMBER (M) joins, leaves and rejoins, having seen
/// its leave, and gets `kick` under its rejoin -- an Admin appointment when
/// `admin`, else the same role. X kicks M's first incarnation from a chain
/// that had seen neither the leave nor the rejoin, and M kicks X without
/// having seen X's kick. Returns the story, M's rejoin, X's kick and M's.
fn mutual_kicks(cast: &[Author], seed: u64, admin: bool) -> (Story<'_>, [RoomOperationId; 3]) {
    let bits = member_bits().difference(RoomPermissions::KICK);
    let mut story = Story::new(cast, seed, bits);
    let genesis = story.genesis;
    let invite_third = story.invite(0, THIRD, vec![genesis]);
    let third = story.accept(4, invite_third, vec![invite_third]);
    let role = story.define_role(0, RoomPermissions::KICK, vec![third]);
    let assignment = story.assign(0, role, THIRD, third, vec![role]);
    let invite_member = story.invite(0, MEMBER, vec![assignment]);
    let first = story.accept(2, invite_member, vec![invite_member]);
    let left = story.deny(
        2,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(first),
        vec![first],
    );
    let invite_again = story.invite(0, MEMBER, vec![left]);
    let rejoin = story.accept(3, invite_again, vec![invite_again]);
    let grant = if admin {
        story.appoint(0, MEMBER, rejoin, vec![rejoin])
    } else {
        story.assign(0, role, MEMBER, rejoin, vec![rejoin])
    };
    let kick = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(first),
        vec![assignment, first],
    );
    let counter = story.deny(
        3,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![grant],
    );
    (story, [rejoin, kick, counter])
}

/// Adversarial review 2026-11-12, G3: X's kick takes M's rejoin, concurrent
/// with it, and M's kick takes X's incarnation, so each cuts the other and
/// the two form one component, ranked by what their authority proves --
/// whichever arrives last. Two role holders' kicks are both void (erratum
/// E5); an Admin's stands against a role holder's, which a racing Admin
/// appointment voids besides (G1).
#[test]
fn mutual_kicks_through_a_concurrent_rejoin_settle_alike_in_every_order() {
    let cast = cast();
    let (story, [_, kick, counter]) = mutual_kicks(&cast, 9802, false);
    let evaluator = assert_order_independent(&story, 9802);
    assert_late_arrivals_settle_alike(&story, &[kick, counter]);
    assert_eq!(evaluator.cut_component_size(kick), 2);
    assert!(!verdict(&evaluator, kick).is_effective());
    assert!(!verdict(&evaluator, counter).is_effective());
    assert!(evaluator.membership(THIRD).is_some());

    let (story, [rejoin, kick, counter]) = mutual_kicks(&cast, 9803, true);
    let evaluator = assert_order_independent(&story, 9803);
    assert_late_arrivals_settle_alike(&story, &[kick, counter]);
    assert_eq!(verdict(&evaluator, counter), GovernanceVerdict::Effective);
    assert!(!verdict(&evaluator, kick).is_effective());
    assert_eq!(evaluator.membership(MEMBER), Some(rejoin));
    assert_eq!(evaluator.membership(THIRD), None);
}

/// Adversarial review 2026-11-12, G5: the founder hands the Space to THIRD,
/// THIRD kicks MEMBER, and MEMBER joins again through an invite from before
/// the kick, having seen it: a stale join. The founder, no longer owner,
/// then signs a transfer to MEMBER under that join from a chain that had
/// not seen the kick. The transfer has no effect, and it shields nothing:
/// only the effective transfer of an ownership record keeps a join from a
/// denial it had not seen. The join stays stale, in every order.
#[test]
fn an_ex_owners_transfer_does_not_revive_a_stale_join() {
    let cast = cast();
    let mut story = Story::new(&cast, 9803, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let old_invite = story.invite(0, MEMBER, vec![member]);
    let invite_third = story.invite(0, THIRD, vec![old_invite]);
    let third = story.accept(4, invite_third, vec![invite_third]);
    let handover = story.hand_over(0, 4, THIRD, third, vec![third]);
    let kick = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![handover],
    );
    let stale = story.accept(3, old_invite, vec![old_invite, kick]);
    let late = story.hand_over(1, 2, MEMBER, stale, vec![handover]);
    let evaluator = assert_order_independent(&story, 9803);
    assert_eq!(verdict(&evaluator, handover), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    assert!(!verdict(&evaluator, late).is_effective());
    assert_eq!(
        verdict(&evaluator, stale),
        no_effect(ScopedRejectReason::StaleInviteAfterDenial)
    );
    assert_eq!(evaluator.owner(), Some(THIRD));
    assert_eq!(evaluator.membership(MEMBER), None);
}

/// Adversarial review 2026-11-12, G7: MEMBER accepts two invites from two
/// devices, neither acceptance having seen the other, and leaves from the
/// first device naming its first incarnation, never having seen the second.
/// The owner then offers MEMBER the Space under the second incarnation,
/// without having seen the leave. ADR 0063 F6 (decision 91 as amended): the
/// heir's second device, which never saw the leave, accepts; the leave
/// meets the new owner and has no effect, in every order. Accepted from the
/// first device, whose chain holds the leave, the acceptance has no effect
/// and the link is spent: nobody owns the Space.
#[test]
fn a_leave_the_acceptance_had_not_seen_meets_the_new_owner() {
    let cast = cast();
    let story_with = |heir: usize| {
        let mut story = Story::new(&cast, 9804, member_bits());
        let genesis = story.genesis;
        let invite_first = story.invite(0, MEMBER, vec![genesis]);
        let invite_second = story.invite(1, MEMBER, vec![genesis]);
        let first = story.accept(2, invite_first, vec![invite_first]);
        let left = story.deny(
            2,
            RoomScopedDenialKind::MEMBER_LEFT,
            MEMBER,
            Some(first),
            vec![first],
        );
        let second = story.accept(3, invite_second, vec![invite_second]);
        let offer = story.offer(0, MEMBER, second, vec![second, invite_first]);
        let accepted = story.accept_offer(heir, offer, vec![offer]);
        (story, [first, second, left, accepted])
    };
    let (story, [first, second, left, accepted]) = story_with(3);
    let evaluator = assert_order_independent(&story, 9804);
    for effective in [first, second, accepted] {
        assert_eq!(verdict(&evaluator, effective), GovernanceVerdict::Effective);
    }
    assert_eq!(
        verdict(&evaluator, left),
        no_effect(ScopedRejectReason::OwnerCannotBeDenied)
    );
    assert_eq!(evaluator.owner(), Some(MEMBER));

    let (story, [_, _, left, removed]) = story_with(2);
    let evaluator = assert_order_independent(&story, 9805);
    assert_eq!(verdict(&evaluator, left), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, removed),
        no_effect(ScopedRejectReason::OwnershipTargetNotMember)
    );
    assert_eq!(evaluator.owner(), None);
}

/// Deep audit 2026-11-12, M3 (ADR 0055 decision 92 as amended): no signed
/// time decides a loss at an acceptance. MEMBER invites THIRD and the
/// owner's other device bans MEMBER; THIRD accepts concurrently with the
/// ban, once dated after it and once backdated before it. Both are judged
/// alike: a backdated acceptance gains nothing over an honest concurrent
/// one. Since the owner decision of 2026-11-20 neither stands, since the ban
/// had not seen it (a banned member's earlier invites stop working), and an
/// acceptance that had seen the ban has no effect either. The fold agrees,
/// in every order.
#[test]
fn a_backdated_acceptance_gains_nothing_over_a_concurrent_one() {
    let cast = cast();
    let story_with = |acceptance_step: usize, seen: bool| {
        let mut story = Story::new(&cast, 9805, member_bits());
        let genesis = story.genesis;
        story.builder.step = 100;
        let invite_member = story.invite(0, MEMBER, vec![genesis]);
        let member = story.accept(2, invite_member, vec![invite_member]);
        let invite = story.invite(2, THIRD, vec![member]);
        story.builder.step = 200;
        let ban = story.deny(
            1,
            RoomScopedDenialKind::ACCOUNT_BANNED,
            MEMBER,
            None,
            vec![invite],
        );
        story.builder.step = acceptance_step;
        let parents = if seen {
            vec![invite, ban]
        } else {
            vec![invite]
        };
        let accepted = story.accept(4, invite, parents);
        (story, accepted)
    };
    for (label, step, seen, expected) in [
        (
            "dated after the ban",
            300,
            false,
            no_effect(ScopedRejectReason::InviteIssuerLostRight),
        ),
        (
            "backdated before the ban",
            120,
            false,
            no_effect(ScopedRejectReason::InviteIssuerLostRight),
        ),
        (
            "having seen the ban",
            300,
            true,
            no_effect(ScopedRejectReason::InviteIssuerLostRight),
        ),
    ] {
        let (story, accepted) = story_with(step, seen);
        let evaluator = assert_order_independent(&story, 9805);
        let state = fold(&story);
        assert_eq!(verdict(&evaluator, accepted), expected, "{label}");
        match expected {
            GovernanceVerdict::Effective => assert!(state.is_effective(accepted), "{label}"),
            GovernanceVerdict::NoEffect(reason) => {
                assert_eq!(state.ineffective_reason(accepted), Some(&reason), "{label}");
            }
            _ => unreachable!(),
        }
    }
}

/// ADR 0055 decision 28, unchanged by H1: a leave that reached governance
/// still needs a new invite. MEMBER leaves; its acceptance of an invite from
/// before the leave, having seen the leave, has no effect
/// (StaleInviteAfterDenial), and one of an invite issued after the leave
/// founds a new incarnation. The fold agrees, in every order.
#[test]
fn an_honest_leave_still_needs_a_new_invite() {
    let cast = cast();
    let mut story = Story::new(&cast, 9808, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let old_invite = story.invite(0, MEMBER, vec![member]);
    let left = story.deny(
        2,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(member),
        vec![old_invite],
    );
    let stale = story.accept(3, old_invite, vec![old_invite, left]);
    let new_invite = story.invite(0, MEMBER, vec![left]);
    let rejoin = story.accept(3, new_invite, vec![new_invite]);
    let evaluator = assert_order_independent(&story, 9808);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        stale,
        no_effect(ScopedRejectReason::StaleInviteAfterDenial),
    );
    assert_verdict_matches_fold(&evaluator, &state, rejoin, GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(MEMBER), Some(rejoin));
}

/// Security review 2026-11-12, verified-6 H3: a checkpoint is due against
/// the coverage of the `previous` it names, so one naming no previous, or an
/// old one, was always due and made every device digest the whole history
/// again. A checkpoint now has effect only when its `previous` is the newest
/// effective checkpoint of its scope it had seen (`None` only while it had
/// seen none): after a first checkpoint, a second naming no previous has no
/// effect, and one naming the first is effective.
#[test]
fn a_checkpoint_naming_an_old_previous_has_no_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 9809, member_bits());
    let mut last = story.genesis;
    let invites = |story: &mut Story<'_>, salt: u8, last: &mut RoomOperationId| {
        for index in 1..=u8::MAX {
            let mut target = [index; 32];
            target[0] = salt;
            *last = story.invite(0, AccountId::from_bytes(target), vec![]);
        }
    };
    invites(&mut story, 0xa0, &mut last);
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    story.tick();
    let first = story.space_record(0, &checkpoint_control(&digest, None), vec![last]);
    invites(&mut story, 0xa1, &mut last);
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    story.tick();
    let stale = story.space_record(1, &checkpoint_control(&digest, None), vec![last]);
    story.tick();
    let next = story.space_record(0, &checkpoint_control(&digest, Some(first)), vec![last]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, stale),
        GovernanceVerdict::NoEffect(ScopedRejectReason::CheckpointNotLatest)
    );
    assert_eq!(verdict(&evaluator, next), GovernanceVerdict::Effective);
}

/// Security review 2026-11-12, verified-6 M13: the cut graph checks a new
/// loss only against the losses that take a source it stands on, or stand
/// on one it takes, so unrelated losses -- the owner's bans of different
/// accounts -- cost it nothing; checking each against every loss made their
/// cost grow with the square of their number.
#[test]
fn unrelated_losses_are_not_checked_against_each_other() {
    let cast = cast();
    let checks = |accounts: u8| {
        let mut story = Story::new(&cast, 9810, member_bits());
        let mut parents = vec![story.genesis];
        for index in 1..=accounts {
            let mut account = [index; 32];
            account[0] = 0xb0;
            let ban = story.deny(
                0,
                RoomScopedDenialKind::ACCOUNT_BANNED,
                AccountId::from_bytes(account),
                None,
                parents.clone(),
            );
            parents = vec![ban];
        }
        evaluate(&story.inputs()).cut_checks()
    };
    let small = checks(20);
    let large = checks(80);
    assert!(
        large <= 5 * small.max(1),
        "cut checks grew from {small} to {large}"
    );
}

/// A Space rename by the owner: one write of the Space's name subject.
fn rename(story: &mut SignedPermissionStory<'_>, name: &str) -> RoomOperationId {
    story.control(
        0,
        None,
        RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomName::new(name.to_string()).unwrap()),
            description: None,
            ext: Default::default(),
        })
        .unwrap(),
    )
}

/// A3 must-fix: a rejoin reaches its author's leave only through another
/// author's record, which a peer pruned to a stub. The leave is on MEMBER's
/// first device, the owner's replaceable name update after it is the only
/// causal path from the rejoin to the leave, and the owner's next update
/// dominates that record so it may be pruned. W2 derives every clock from
/// the heads a record names, so the rejoin's `MEMBER` clock is its own dot
/// alone and cannot reach the leave; its self-denial list must still be the
/// one a peer that kept the record gives. The kept dominating update derives
/// its name clock from the pruned stub, so the stub's committed write clocks are
/// load-bearing for the peer's verdicts, and the parent-union walk must
/// still miss the leave the author index finds.
#[test]
fn a_pruned_rejoin_sees_its_authors_leave_through_another_author() {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 9621, member_bits());
    let first = story.join(2);
    // MEMBER leaves on its first device.
    let scope = story.story.space();
    let (_, previous) = story.story.next(2, &scope);
    let mut roots = vec![first];
    roots.extend(previous);
    story.parents = Some(vec![first]);
    let leave = story.control(
        2,
        None,
        RoomScopedControlAction::denial(&RoomScopedDenialAction {
            version: WireVersion::new(),
            kind: RoomScopedDenialKind::MEMBER_LEFT,
            subject_account_id: MEMBER,
            grant_operation_id: Some(first),
            ext: Default::default(),
        })
        .unwrap(),
    );
    // Another author's replaceable record after the leave, and one that
    // dominates it so it may be pruned to a stub.
    story.parents = Some(vec![leave]);
    let stale = rename(&mut story, "stale name");
    let _fresh = rename(&mut story, "fresh name");
    // The owner's other device invites MEMBER after the leave through the
    // stale record, but names no Member head: only the invite's causal past
    // decides it had seen the leave.
    let invite_action = RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: MEMBER,
        invite_nonce: story.story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock()).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let invite_decoded = invite_action.decode().unwrap();
    let invite_place = story.story.next(1, &scope);
    let mut invite_header = story
        .evaluator
        .draft_header(&crate::GovernanceDraft {
            scope,
            author_account_id: cast[1].account,
            author_device_id: cast[1].key.device_id(),
            author_device_generation: cast[1].key.generation(),
            author_seq: invite_place.0,
            action: &invite_decoded,
        })
        .unwrap();
    let mut reads = invite_header.reads.into_inner();
    for read in &mut reads {
        if read.subject == SubjectKey::Member(MEMBER) {
            read.seen = BoundedVec::new(Vec::new()).unwrap();
        }
    }
    invite_header.reads = BoundedVec::new(reads).unwrap();
    let mut invite_draft = story.story.builder.space_draft(&invite_action);
    invite_draft.payload =
        encode_canonical_body(&hub_core::room_scoped_governance::GovernanceRecord {
            header: invite_header,
            action: invite_action,
        })
        .unwrap();
    let invite = story
        .story
        .sign(1, invite_draft, vec![stale], Some(invite_place));
    let invite_operation = story.story.history().last().unwrap().clone();
    story.evaluator.insert(vec![
        GovernanceInput::from_operation(Arc::new(invite_operation)).unwrap(),
    ]);
    // MEMBER's other device rejoins through the invite alone; its Member
    // clock is its own dot, so only the causal past through the stale record
    // carries the leave.
    let key = &cast[3];
    let request = key
        .key
        .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: story.story.room(),
            invite_operation_id: invite,
            requester_account_id: key.account,
            requester_device_id: key.key.device_id(),
            requester_device_generation: key.key.generation(),
            requester_manifest_id: key.manifest,
            request_nonce: story.story.builder.nonce(),
            requested_at_ms: story.story.builder.clock(),
        })
        .unwrap();
    let action =
        RoomScopedControlAction::target_invite_accepted(&RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id: invite,
            target_account_id: MEMBER,
            request,
            ext: Default::default(),
        })
        .unwrap();
    let decoded = action.decode().unwrap();
    let header = story
        .evaluator
        .draft_header(&crate::GovernanceDraft {
            scope,
            author_account_id: key.account,
            author_device_id: key.key.device_id(),
            author_device_generation: key.key.generation(),
            author_seq: 1,
            action: &decoded,
        })
        .unwrap();
    let mut draft = story.story.builder.space_draft(&action);
    draft.payload = encode_canonical_body(&hub_core::room_scoped_governance::GovernanceRecord {
        header,
        action,
    })
    .unwrap();
    let rejoin = story.story.sign(3, draft, vec![invite], Some((1, None)));
    let operation = story.story.history().last().unwrap().clone();
    story.evaluator.insert(vec![
        GovernanceInput::from_operation(Arc::new(operation)).unwrap(),
    ]);
    let inputs: Vec<GovernanceInput> = story
        .story
        .history()
        .iter()
        .cloned()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
        .collect();
    let full = evaluate(&inputs);
    let expected = verdict(&full, rejoin);
    assert_eq!(
        expected,
        GovernanceVerdict::Effective,
        "the leave allows the rejoin"
    );
    let (_, denials) = full.self_denials_of(rejoin).expect("the rejoin");
    assert!(
        denials.contains(&leave),
        "the full graph misses the author's own leave"
    );
    let stale_stub = full
        .stub(stale)
        .expect("the stale name update is replaceable");
    let kept: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| input.operation.unsigned.operation_id != stale)
        .cloned()
        .collect();
    let stubs = BTreeMap::from([(stale, stale_stub)]);
    // The parent-union derivation the index replaces misses the leave
    // through the stub; the index does not, and the verdicts agree.
    {
        let _old = crate::governance::without_self_denial_index();
        let mut old = GovernanceEvaluator::new(story.story.room(), NOW_MS);
        old.seed_stubs(stubs.clone());
        let report = old.insert(kept.clone());
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        let (_, old_denials) = old.self_denials_of(rejoin).expect("the old rejoin");
        assert!(
            !old_denials.contains(&leave),
            "the parent union walked through the stub"
        );
        assert_eq!(verdict(&old, rejoin), expected, "the old walk changed it");
    }
    let mut pruned = GovernanceEvaluator::new(story.story.room(), NOW_MS);
    pruned.seed_stubs(stubs);
    let report = pruned.insert(kept.clone());
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    for input in &inputs {
        let id = input.operation.unsigned.operation_id;
        if id == stale {
            continue;
        }
        assert_eq!(
            verdict(&pruned, id),
            verdict(&full, id),
            "the pruned peer judges {id:?} differently"
        );
        assert_eq!(
            pruned.self_denials_of(id),
            full.self_denials_of(id),
            "the pruned peer carries another list for {id:?}"
        );
    }
    assert_eq!(
        verdict(&pruned, rejoin),
        expected,
        "the pruned peer judges the rejoin differently"
    );
    assert_eq!(
        pruned.self_denials_of(rejoin),
        full.self_denials_of(rejoin),
        "the pruned peer carries another self-denial list"
    );
}

/// Never-brick SP-4 (owner decision 2026-11-29): a ban that had seen an
/// effective ban of its subject has no effect, so one unban naming the one
/// effective ban lifts it; a ban after that unban takes effect again. The
/// fold agrees, in every order.
#[test]
fn a_ban_of_a_banned_account_has_no_effect_and_one_unban_lifts_it() {
    let cast = cast();
    let mut story = Story::new(&cast, 9901, member_bits());
    let genesis = story.genesis;
    let ban = story.deny(
        0,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![genesis],
    );
    let again = story.deny(
        1,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![ban],
    );
    let lifted = unban(&mut story, 0, MEMBER, vec![ban], vec![again]);
    let evaluator = assert_order_independent(&story, 9901);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, ban, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        again,
        no_effect(ScopedRejectReason::AlreadyBanned),
    );
    assert_verdict_matches_fold(&evaluator, &state, lifted, GovernanceVerdict::Effective);
    assert_eq!(evaluator.state().effective_bans(MEMBER).count(), 0);
    assert!(!state.is_banned(MEMBER));

    let rebanned = story.deny(
        1,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![lifted],
    );
    let evaluator = assert_order_independent(&story, 9902);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, rebanned, GovernanceVerdict::Effective);
    assert_eq!(
        evaluator.state().effective_bans(MEMBER).collect::<Vec<_>>(),
        vec![rebanned]
    );
}

/// Never-brick SP-4, past 2x the old bound: 300 bans of one account, each
/// having seen the last, leave one effective ban, which one unban lifts
/// (`ROOM_SCOPED_OBSERVED_BANS` = 128 bans per unban).
#[test]
fn repeated_bans_of_one_account_never_outgrow_one_unban() {
    let cast = cast();
    let mut story = Story::new(&cast, 9903, member_bits());
    let mut last = story.genesis;
    for round in 0..300 {
        last = story.deny(
            round % 2,
            RoomScopedDenialKind::ACCOUNT_BANNED,
            MEMBER,
            None,
            vec![last],
        );
    }
    let evaluator = evaluate(&story.inputs());
    let bans: Vec<RoomOperationId> = evaluator.state().effective_bans(MEMBER).collect();
    assert_eq!(bans.len(), 1);
    let state = fold(&story);
    assert_eq!(state.effective_bans(MEMBER).collect::<Vec<_>>(), bans);
    let lifted = unban(&mut story, 0, MEMBER, bans, vec![last]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, lifted), GovernanceVerdict::Effective);
    assert_eq!(evaluator.state().effective_bans(MEMBER).count(), 0);
}

/// Never-brick principle 8: the owner undoes what a rogue Admin did. The
/// Admin bans THIRD (its repeat has no effect); the owner lifts the ban,
/// removes the Admin and kicks it, each with effect. The fold agrees, in
/// every order.
#[test]
fn the_owner_undoes_a_rogue_admin() {
    let cast = cast();
    let mut story = Story::new(&cast, 9904, member_bits());
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, MEMBER, member, vec![member, third]);
    let ban = story.deny(
        2,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        THIRD,
        None,
        vec![appointment],
    );
    let again = story.deny(
        2,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        THIRD,
        None,
        vec![ban],
    );
    let lifted = unban(&mut story, 0, THIRD, vec![ban], vec![again]);
    let removed = story.remove_admin(0, appointment, vec![lifted]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![removed],
    );
    let evaluator = assert_order_independent(&story, 9904);
    let state = fold(&story);
    for effective in [appointment, ban, lifted, removed, kick] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        again,
        no_effect(ScopedRejectReason::AlreadyBanned),
    );
    assert_eq!(evaluator.membership(MEMBER), None);
    assert!(!evaluator.state().is_banned(THIRD));
}
