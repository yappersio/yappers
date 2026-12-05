//! ADR 0062 R3/R4: a sibling's fix of a removed device's past, judged as a
//! pure function of the records, and the clock rule.

use super::*;
use hub_core::room_scoped_control::{RoomDevicePastFixedAction, RoomDevicePastTop};

/// `author`'s fix of the past of `cast[fixed]` naming `tops`, resting on
/// `parents`.
fn fix_past(
    story: &mut Story<'_>,
    author: usize,
    fixed: usize,
    mut tops: Vec<RoomDevicePastTop>,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    tops.sort_by_key(|top| top.scope_id);
    story.tick();
    let device = &story.builder.cast[fixed];
    let action = RoomDevicePastFixedAction {
        version: WireVersion::new(),
        subject_account_id: device.account,
        device_id: device.key.device_id(),
        device_generation: device.key.generation(),
        tops: BoundedVec::new(tops).unwrap(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::device_past_fixed(&action).unwrap();
    story.space_record(author, &control, parents)
}

/// The cast with a third owner device (5): a second sibling of the removed device 1.
fn sibling_cast() -> Vec<Author> {
    let mut cast = cast();
    cast.push(Author {
        key: DeviceKeyBundle::generate(1, &mut Entropy(21)).unwrap(),
        account: OWNER,
        manifest: super::super::OWNER_MANIFEST,
    });
    cast
}

/// The top a fix names for the chain `record` lies on: `record` itself.
fn top_of(story: &Story<'_>, record: RoomOperationId) -> RoomDevicePastTop {
    let operation = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == record)
        .expect("a record of the story");
    let body = &operation.unsigned.id_body;
    RoomDevicePastTop {
        scope_id: derive_room_scope_id(&body.scope).unwrap(),
        author_seq: body.author_seq,
        operation_id: record,
    }
}

/// ADR 0063 test T15: a removed owner device (device 1) signs, after its
/// sibling fixed its past, an ownership offer; MEMBER accepts. A title
/// record is its account's, root-signed (admission refuses one without a
/// valid signature), so no fix takes it, nor the device's record below it
/// on its chain: the offer and that record stand in any arrival order, and
/// the ex-owner cannot take the Space back by "removing" the device that
/// offered it. Its record after the offer, which no title record vouches
/// for, has no effect.
#[test]
fn a_removed_owner_devices_title_record_and_its_chain_below_stand() {
    let cast = sibling_cast();
    let mut story = Story::new(&cast, 71, member_bits());
    let (member, third) = join_both(&mut story);
    let fix = fix_past(&mut story, 0, 1, Vec::new(), vec![member, third]);
    let below = story.appoint(1, THIRD, third, vec![member, third]);
    let offer = story.offer(1, MEMBER, member, vec![below]);
    let after = story.appoint(1, MEMBER, member, vec![offer]);
    let accepted = story.accept_offer(2, offer, vec![offer]);
    // C1: a later fix by another sibling that had seen this one and names
    // `after` as a top keeps nothing the first fix did not.
    let after_top = top_of(&story, after);
    let later = fix_past(&mut story, 5, 1, vec![after_top], vec![fix, offer, after]);
    let evaluator = assert_order_independent(&story, 71);
    assert_eq!(verdict(&evaluator, fix), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, later), GovernanceVerdict::Effective);
    for kept in [below, offer, accepted] {
        assert_eq!(verdict(&evaluator, kept), GovernanceVerdict::Effective);
    }
    assert!(!verdict(&evaluator, after).is_effective());
    assert_eq!(evaluator.owner(), Some(MEMBER));
}

