use hub_core::room_permissions::RoomPermissions;
use hub_core::{
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId},
    room::RoomName,
    room_scoped_control::{
        GroupChannelSeeds, RoomDescription, RoomScopedGenesisIdBody, RoomSpaceCreatedAction,
        RoomSpaceCreatedKind, RoomSpaceUpdatedAction, SpaceKind, derive_room_scoped_room_id,
    },
    wire::WireVersion,
};

fn genesis(group: bool) -> RoomScopedGenesisIdBody {
    RoomScopedGenesisIdBody {
        version: WireVersion::new(),
        space_kind: if group {
            SpaceKind::GROUP
        } else {
            SpaceKind::SPACE
        },
        group_channels: group.then_some(GroupChannelSeeds {
            text_nonce: [201; 32],
            voice_nonce: [202; 32],
        }),
        creator_account_id: AccountId::from_bytes([2; 32]),
        creator_device_id: DeviceId::from_bytes([5; 32]),
        creator_device_generation: 1,
        nonce: [9; 32],
    }
}

#[test]
fn group_genesis_canonical_golden_and_current_space_baseline() {
    for group in [false, true] {
        let identity = genesis(group);
        // Independently assembled current required field order, not the encoder's output.
        let mut expected = vec![1, if group { 2 } else { 1 }, u8::from(group)];
        if group {
            expected.extend([201; 32]);
            expected.extend([202; 32]);
        }
        expected.extend([2; 32]);
        expected.extend([5; 32]);
        expected.push(1);
        expected.extend([9; 32]);
        assert_eq!(encode_canonical_body(&identity).unwrap(), expected);
        assert_eq!(
            decode_canonical_body::<RoomScopedGenesisIdBody>(&expected).unwrap(),
            identity
        );
        for cut in 0..expected.len() {
            assert!(decode_canonical_body::<RoomScopedGenesisIdBody>(&expected[..cut]).is_err());
        }
        let mut trailing = expected.clone();
        trailing.push(0);
        assert!(decode_canonical_body::<RoomScopedGenesisIdBody>(&trailing).is_err());
    }
}

#[test]
fn group_kind_and_both_slots_are_identity_bound_and_closed() {
    let original = genesis(true);
    let id = derive_room_scoped_room_id(&original).unwrap();
    assert_eq!(
        id.as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        "a848d720a7c9db16eece87a1ba35ed5d0f8deac0de38ff82f8d6bc5ad3eb739e"
    );
    assert_ne!(id, derive_room_scoped_room_id(&genesis(false)).unwrap());
    for text in [false, true] {
        let mut changed = original;
        let slots = changed.group_channels.as_mut().unwrap();
        if text {
            slots.text_nonce = [203; 32];
        } else {
            slots.voice_nonce = [203; 32];
        }
        assert_ne!(id, derive_room_scoped_room_id(&changed).unwrap());
    }
    for code in [0, 3, 127, 65535] {
        assert!(!SpaceKind::from_code(code).unwrap().is_known());
    }
    let mut unsupported_version = encode_canonical_body(&original).unwrap();
    unsupported_version[0] = 2;
    assert!(decode_canonical_body::<RoomScopedGenesisIdBody>(&unsupported_version).is_err());
    let mut unknown = encode_canonical_body(&original).unwrap();
    unknown[1] = 3;
    assert!(matches!(
        decode_canonical_body::<RoomScopedGenesisIdBody>(&unknown),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));
    for (nonce, kind) in [
        (201, hub_core::room_scoped_control::RoomChannelType::TEXT),
        (202, hub_core::room_scoped_control::RoomChannelType::VOICE),
    ] {
        let mut preimage = vec![1];
        preimage.extend(id.as_bytes());
        preimage.extend([nonce; 32]);
        let expected = hub_core::ids::RoomChannelId::from_bytes(blake3::derive_key(
            "hub.room-channel-id.v1",
            &preimage,
        ));
        let actual = hub_core::room_document::derive_room_channel_id(
            &hub_core::room_document::RoomChannelIdBody {
                version: WireVersion::new(),
                room_id: id,
                nonce: [nonce; 32],
            },
        )
        .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(original.group_channel_type(id, expected), Some(kind));
    }
}

