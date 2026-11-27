//! P-MODERATION-SCALE slice MS1: the four moderation kinds' codes, golden
//! bytes, shape rules and the governance subjects they write.

use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomChannelId, RoomOperationId},
    limits::{CHANNEL_SLOW_MODE_MAX_SECONDS, NEW_MEMBER_WAIT_MAX_MINUTES, ROOM_CONTENT_PRUNE_KEPT},
    room_moderation_controls::*,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedControlAction, RoomScopedControlKind,
    },
    room_scoped_governance::{ChannelField, SpaceField, SubjectKey, UnknownGovernancePart},
    wire::WireVersion,
};

fn purge(subject: [u8; 32], since_ms: u64) -> RoomMemberPurgedAction {
    RoomMemberPurgedAction {
        version: WireVersion::new(),
        subject_account_id: AccountId::from_bytes(subject),
        since_ms,
        ext: Default::default(),
    }
}

fn prune(before_ms: u64, kept: Vec<RoomOperationId>) -> RoomContentPrunedAction {
    RoomContentPrunedAction {
        version: WireVersion::new(),
        before_ms,
        kept: BoundedVec::new(kept).unwrap(),
        ext: Default::default(),
    }
}

fn slow_mode(seconds: u32) -> RoomChannelSlowModeSetAction {
    RoomChannelSlowModeSetAction {
        version: WireVersion::new(),
        seconds,
        ext: Default::default(),
    }
}

fn wait(minutes: u32) -> RoomNewMemberWaitSetAction {
    RoomNewMemberWaitSetAction {
        version: WireVersion::new(),
        minutes,
        ext: Default::default(),
    }
}

fn timeout(subject: [u8; 32], until_ms: u64) -> RoomMemberTimedOutAction {
    RoomMemberTimedOutAction {
        version: WireVersion::new(),
        subject_account_id: AccountId::from_bytes(subject),
        until_ms,
        ext: Default::default(),
    }
}

fn guard(lockdown: bool, max_joins: u32, per_minutes: u32) -> RoomSpaceJoinGuardSetAction {
    RoomSpaceJoinGuardSetAction {
        version: WireVersion::new(),
        lockdown,
        max_joins,
        per_minutes,
        invite_generation: 3,
        ext: Default::default(),
    }
}

/// Moderation pack (2026-11-27): the timeout and the join guard are
/// critical codes, round-trip, and refuse their malformed shapes.
#[test]
fn moderation_pack_kinds_round_trip_and_refuse_malformed_shapes() {
    for (code, kind) in [
        (
            MEMBER_TIMED_OUT_KIND_CODE,
            RoomScopedControlKind::MEMBER_TIMED_OUT,
        ),
        (
            SPACE_JOIN_GUARD_SET_KIND_CODE,
            RoomScopedControlKind::SPACE_JOIN_GUARD_SET,
        ),
    ] {
        assert_eq!(code % 2, 1, "a moderation kind changes what counts");
        assert_eq!(RoomScopedControlKind::from_code(code).unwrap(), kind);
    }
    for action in [timeout([5; 32], 0), timeout([5; 32], u64::MAX)] {
        let encoded = encode_canonical_body(&action).unwrap();
        assert!(encoded.len() <= RoomMemberTimedOutAction::MAX_BODY_BYTES);
        assert_eq!(
            decode_canonical_body::<RoomMemberTimedOutAction>(&encoded).unwrap(),
            action
        );
    }
    assert!(encode_canonical_body(&timeout([0; 32], 9)).is_err());
    for action in [guard(false, 0, 0), guard(true, u32::MAX, u32::MAX)] {
        let encoded = encode_canonical_body(&action).unwrap();
        assert!(encoded.len() <= RoomSpaceJoinGuardSetAction::MAX_BODY_BYTES);
        assert_eq!(
            decode_canonical_body::<RoomSpaceJoinGuardSetAction>(&encoded).unwrap(),
            action
        );
    }
    assert!(encode_canonical_body(&guard(false, 3, 0)).is_err());
    assert!(encode_canonical_body(&guard(false, 0, 3)).is_err());
    let field = SubjectKey::SpaceField(SpaceField::JoinGuard);
    assert_eq!(encode_canonical_body(&field).unwrap(), [0x01, 0x0d]);
    assert!(UnknownGovernancePart::Subject(SpaceField::JoinGuard.code()).is_critical());
}