/// A removed member device (device 3) keeps the kick it signed before the
/// fix, which the fix's causal past holds, while a kick it signs past the fix
/// has no effect.
#[test]
fn a_removed_admin_devices_later_kick_has_no_effect_and_its_past_stays() {
    let cast = cast();
    let mut story = Story::new(&cast, 72, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let invite_third = story.invite(0, THIRD, vec![member]);
    let third = story.accept(4, invite_third, vec![invite_third, member]);
    let past_invite = story.invite(3, THIRD, vec![third]);
    let top = top_of(&story, past_invite);
    let fix = fix_past(&mut story, 2, 3, vec![top], vec![past_invite]);
    let kick = story.deny(
        3,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![past_invite],
    );
    let evaluator = assert_order_independent(&story, 72);
    assert_eq!(verdict(&evaluator, fix), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, past_invite),
        GovernanceVerdict::Effective
    );
    assert_eq!(
        verdict(&evaluator, kick),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
    assert_eq!(evaluator.membership(THIRD), Some(third));
    let state = fold(&story);
    assert!(state.is_effective(past_invite));
    assert_eq!(
        state.ineffective_reason(kick),
        Some(&ScopedRejectReason::DeviceRevoked)
    );
}

/// A device never fixes its own past.
#[test]
fn a_fix_by_the_removed_device_itself_is_invalid() {
    let cast = cast();
    let mut story = Story::new(&cast, 73, member_bits());
    let (member, third) = join_both(&mut story);
    let fix = fix_past(&mut story, 3, 3, Vec::new(), vec![member, third]);
    let evaluator = assert_order_independent(&story, 73);
    assert_eq!(
        verdict(&evaluator, fix),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::InvalidDevicePastFix
        ))
    );
}

/// In a channel's scope a fix keeps the top it names and what that top rests on, and a scope it
/// names no top for keeps nothing (H2, fail-closed); a later fix that names more keeps nothing
/// new when another sibling writes it (C1).
#[test]
fn a_later_fix_keeps_nothing_new() {
    let cast = sibling_cast();
    let mut story = Story::new(&cast, 74, member_bits());
    let (member, third) = join_both(&mut story);
    let (channel, created) = story.create_channel(1);
    let first = story.rename_channel(1, channel, vec![created]);
    let second = story.rename_channel(1, channel, vec![first]);
    let tops = vec![top_of(&story, first)];
    let narrow = fix_past(&mut story, 0, 1, tops, vec![member, third]);
    let inputs = story.inputs();
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    evaluator.insert(inputs);
    for kept in [created, first] {
        assert_eq!(verdict(&evaluator, kept), GovernanceVerdict::Effective);
    }
    assert_eq!(
        verdict(&evaluator, second),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
    let tops = vec![top_of(&story, second)];
    let full = fix_past(&mut story, 5, 1, tops, vec![narrow]);
    let evaluator = assert_order_independent(&story, 74);
    assert_eq!(verdict(&evaluator, full), GovernanceVerdict::Effective);
    for kept in [created, first] {
        assert_eq!(verdict(&evaluator, kept), GovernanceVerdict::Effective);
    }
    assert_eq!(
        verdict(&evaluator, second),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
}

/// H2: a fix naming no top for a channel keeps nothing of the device's records there.
#[test]
fn a_fix_without_a_channels_top_cuts_the_channel() {
    let cast = cast();
    let mut story = Story::new(&cast, 76, member_bits());
    let (member, third) = join_both(&mut story);
    let (channel, created) = story.create_channel(1);
    let renamed = story.rename_channel(1, channel, vec![created]);
    let tops = vec![top_of(&story, created)];
    let fix = fix_past(&mut story, 0, 1, tops, vec![member, third]);
    let evaluator = assert_order_independent(&story, 76);
    assert_eq!(verdict(&evaluator, fix), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, created), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, renamed),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
}

/// H1, N3: a fix signed by a device any validly bound fix fixes -- a removed device -- has no
/// effect, whatever it had seen, so a removed device never covers another.
#[test]
fn a_removed_devices_fix_has_no_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 77, member_bits());
    let (member, third) = join_both(&mut story);
    let invite = story.invite(3, THIRD, vec![third]);
    let top = top_of(&story, invite);
    let honest = fix_past(&mut story, 2, 3, vec![top], vec![invite]);
    // N3: the cover need not have seen the honest fix.
    let cover = fix_past(&mut story, 3, 2, Vec::new(), vec![member, invite]);
    let evaluator = assert_order_independent(&story, 77);
    assert_eq!(
        verdict(&evaluator, cover),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
    assert_eq!(verdict(&evaluator, invite), GovernanceVerdict::Effective);
    // Two devices fixing each other void each other here; admission's provenance check never
    // lets a fix of an active device in, so the honest fix stands where it counts.
    assert_eq!(
        verdict(&evaluator, honest),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
}

/// R4: a record dated more than the future-dated slack before a parent it
/// names is refused.
#[test]
fn a_record_dated_before_its_parent_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 75, member_bits());
    let genesis = story.genesis;
    story.builder.step = 2_000_000;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    story.builder.step = 1;
    let backdated = story.invite(1, THIRD, vec![invite]);
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    evaluator.insert(story.inputs());
    assert_eq!(verdict(&evaluator, invite), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, backdated),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ClockBeforeParent
        ))
    );
}

