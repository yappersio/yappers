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
    tops: Vec<RoomDevicePastTop>,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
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
    let evaluator = assert_order_independent(&story, 71);
    assert_eq!(verdict(&evaluator, fix), GovernanceVerdict::Effective);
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
    let fix = fix_past(&mut story, 2, 3, Vec::new(), vec![past_invite]);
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

/// In a channel's scope a fix keeps the top it names and what that top rests
/// on; two fixes combine by union, so the fuller one keeps more.
#[test]
fn two_fixes_keep_the_union_of_their_channel_tops() {
    let cast = cast();
    let mut story = Story::new(&cast, 74, member_bits());
    let (member, third) = join_both(&mut story);
    let (channel, created) = story.create_channel(1);
    let first = story.rename_channel(1, channel, vec![created]);
    let second = story.rename_channel(1, channel, vec![first]);
    let scope_id =
        derive_room_scope_id(&super::super::channel_scope(story.room(), channel)).unwrap();
    let narrow = fix_past(
        &mut story,
        0,
        1,
        vec![RoomDevicePastTop {
            scope_id,
            author_seq: 2,
            operation_id: first,
        }],
        vec![member, third],
    );
    let inputs = story.inputs();
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    evaluator.insert(inputs.clone());
    for kept in [created, first] {
        assert_eq!(verdict(&evaluator, kept), GovernanceVerdict::Effective);
    }
    assert_eq!(
        verdict(&evaluator, second),
        no_effect(ScopedRejectReason::DeviceRevoked)
    );
    let full = fix_past(
        &mut story,
        0,
        1,
        vec![RoomDevicePastTop {
            scope_id,
            author_seq: 3,
            operation_id: second,
        }],
        vec![narrow],
    );
    let evaluator = assert_order_independent(&story, 74);
    assert_eq!(verdict(&evaluator, full), GovernanceVerdict::Effective);
    for kept in [created, first, second] {
        assert_eq!(verdict(&evaluator, kept), GovernanceVerdict::Effective);
    }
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
    let backdated = story.invite(0, THIRD, vec![invite]);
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
