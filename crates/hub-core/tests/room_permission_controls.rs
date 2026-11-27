use hub_core::{
    codec::{
        CanonicalBody, CanonicalWireError, OpaqueExtensions, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    ids::RoomOperationId,
    room_permission_controls::*,
    room_permissions::RoomPermissions,
    room_scoped_control::RoomScopedControlKind,
    room_scoped_governance::UnknownSubjectBody,
    wire::WireVersion,
};

fn override_action(
    target: RoomPermissionOverrideTarget,
    allow: u64,
    deny: u64,
) -> RoomChannelPermissionOverrideSetAction {
    RoomChannelPermissionOverrideSetAction {
        version: WireVersion::new(),
        target,
        allow: RoomPermissions::from_bits(allow),
        deny: RoomPermissions::from_bits(deny),
        ext: Default::default(),
    }
}

#[test]
fn permission_body_codecs_have_exact_golden_bytes() {
    assert_eq!(SPACE_EVERYONE_PERMISSIONS_SET_KIND_CODE, 41);
    assert_eq!(CHANNEL_PERMISSION_OVERRIDE_SET_KIND_CODE, 43);
    assert_eq!(SPACE_EVERYONE_PERMISSIONS_SET_KIND_CODE % 2, 1);
    assert_eq!(CHANNEL_PERMISSION_OVERRIDE_SET_KIND_CODE % 2, 1);
    assert_eq!(
        RoomScopedControlKind::from_code(41).unwrap(),
        RoomScopedControlKind::SPACE_EVERYONE_PERMISSIONS_SET
    );
    assert_eq!(
        RoomScopedControlKind::from_code(43).unwrap(),
        RoomScopedControlKind::CHANNEL_PERMISSION_OVERRIDE_SET
    );
    assert_eq!(
        RoomPermissions::ALL_ASSIGNABLE.bits(),
        0x7ff_ffff,
        "the current permission registry includes MIRROR_SPACE, INSTALL_APP, the soundboard bits, MANAGE_EXPRESSIONS, MODERATE_MEMBERS and the thread bits"
    );
    let everyone = RoomSpaceEveryonePermissionsSetAction {
        version: WireVersion::new(),
        permissions: RoomPermissions::from_bits(0x1ffff),
        ext: Default::default(),
    };
    assert_eq!(
        encode_canonical_body(&everyone).unwrap(),
        [1, 0xff, 0xff, 7]
    );
    let action = override_action(
        RoomPermissionOverrideTarget::Everyone,
        1 << ATTACH_FILES_BIT,
        1 << 12,
    );
    assert_eq!(
        encode_canonical_body(&action).unwrap(),
        [1, 1, 0, 0x80, 0x80, 1, 0x80, 0x20]
    );
    let role = override_action(
        RoomPermissionOverrideTarget::Role {
            role_id: RoomOperationId::from_bytes([7; 32]),
        },
        0,
        1 << STREAM_BIT,
    );
    let mut golden = vec![1, 2, 32];
    golden.extend([7; 32]);
    golden.extend([0, 0x80, 0x80, 4]);
    assert_eq!(encode_canonical_body(&role).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<RoomChannelPermissionOverrideSetAction>(&golden).unwrap(),
        role
    );
}

#[test]
fn permission_body_unknown_semantics_remain_critical_and_malformed_shapes_stay_rejected() {
    let mut action = override_action(RoomPermissionOverrideTarget::Everyone, 1 << 14, 1 << 14);
    assert!(encode_canonical_body(&action).is_err());
    action = override_action(
        RoomPermissionOverrideTarget::Everyone,
        RoomPermissions::SEND_MESSAGE.bits(),
        0,
    );
    assert!(encode_canonical_body(&action).is_err());
    action = override_action(
        RoomPermissionOverrideTarget::Role {
            role_id: RoomOperationId::from_bytes([0; 32]),
        },
        0,
        0,
    );
    assert!(encode_canonical_body(&action).is_err());
    for action in [
        override_action(
            RoomPermissionOverrideTarget::Unknown {
                code: 99,
                body: UnknownSubjectBody::new(b"future target exact").unwrap(),
            },
            0,
            0,
        ),
        override_action(RoomPermissionOverrideTarget::Everyone, 1 << 63, 0),
    ] {
        let mut raw = postcard::to_allocvec(&action).unwrap();
        assert_eq!(
            raw.pop(),
            Some(0),
            "empty extension region is canonically absent"
        );
        assert!(matches!(
            decode_canonical_body::<RoomChannelPermissionOverrideSetAction>(&raw),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(43)))
        ));
        let mut serde_bytes = raw.clone();
        serde_bytes.push(0);
        let retained: RoomChannelPermissionOverrideSetAction =
            postcard::from_bytes(&serde_bytes).unwrap();
        let mut reencoded = postcard::to_allocvec(&retained).unwrap();
        assert_eq!(reencoded.pop(), Some(0));
        assert_eq!(
            reencoded, raw,
            "unsupported selector/mask stays exact; no subset can be granted"
        );
    }
    assert!(postcard::from_bytes::<RoomPermissionOverrideTarget>(&[2, 31]).is_err());
    assert!(
        postcard::to_allocvec(&RoomPermissionOverrideTarget::Unknown {
            code: 1,
            body: UnknownSubjectBody::new(&[]).unwrap(),
        })
        .is_err(),
        "one canonical selector has one typed meaning"
    );
    assert!(
        decode_canonical_body::<RoomChannelPermissionOverrideSetAction>(&[1, 2, 32, 7]).is_err()
    );
}