/// R4 against a pruned parent (deep audit 2026-11-12, lead at the R4 gate;
/// ADR 0062 residual risk 8): a device that pruned the parent to its stub
/// refuses the backdated record as one that kept the parent does, since the
/// stub keeps the parent's signed time.
#[test]
fn a_record_dated_before_its_pruned_parent_is_refused_alike() {
    let cast = cast();
    let mut story = Story::new(&cast, 76, member_bits());
    let genesis = story.genesis;
    story.builder.step = 2_000_000;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    story.builder.step = 1;
    let backdated = story.invite(1, THIRD, vec![invite]);
    let inputs = story.inputs();
    let mut full = GovernanceEvaluator::new(story.room(), NOW_MS);
    full.insert(inputs.clone());
    let refused = GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
        ScopedRejectReason::ClockBeforeParent,
    ));
    assert_eq!(verdict(&full, backdated), refused);
    let stub = full.stub(invite).expect("the invite is present");
    assert_eq!(
        crate::GovernanceStub::from_bytes(&stub.to_bytes()),
        Some(stub.clone())
    );
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(BTreeMap::from([(invite, stub)]));
    pruned.insert(
        inputs
            .into_iter()
            .filter(|input| input.operation.unsigned.operation_id != invite)
            .collect(),
    );
    assert_eq!(verdict(&pruned, backdated), refused);
}

/// H4: a device whose clock steps back never wedges its own chain: its previous record is no
/// parent R4 judges.
#[test]
fn a_clock_step_back_on_the_own_chain_is_admitted() {
    let cast = cast();
    let mut story = Story::new(&cast, 78, member_bits());
    let genesis = story.genesis;
    story.builder.step = 2_000_000;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    story.builder.step = 1;
    let next = story.invite(0, THIRD, vec![genesis]);
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    evaluator.insert(story.inputs());
    assert_eq!(verdict(&evaluator, invite), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, next), GovernanceVerdict::Effective);
}

/// N1: one author's several fixes all count as first, so a sibling names more chains than one
/// record holds; another author's later fix still keeps nothing new.
#[test]
fn one_authors_several_fixes_all_count() {
    let cast = cast();
    let mut story = Story::new(&cast, 79, member_bits());
    let (member, third) = join_both(&mut story);
    let (first_channel, first_created) = story.create_channel(1);
    let (second_channel, second_created) = story.create_channel(1);
    let first_renamed = story.rename_channel(1, first_channel, vec![first_created]);
    let second_renamed = story.rename_channel(1, second_channel, vec![second_created]);
    let top = top_of(&story, first_renamed);
    let one = fix_past(&mut story, 0, 1, vec![top], vec![member, third]);
    let top = top_of(&story, second_renamed);
    let two = fix_past(&mut story, 0, 1, vec![top], vec![one]);
    let evaluator = assert_order_independent(&story, 79);
    for kept in [one, two, first_renamed, second_renamed] {
        assert_eq!(verdict(&evaluator, kept), GovernanceVerdict::Effective);
    }
}