#[test]
fn moderation_kinds_are_critical_known_codes() {
    let kinds = [
        (
            MEMBER_PURGED_KIND_CODE,
            RoomScopedControlKind::MEMBER_PURGED,
        ),
        (
            CONTENT_PRUNED_KIND_CODE,
            RoomScopedControlKind::CONTENT_PRUNED,
        ),
        (
            CHANNEL_SLOW_MODE_SET_KIND_CODE,
            RoomScopedControlKind::CHANNEL_SLOW_MODE_SET,
        ),
        (
            NEW_MEMBER_WAIT_SET_KIND_CODE,
            RoomScopedControlKind::NEW_MEMBER_WAIT_SET,
        ),
    ];
    let codes: Vec<u16> = kinds.iter().map(|(code, _)| *code).collect();
    assert_eq!(codes, [45, 47, 49, 51]);
    for (code, kind) in kinds {
        assert_eq!(code % 2, 1, "a moderation kind changes what content counts");
        assert_eq!(RoomScopedControlKind::from_code(code).unwrap(), kind);
    }
}

#[test]
fn moderation_bodies_have_exact_golden_bytes() {
    let action = purge([0x11; 32], 300);
    let mut golden = vec![1];
    golden.extend([0x11; 32]);
    golden.extend([0xac, 0x02]);
    assert_eq!(encode_canonical_body(&action).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<RoomMemberPurgedAction>(&golden).unwrap(),
        action
    );

    let action = prune(1_000, vec![RoomOperationId::from_bytes([2; 32])]);
    let mut golden = vec![1, 0xe8, 0x07, 1];
    golden.extend([2; 32]);
    assert_eq!(encode_canonical_body(&action).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<RoomContentPrunedAction>(&golden).unwrap(),
        action
    );
    assert_eq!(
        encode_canonical_body(&prune(1_000, Vec::new())).unwrap(),
        [1, 0xe8, 0x07, 0]
    );

    assert_eq!(encode_canonical_body(&slow_mode(30)).unwrap(), [1, 30]);
    assert_eq!(
        encode_canonical_body(&slow_mode(CHANNEL_SLOW_MODE_MAX_SECONDS)).unwrap(),
        [1, 0xe0, 0xa8, 0x01]
    );
    assert_eq!(encode_canonical_body(&wait(10)).unwrap(), [1, 10]);
    assert_eq!(
        decode_canonical_body::<RoomNewMemberWaitSetAction>(&[1, 0]).unwrap(),
        wait(0)
    );
}

#[test]
fn moderation_bodies_refuse_malformed_shapes() {
    assert!(encode_canonical_body(&purge([0; 32], 0)).is_err());
    assert!(encode_canonical_body(&prune(0, Vec::new())).is_err());
    let low = RoomOperationId::from_bytes([1; 32]);
    let high = RoomOperationId::from_bytes([2; 32]);
    assert!(encode_canonical_body(&prune(5, vec![high, low])).is_err());
    assert!(encode_canonical_body(&prune(5, vec![low, low])).is_err());
    assert!(encode_canonical_body(&prune(5, vec![RoomOperationId::from_bytes([0; 32])])).is_err());
    assert_eq!(
        encode_canonical_body(&slow_mode(CHANNEL_SLOW_MODE_MAX_SECONDS + 1)).unwrap(),
        [1, 0xe1, 0xa8, 0x01]
    );
    assert_eq!(
        encode_canonical_body(&wait(NEW_MEMBER_WAIT_MAX_MINUTES + 1)).unwrap(),
        [1, 0xa1, 0x0b]
    );
    assert_eq!(
        decode_canonical_body::<RoomNewMemberWaitSetAction>(&[1, 0xa1, 0x0b]).unwrap(),
        wait(NEW_MEMBER_WAIT_MAX_MINUTES + 1)
    );
}