#[test]
fn group_genesis_rejects_invalid_slots_and_management_mask() {
    let mut identity = genesis(true);
    identity.group_channels = None;
    assert!(encode_canonical_body(&identity).is_err());
    identity.group_channels = Some(GroupChannelSeeds {
        text_nonce: [0; 32],
        voice_nonce: [202; 32],
    });
    assert!(encode_canonical_body(&identity).is_err());
    identity.group_channels = Some(GroupChannelSeeds {
        text_nonce: [202; 32],
        voice_nonce: [202; 32],
    });
    assert!(encode_canonical_body(&identity).is_err());
    identity = genesis(false);
    identity.group_channels = genesis(true).group_channels;
    assert!(encode_canonical_body(&identity).is_err());
    let mut action = RoomSpaceCreatedAction {
        version: WireVersion::new(),
        kind: RoomSpaceCreatedKind::GENESIS,
        genesis: genesis(true),
        name: RoomName::new("Circle".into()).unwrap(),
        default_member_permissions: RoomPermissions::GROUP_MEMBER_DEFAULT,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&action).is_ok());
    for bit in [
        RoomPermissions::MANAGE_SPACE,
        RoomPermissions::MANAGE_ROLES,
        RoomPermissions::KICK,
        RoomPermissions::from_bits(1 << 63),
    ] {
        action.default_member_permissions = RoomPermissions::GROUP_MEMBER_DEFAULT.union(bit);
        assert!(encode_canonical_body(&action).is_err());
    }
}

#[test]
fn group_info_fields_are_required_options_bounded_and_independent() {
    let mut action = RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: None,
        description: Some(RoomDescription::new("Friends".into()).unwrap()),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&action).unwrap();
    assert_eq!(
        bytes,
        [1, 0, 1, 7, b'F', b'r', b'i', b'e', b'n', b'd', b's']
    );
    assert_eq!(
        decode_canonical_body::<RoomSpaceUpdatedAction>(&bytes).unwrap(),
        action
    );
    assert!(decode_canonical_body::<RoomSpaceUpdatedAction>(&bytes[..bytes.len() - 1]).is_err());
    // The required description Option tag cannot be omitted after a complete name.
    assert!(
        decode_canonical_body::<RoomSpaceUpdatedAction>(&[
            1, 1, 6, b'C', b'i', b'r', b'c', b'l', b'e'
        ])
        .is_err()
    );
    action.description = None;
    assert!(encode_canonical_body(&action).is_err());
    action.name = Some(RoomName::new("Circle".into()).unwrap());
    assert!(encode_canonical_body(&action).is_ok());
    for invalid in [" leading", "trailing ", "bad\tinfo"] {
        action.description = Some(RoomDescription::new(invalid.into()).unwrap());
        assert!(encode_canonical_body(&action).is_err());
    }
    assert!(RoomDescription::new("x".repeat(1025)).is_err());
    action.description = Some(RoomDescription::new(String::new()).unwrap());
    assert!(encode_canonical_body(&action).is_ok());
}

#[test]
fn group_edit_info_bit_is_assignable_without_management() {
    let edit_info = 1_u64 << 17;
    assert_ne!(RoomPermissions::ALL_ASSIGNABLE.bits() & edit_info, 0);
    assert_eq!(RoomPermissions::MANAGE_SPACE.bits() & edit_info, 0);
    assert_eq!(RoomPermissions::CHANNEL_OVERRIDABLE.bits() & edit_info, 0);
}

#[test]
fn only_a_group_may_go_unnamed() {
    let unnamed = |group: bool| RoomSpaceCreatedAction {
        version: WireVersion::new(),
        kind: RoomSpaceCreatedKind::GENESIS,
        genesis: genesis(group),
        name: RoomName::new(String::new()).unwrap(),
        default_member_permissions: if group {
            RoomPermissions::GROUP_MEMBER_DEFAULT
        } else {
            RoomPermissions::VIEW_CHANNEL
        },
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&unnamed(true)).is_ok());
    assert!(encode_canonical_body(&unnamed(false)).is_err());
    let mut padded = unnamed(true);
    padded.name = RoomName::new(" ".into()).unwrap();
    assert!(encode_canonical_body(&padded).is_err());
    let unname = RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new(String::new()).unwrap()),
        description: None,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&unname).is_ok());
}