/// The removed owner device 1 of [`sibling_cast`] signs `records` Space
/// renames and then an offer to MEMBER, a title record vouching for them all;
/// device 0 fixes device 1's past naming no top. Returns the inputs and the
/// ownership records MEMBER and THIRD sign afterwards: three handovers on
/// other devices' chains.
fn removed_device_with_records(
    cast: &[Author],
    records: usize,
) -> (Vec<GovernanceInput>, Vec<GovernanceInput>) {
    let mut story = Story::new(cast, 7_400, member_bits());
    let (member, third) = join_both(&mut story);
    let fix = fix_past(&mut story, 0, 1, Vec::new(), vec![member, third]);
    let mut last = fix;
    for index in 0..records {
        story.tick();
        let control = super::wire_tests::space_name(&format!("removed {index}"));
        last = story.space_record(1, &control, vec![last]);
    }
    let offer = story.offer(1, MEMBER, member, vec![last]);
    let accepted = story.accept_offer(2, offer, vec![offer]);
    let base = story.inputs().len();
    let mut link = accepted;
    for hop in 0..3 {
        link = if hop % 2 == 0 {
            story.hand_over(2, 4, THIRD, third, vec![link])
        } else {
            story.hand_over(4, 2, MEMBER, member, vec![link])
        };
    }
    let mut inputs = story.inputs();
    let late = inputs.split_off(base);
    (inputs, late)
}

/// opus-governance M2: a removed device's records read only their own
/// chain's title records, found by the jump table: ownership records on
/// other chains judge none of them again, and twice the records cost about
/// twice the time.
#[test]
fn a_removed_devices_records_stay_linear_under_its_title_record() {
    let cast = sibling_cast();
    let mut late_judgments = Vec::new();
    let mut timings = Vec::new();
    for records in [200_usize, 400] {
        let (inputs, late) = removed_device_with_records(&cast, records);
        let started = std::time::Instant::now();
        let mut evaluator = evaluate(&inputs);
        let before = evaluator.judgments();
        for input in late {
            let report = evaluator.insert(vec![input]);
            assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        }
        timings.push(started.elapsed());
        late_judgments.push(evaluator.judgments() - before);
        assert_eq!(evaluator.owner(), Some(THIRD));
    }
    eprintln!(
        "M2 removed device, 200 and 400 records: {timings:?}, late judgments {late_judgments:?}"
    );
    assert!(
        late_judgments[1] <= late_judgments[0] + 16,
        "ownership records on other chains judged the removed device's records again: \
         {late_judgments:?}"
    );
    assert!(
        timings[1] <= timings[0] * 3,
        "the removed device's records grew faster than 3x: {timings:?}"
    );
}

/// ADR 0066 section 7: a loss dated before its author's own previous record
/// on its chain is refused, by the evaluator and the fold alike, though no
/// causal parent it names is later than it.
#[test]
fn a_loss_dated_before_its_authors_previous_record_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 79, member_bits());
    let (member, _) = join_both(&mut story);
    story.builder.step = 2_000_000;
    let late = story.invite(0, THIRD, vec![member]);
    story.builder.step = 1;
    let backdated = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member],
    );
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    evaluator.insert(story.inputs());
    assert_eq!(verdict(&evaluator, late), GovernanceVerdict::Effective);
    let refused = ScopedRejectReason::ClockBeforeParent;
    assert_eq!(
        verdict(&evaluator, backdated),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(refused))
    );
    let state = reduce_scoped_space(story.room(), story.history()).unwrap();
    assert_eq!(state.rejection_reason(backdated), Some(&refused));
    assert!(state.is_member(MEMBER), "the backdated kick took nothing");
}