#[test]
fn a_small_slow_mode_encodes_to_the_same_bytes_as_before() {
    assert_eq!(encode_canonical_body(&slow_mode(30)).unwrap(), [1, 0x1e]);
}

#[test]
fn a_slow_mode_above_u16_round_trips() {
    let value = slow_mode(70_000);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(encoded, [1, 0xf0, 0xa2, 0x04]);
    assert_eq!(
        decode_canonical_body::<RoomChannelSlowModeSetAction>(&encoded).unwrap(),
        value
    );
}

#[test]
fn a_slow_mode_above_the_product_limit_decodes() {
    let value = slow_mode(hub_core::limits::CHANNEL_SLOW_MODE_MAX_SECONDS + 1);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomChannelSlowModeSetAction>(&encoded).unwrap(),
        value
    );
}

#[test]
fn a_new_member_wait_above_the_product_limit_decodes() {
    let value = wait(hub_core::limits::NEW_MEMBER_WAIT_MAX_MINUTES + 1);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomNewMemberWaitSetAction>(&encoded).unwrap(),
        value
    );
}

#[test]
fn a_full_prune_fits_its_body_bound() {
    let kept: Vec<RoomOperationId> = (1..=ROOM_CONTENT_PRUNE_KEPT)
        .map(|index| RoomOperationId::from_bytes([u8::try_from(index).unwrap(); 32]))
        .collect();
    let action = prune(u64::MAX, kept);
    let encoded = encode_canonical_body(&action).unwrap();
    assert!(encoded.len() <= RoomContentPrunedAction::MAX_BODY_BYTES);
    assert_eq!(
        decode_canonical_body::<RoomContentPrunedAction>(&encoded).unwrap(),
        action
    );
}

#[test]
fn moderation_controls_decode_as_their_own_actions() {
    let control = RoomScopedControlAction::member_purged(&purge([3; 32], 7)).unwrap();
    assert_eq!(control.kind, RoomScopedControlKind::MEMBER_PURGED);
    assert!(matches!(
        control.decode(),
        Ok(DecodedRoomScopedControlAction::MemberPurged(action)) if action == purge([3; 32], 7)
    ));
    let control = RoomScopedControlAction::content_pruned(&prune(9, Vec::new())).unwrap();
    assert!(matches!(
        control.decode(),
        Ok(DecodedRoomScopedControlAction::ContentPruned(_))
    ));
    let control = RoomScopedControlAction::channel_slow_mode_set(&slow_mode(5)).unwrap();
    assert!(matches!(
        control.decode(),
        Ok(DecodedRoomScopedControlAction::ChannelSlowModeSet(action)) if action.seconds == 5
    ));
    let control = RoomScopedControlAction::new_member_wait_set(&wait(30)).unwrap();
    assert!(matches!(
        control.decode(),
        Ok(DecodedRoomScopedControlAction::NewMemberWaitSet(action)) if action.minutes == 30
    ));
}

/// The settings' subjects are odd field codes: a build that does not know
/// them reads a critical unknown subject and stops managing the Space.
#[test]
fn moderation_setting_subjects_are_critical_field_codes() {
    let wait = SubjectKey::SpaceField(SpaceField::NewMemberWait);
    assert_eq!(encode_canonical_body(&wait).unwrap(), [0x01, 0x07]);
    assert_eq!(wait.unknown_code(), None);
    let channel_id = RoomChannelId::from_bytes([0x82; 32]);
    let slow = SubjectKey::ChannelField {
        channel_id,
        field: ChannelField::SlowMode,
    };
    let mut golden = vec![0x0c];
    golden.extend([0x82; 32]);
    golden.push(0x05);
    assert_eq!(encode_canonical_body(&slow).unwrap(), golden);
    assert_eq!(decode_canonical_body::<SubjectKey>(&golden).unwrap(), slow);
    for code in [
        SpaceField::NewMemberWait.code(),
        ChannelField::SlowMode.code(),
    ] {
        assert!(UnknownGovernancePart::Subject(code).is_critical());
    }
}