#[test]
fn permission_body_bounds_count_actual_u64_fields_and_whole_extension_region() {
    // Exactly256 encoded extension bytes: two-byte region length, field2,
    // two-byte value length and251 value bytes.
    let mut ext_bytes = vec![0xfe, 1, 2, 0xfb, 1];
    ext_bytes.extend([8; 251]);
    let ext: OpaqueExtensions = postcard::from_bytes(&ext_bytes).unwrap();
    let everyone = RoomSpaceEveryonePermissionsSetAction {
        version: WireVersion::new(),
        permissions: RoomPermissions::from_bits(u64::MAX),
        ext,
    };
    let encoded = encode_canonical_body(&everyone).unwrap();
    assert_eq!(
        encoded.len(),
        RoomSpaceEveryonePermissionsSetAction::MAX_BODY_BYTES
    );
    assert_eq!(
        decode_canonical_body::<RoomSpaceEveryonePermissionsSetAction>(&encoded).unwrap(),
        everyone
    );
    assert_eq!(encode_canonical_body(&everyone).unwrap(), encoded);
    assert!(matches!(
        decode_canonical_body::<RoomSpaceEveryonePermissionsSetAction>(&vec![
            0;
            RoomSpaceEveryonePermissionsSetAction::MAX_BODY_BYTES
                + 1
        ]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    let action = override_action(
        RoomPermissionOverrideTarget::Everyone,
        1 << PIN_MESSAGES_BIT,
        0,
    );
    let mut bytes = encode_canonical_body(&action).unwrap();
    bytes.extend([3, 3, 1, 9]);
    assert!(matches!(
        decode_canonical_body::<RoomChannelPermissionOverrideSetAction>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
}

#[test]
fn learned_permission_subjects_use_the_opaque_length_prefixed_wire_form() {
    use hub_core::{
        bounded::BoundedBytes, ids::RoomChannelId, limits::UNKNOWN_SUBJECT_BODY_BYTES,
        room_scoped_governance::SubjectKey,
    };
    let everyone = SubjectKey::Everyone;
    let opaque = postcard::to_allocvec(&(
        21_u16,
        BoundedBytes::<UNKNOWN_SUBJECT_BODY_BYTES>::new(Vec::new()).unwrap(),
    ))
    .unwrap();
    assert_eq!(postcard::to_allocvec(&everyone).unwrap(), opaque);
    assert_eq!(
        postcard::from_bytes::<SubjectKey>(&opaque).unwrap(),
        everyone
    );
    for target in [
        RoomPermissionOverrideTarget::Everyone,
        RoomPermissionOverrideTarget::Role {
            role_id: RoomOperationId::from_bytes([9; 32]),
        },
    ] {
        let channel_id = RoomChannelId::from_bytes([8; 32]);
        let body = postcard::to_allocvec(&(channel_id, target)).unwrap();
        let opaque = postcard::to_allocvec(&(
            23_u16,
            BoundedBytes::<UNKNOWN_SUBJECT_BODY_BYTES>::new(body).unwrap(),
        ))
        .unwrap();
        let subject = SubjectKey::PermissionOverride { channel_id, target };
        assert_eq!(postcard::to_allocvec(&subject).unwrap(), opaque);
        assert_eq!(
            postcard::from_bytes::<SubjectKey>(&opaque).unwrap(),
            subject
        );
        // A trailing byte after the subject is not canonical; postcard alone
        // reads a prefix, so the canonical body decoder is the check.
        let mut trailing = opaque;
        trailing.push(0);
        assert!(decode_canonical_body::<SubjectKey>(&trailing).is_err());
        // A trailing byte inside the length-prefixed body is not either.
        let mut padded = postcard::to_allocvec(&(channel_id, target)).unwrap();
        padded.push(0);
        let padded = postcard::to_allocvec(&(
            23_u16,
            BoundedBytes::<UNKNOWN_SUBJECT_BODY_BYTES>::new(padded).unwrap(),
        ))
        .unwrap();
        assert!(postcard::from_bytes::<SubjectKey>(&padded).is_err());
    }
    assert!(postcard::from_bytes::<SubjectKey>(&[21, 1, 0]).is_err());
    for tag in [20_u16, 22] {
        let opaque = postcard::to_allocvec(&(
            tag,
            BoundedBytes::<UNKNOWN_SUBJECT_BODY_BYTES>::new(vec![7]).unwrap(),
        ))
        .unwrap();
        let unknown = postcard::from_bytes::<SubjectKey>(&opaque).unwrap();
        assert_eq!(unknown.unknown_code(), Some(tag));
        assert_eq!(postcard::to_allocvec(&unknown).unwrap(), opaque);
    }
}

/// MIRROR_SPACE is Space-level: a channel override can neither allow nor
/// deny it.
#[test]
fn mirror_space_is_not_channel_overridable() {
    let mirror = RoomPermissions::MIRROR_SPACE.bits();
    assert!(
        encode_canonical_body(&override_action(
            RoomPermissionOverrideTarget::Everyone,
            mirror,
            0
        ))
        .is_err()
    );
    assert!(
        encode_canonical_body(&override_action(
            RoomPermissionOverrideTarget::Everyone,
            0,
            mirror
        ))
        .is_err()
    );
    assert!(!RoomPermissions::CHANNEL_OVERRIDABLE.contains(RoomPermissions::MIRROR_SPACE));
}