/// Review G1(b): a prune covers only what was signed before it. One whose
/// cutoff lies past its own signing time -- `u64::MAX`, every future
/// message -- is refused by the evaluator and the fold alike.
#[test]
fn a_prune_of_content_to_come_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 80, member_bits());
    join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    story.tick();
    let prune = |before_ms| {
        RoomScopedControlAction::content_pruned(&RoomContentPrunedAction {
            version: WireVersion::new(),
            before_ms,
            kept: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        })
        .unwrap()
    };
    let honest = story.channel_record(0, channel, &prune(5), vec![creation]);
    story.tick();
    let forever = story.channel_record(0, channel, &prune(u64::MAX), vec![honest]);
    let evaluator = assert_order_independent(&story, 80);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, honest, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        forever,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::PruneCutoffAfterSigning,
        )),
    );
}

/// Review G2: a loss is never dated before, beyond the slack, the grant it
/// removes -- here a kick from a chain with no earlier record, naming only
/// the genesis, dated before the membership it ends. The evaluator and the
/// fold refuse it alike.
#[test]
fn a_loss_dated_before_the_grant_it_removes_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 81, member_bits());
    let genesis = story.genesis;
    story.builder.step = 2_000_000;
    let (member, _) = join_both(&mut story);
    story.builder.step = 1;
    let backdated = story.deny(
        1,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![genesis],
    );
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    evaluator.insert(story.inputs());
    let refused = ScopedRejectReason::ClockBeforeParent;
    assert_eq!(
        verdict(&evaluator, backdated),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(refused))
    );
    let state = reduce_scoped_space(story.room(), story.history()).unwrap();
    assert_eq!(state.rejection_reason(backdated), Some(&refused));
    assert!(state.is_member(MEMBER), "the backdated kick took nothing");
}

/// ADR 0066 section 7: the owner voids a kick, which then takes nothing --
/// the kicked member is a member again -- in every arrival order, and the
/// fold agrees. Another member's void, and a void of a member's own leave,
/// change nothing.
#[test]
fn the_owner_voids_a_loss_and_nobody_else_can() {
    let cast = cast();
    let mut story = Story::new(&cast, 82, member_bits());
    let (member, third) = join_both(&mut story);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member, third],
    );
    let void = |target| {
        RoomScopedControlAction::loss_voided(&hub_core::room_scoped_control::RoomLossVoidedAction {
            version: WireVersion::new(),
            loss_operation_id: target,
            ext: Default::default(),
        })
        .unwrap()
    };
    story.tick();
    let stranger_void = story.space_record(2, &void(kick), vec![kick]);
    story.tick();
    let owner_void = story.space_record(0, &void(kick), vec![kick]);
    let leave = story.deny(
        4,
        RoomScopedDenialKind::MEMBER_LEFT,
        THIRD,
        Some(third),
        vec![owner_void],
    );
    story.tick();
    let leave_void = story.space_record(0, &void(leave), vec![leave]);
    let evaluator = assert_order_independent(&story, 82);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        kick,
        no_effect(ScopedRejectReason::LossVoided),
    );
    assert_verdict_matches_fold(&evaluator, &state, owner_void, GovernanceVerdict::Effective);
    assert!(
        evaluator.state().is_member(MEMBER),
        "the voided kick took nothing"
    );
    assert!(state.is_member(MEMBER));
    assert!(!verdict(&evaluator, stranger_void).is_effective());
    assert!(!verdict(&evaluator, leave_void).is_effective());
    assert_eq!(
        verdict(&evaluator, leave),
        GovernanceVerdict::Effective,
        "a leave is never voided"
    );
}

