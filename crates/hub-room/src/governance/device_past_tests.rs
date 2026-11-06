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

/// A removed owner device (device 1) signs, after its sibling fixed its
/// past, an ownership transfer resting only on what it held before: it has
/// no effect in any arrival order, and the Space stays the owner's.
#[test]
fn a_removed_owner_devices_transfer_after_the_fix_has_no_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 71, member_bits());
    let (member, third) = join_both(&mut story);
    let fix = fix_past(&mut story, 0, 1, Vec::new(), vec![member, third]);
    let transfer = story.transfer(1, MEMBER, member, vec![member, third]);
    // C1: a later fix -- the sibling authoring again after it held the transfer -- keeps
    // nothing its first fix did not.
    let top = top_of(&story, transfer);
    let later = fix_past(&mut story, 0, 1, vec![top], vec![fix, transfer]);
    let evaluator = assert_order_independent(&story, 71);
    assert_eq!(verdict(&evaluator, fix), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, later), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, transfer),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
    assert_eq!(evaluator.owner(), Some(OWNER));
    let state = fold(&story);
    assert_eq!(
        state.ineffective_reason(transfer),
        Some(&ScopedRejectReason::DeviceRevoked)
    );
    assert_eq!(state.owner_account_id(), Some(OWNER));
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
/// new (C1).
#[test]
fn a_later_fix_keeps_nothing_new() {
    let cast = cast();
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
    let full = fix_past(&mut story, 0, 1, tops, vec![narrow]);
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

/// H1: a fix signed by a device a fix it had seen fixed -- a removed device -- has no effect,
/// so a removed device never covers another.
#[test]
fn a_removed_devices_fix_has_no_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 77, member_bits());
    let (member, third) = join_both(&mut story);
    let invite = story.invite(3, THIRD, vec![third]);
    let top = top_of(&story, invite);
    let honest = fix_past(&mut story, 2, 3, vec![top], vec![invite]);
    let cover = fix_past(&mut story, 3, 2, Vec::new(), vec![member, honest]);
    let evaluator = assert_order_independent(&story, 77);
    assert_eq!(
        verdict(&evaluator, cover),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
    assert_eq!(verdict(&evaluator, invite), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, honest), GovernanceVerdict::Effective);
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