/// Review G2: a manager's mask loss dated just after the genesis, naming the
/// genesis alone, so that it takes `send_message` from every member's whole
/// history. Every member refuses it, in every arrival order.
#[test]
fn a_mask_loss_backdated_to_the_genesis_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 83, member_bits());
    let genesis = story.genesis;
    let (member, third) = join_both(&mut story);
    story.builder.step = 2_000_000;
    let role = story.define_role(0, RoomPermissions::MANAGE_ROLES, vec![member, third]);
    let assignment = story.assign(0, role, MEMBER, member, vec![role]);
    story.builder.step = 4;
    let control = RoomScopedControlAction::space_everyone_permissions_set(
        &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
            version: WireVersion::new(),
            permissions: RoomPermissions::VIEW_CHANNEL,
            ext: Default::default(),
        },
    )
    .unwrap();
    let backdated = story.space_record(3, &control, vec![genesis]);
    let evaluator = assert_order_independent(&story, 83);
    assert_eq!(
        verdict(&evaluator, assignment),
        GovernanceVerdict::Effective
    );
    // Naming only the genesis, it cannot name the assignment it relies on
    // as its authority; naming it, it would be dated before what it names
    // (`a_loss_dated_before_the_grant_it_removes_is_refused` proves that
    // bound in the fold too). The evaluator, which every member judges by,
    // refuses it in every arrival order.
    assert!(matches!(
        verdict(&evaluator, backdated),
        GovernanceVerdict::Reject(_)
    ));
}

/// Space red team #2: one author device's fixes of one removed device's past have effect up to
/// `ROOM_DEVICE_PAST_FIXES_PER_DEVICE`, counted over each fix's causal past; a further fix has
/// no effect and adds no state, so no member grows every member's state without bound.
/// The fold agrees on every verdict.
#[test]
fn fixes_of_one_device_past_the_bound_have_no_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 81, member_bits());
    let (member, third) = join_both(&mut story);
    let mut fixes = Vec::new();
    let mut last = vec![member, third];
    for _ in 0..=hub_core::limits::ROOM_DEVICE_PAST_FIXES_PER_DEVICE {
        let fix = fix_past(&mut story, 0, 1, Vec::new(), last);
        last = vec![fix];
        fixes.push(fix);
    }
    let evaluator = evaluate(&story.inputs());
    let state = fold(&story);
    let (kept, over) = fixes.split_at(hub_core::limits::ROOM_DEVICE_PAST_FIXES_PER_DEVICE);
    for fix in kept {
        assert_verdict_matches_fold(&evaluator, &state, *fix, GovernanceVerdict::Effective);
    }
    for fix in over {
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            *fix,
            no_effect(ScopedRejectReason::DevicePastFixesFull),
        );
    }
}

/// GOV-02: MEMBER's device 3 invited THIRD. The owner kicks MEMBER. MEMBER's other device then
/// signs a fix of device 3 naming no top: the invite loses effect and THIRD with it. The owner
/// voids the fix, and the invite and THIRD's join stand again.
#[test]
fn the_owner_voids_a_kicked_accounts_empty_fix() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_201, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let invite_third = story.invite(3, THIRD, vec![member]);
    let third = story.accept(4, invite_third, vec![invite_third, member]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let fix = fix_past(&mut story, 2, 3, Vec::new(), vec![kick]);
    let cut = evaluate(&story.inputs());
    assert_eq!(cut.membership(THIRD), None);

    story.tick();
    let void = RoomScopedControlAction::loss_voided(
        &hub_core::room_scoped_control::RoomLossVoidedAction {
            version: WireVersion::new(),
            loss_operation_id: fix,
            ext: Default::default(),
        },
    )
    .unwrap();
    let owner_void = story.space_record(0, &void, vec![fix]);
    let evaluator = assert_order_independent(&story, 9_201);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, owner_void, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        fix,
        no_effect(ScopedRejectReason::LossVoided),
    );
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        invite_third,
        GovernanceVerdict::Effective,
    );
    assert_eq!(evaluator.membership(THIRD), Some(third));
}
