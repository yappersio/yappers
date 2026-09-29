use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domain::{ProfileDisplayName, ProfileSmallAvatar},
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId, ManifestId, RoomId},
    limits::{
        DISPLAY_NAME_BYTES, PROFILE_SMALL_AVATAR_BYTES, PROFILE_SMALL_AVATAR_MAX_DIMENSION,
        ROOM_MEMBER_PROFILE_CARD_BYTES, ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES,
    },
    message::MessageType,
    room_member_profile_card::*,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

fn bytes(source: &str, name: &str) -> Vec<u8> {
    let hex = source
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/room-member-profile-card-vectors.txt"),
        name,
    )
}

const ISSUED_AT_MS: u64 = 1_790_000_000_000;

fn name(value: &str) -> ProfileDisplayName {
    ProfileDisplayName::new(value.to_owned()).unwrap()
}

/// The vector's card: revision 7 of the display name "Ada".
fn unsigned() -> RoomMemberProfileCardUnsigned {
    RoomMemberProfileCardUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        account_id: AccountId::from_bytes([3; 32]),
        manifest_id: ManifestId::from_bytes([4; 32]),
        manifest_generation: 2,
        signer_device_id: DeviceId::from_bytes([5; 32]),
        signer_device_generation: 1,
        signer_public_key: Ed25519PublicKey::from_bytes(vector("public_key").try_into().unwrap()),
        profile_revision: 7,
        display_name: name("Ada"),
        issued_at_ms: ISSUED_AT_MS,
        friend_code: None,
        small_avatar: None,
    }
}

/// The vector's renamed card, revision 8 thirty seconds later.
fn renamed() -> RoomMemberProfileCardUnsigned {
    RoomMemberProfileCardUnsigned {
        profile_revision: 8,
        display_name: name("Ada Lovelace"),
        issued_at_ms: ISSUED_AT_MS + 30_000,
        ..unsigned()
    }
}

/// Test round 1, T9: the vector's card with a photo, revision 9 a minute
/// after the first, carrying the vector's 1x1 PNG.
fn with_avatar() -> RoomMemberProfileCardUnsigned {
    RoomMemberProfileCardUnsigned {
        profile_revision: 9,
        issued_at_ms: ISSUED_AT_MS + 60_000,
        small_avatar: Some(ProfileSmallAvatar::new(vector("avatar_png")).unwrap()),
        ..unsigned()
    }
}

/// A PNG container of `width` x `height` and exactly `total` bytes, its
/// `IDAT` filler; a small avatar's checks read no pixel and no CRC.
fn png(width: u32, height: u32, total: usize) -> Vec<u8> {
    let mut encoded = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        encoded.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        encoded.extend_from_slice(kind);
        encoded.extend_from_slice(data);
        encoded.extend_from_slice(&[0; 4]);
    };
    let mut header = width.to_be_bytes().to_vec();
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &header);
    chunk(b"IDAT", &vec![0x78; total - 57]);
    chunk(b"IEND", &[]);
    assert_eq!(encoded.len(), total);
    encoded
}

fn avatar(bytes: Vec<u8>) -> Option<ProfileSmallAvatar> {
    Some(ProfileSmallAvatar::new(bytes).unwrap())
}

fn signed(unsigned: RoomMemberProfileCardUnsigned) -> RoomMemberProfileCard {
    RoomMemberProfileCard {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

#[test]
fn room_member_profile_card_matches_independent_vectors() {
    for (label, expected) in [
        ("card", unsigned()),
        ("renamed", renamed()),
        ("avatar", with_avatar()),
    ] {
        let encoded = encode_canonical_body(&expected).unwrap();
        assert_eq!(encoded, vector(&format!("{label}.unsigned")), "{label}");
        assert_eq!(
            decode_canonical_body::<RoomMemberProfileCardUnsigned>(&encoded).unwrap(),
            expected,
            "{label}"
        );
        assert_eq!(
            signature_preimage(SignatureDomain::RoomMemberProfileCard, &encoded).unwrap(),
            vector(&format!("{label}.preimage")),
            "{label}"
        );

        let signed_bytes = vector(&format!("{label}.signed"));
        let decoded: RoomMemberProfileCard = decode_canonical_body(&signed_bytes).unwrap();
        assert_eq!(decoded.unsigned, expected, "{label}");
        assert_eq!(
            decoded.device_signature.as_bytes().to_vec(),
            vector(&format!("{label}.signature")),
            "{label}"
        );
        assert_eq!(encode_canonical_body(&decoded).unwrap(), signed_bytes);
    }
}

#[test]
fn room_member_profile_card_signs_under_its_own_domain() {
    assert_eq!(
        SignatureDomain::RoomMemberProfileCard.as_bytes(),
        b"hub.room-member-profile-card.v1"
    );
    assert_eq!(
        SignatureDomain::RoomMemberProfileCard.message_type(),
        MessageType::DeviceOperation
    );
    let body = encode_canonical_body(&unsigned()).unwrap();
    for other in [
        SignatureDomain::ProfileCard,
        SignatureDomain::PresenceState,
        SignatureDomain::RoomScopedOperation,
    ] {
        assert_ne!(
            signature_preimage(SignatureDomain::RoomMemberProfileCard, &body).unwrap(),
            signature_preimage(other, &body).unwrap()
        );
    }
}

#[test]
fn room_member_profile_card_topic_is_its_space_governance_scope() {
    let expected = derive_room_scope_id(&RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    })
    .unwrap();
    assert_eq!(unsigned().topic().unwrap(), expected);
    let other_room = RoomMemberProfileCardUnsigned {
        room_id: RoomId::from_bytes([8; 32]),
        ..unsigned()
    };
    assert_ne!(other_room.topic().unwrap(), expected);
}

#[test]
fn room_member_profile_card_meets_its_exact_bounds() {
    let maximal = RoomMemberProfileCardUnsigned {
        manifest_generation: u32::MAX,
        signer_device_generation: u32::MAX,
        profile_revision: u64::MAX,
        display_name: name(&"a".repeat(DISPLAY_NAME_BYTES)),
        issued_at_ms: u64::MAX,
        friend_code: MemberFriendCode::new(*b"7K2P9QXMAB"),
        small_avatar: avatar(png(16, 16, PROFILE_SMALL_AVATAR_BYTES)),
        ..unsigned()
    };
    assert_eq!(
        encode_canonical_body(&maximal).unwrap().len(),
        ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES
    );
    assert_eq!(
        encode_canonical_body(&signed(maximal)).unwrap().len(),
        ROOM_MEMBER_PROFILE_CARD_BYTES
    );
    assert_eq!(ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES, 55_474);
    assert_eq!(ROOM_MEMBER_PROFILE_CARD_BYTES, 55_539);

    // A display name one byte longer does not exist, and does not decode.
    assert!(ProfileDisplayName::new("a".repeat(DISPLAY_NAME_BYTES + 1)).is_err());
    let mut longer = vector("card.unsigned");
    // The name comes before the issue time, the friend code's tag and the
    // avatar's tag.
    let name_at = longer.len() - 1 - 1 - 6 - 3 - 1;
    assert_eq!(longer[name_at], 3);
    let issued_at = longer.split_off(name_at + 4);
    longer.truncate(name_at);
    longer.extend_from_slice(&[0x81, 0x01]);
    longer.extend_from_slice(&[b'a'; 129]);
    longer.extend_from_slice(&issued_at);
    assert!(decode_canonical_body::<RoomMemberProfileCardUnsigned>(&longer).is_err());

    // Trailing bytes and a later wire version do not decode.
    let mut trailing = vector("card.signed");
    trailing.push(0);
    assert!(decode_canonical_body::<RoomMemberProfileCard>(&trailing).is_err());
    let mut unsigned_version = vector("card.unsigned");
    unsigned_version[0] = 2;
    assert!(decode_canonical_body::<RoomMemberProfileCardUnsigned>(&unsigned_version).is_err());
    for version_at in [0, 1] {
        let mut signed_version = vector("card.signed");
        signed_version[version_at] = 2;
        assert!(decode_canonical_body::<RoomMemberProfileCard>(&signed_version).is_err());
    }
}

#[test]
fn room_member_profile_card_rejects_zero_fields_and_invalid_names() {
    let cases = [
        (
            RoomMemberProfileCardUnsigned {
                room_id: RoomId::from_bytes([0; 32]),
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::ZeroRoomId,
        ),
        (
            RoomMemberProfileCardUnsigned {
                account_id: AccountId::from_bytes([0; 32]),
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::ZeroAccountId,
        ),
        (
            RoomMemberProfileCardUnsigned {
                manifest_id: ManifestId::from_bytes([0; 32]),
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::ZeroSelector,
        ),
        (
            RoomMemberProfileCardUnsigned {
                signer_device_id: DeviceId::from_bytes([0; 32]),
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::ZeroSelector,
        ),
        (
            RoomMemberProfileCardUnsigned {
                manifest_generation: 0,
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::ZeroGeneration,
        ),
        (
            RoomMemberProfileCardUnsigned {
                signer_device_generation: 0,
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::ZeroGeneration,
        ),
        (
            RoomMemberProfileCardUnsigned {
                profile_revision: 0,
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::ZeroProfileRevision,
        ),
        (
            RoomMemberProfileCardUnsigned {
                display_name: name(""),
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::InvalidDisplayName,
        ),
        (
            RoomMemberProfileCardUnsigned {
                display_name: name("Ada\nLovelace"),
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::InvalidDisplayName,
        ),
        (
            RoomMemberProfileCardUnsigned {
                issued_at_ms: 0,
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::ZeroIssueTime,
        ),
    ];
    for (invalid, expected) in cases {
        assert_eq!(invalid.validate_shape(), Err(expected));
        assert_eq!(signed(invalid.clone()).validate_shape(), Err(expected));
        assert!(encode_canonical_body(&invalid).is_err());
    }

    let mut unsigned_card = signed(unsigned());
    unsigned_card.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        unsigned_card.validate_shape(),
        Err(RoomMemberProfileCardShapeError::ZeroSignature)
    );
    // The same on decode: the vector card with its signature zeroed.
    let mut encoded = vector("card.signed");
    let signature_at = encoded.len() - 64;
    encoded[signature_at..].fill(0);
    assert!(decode_canonical_body::<RoomMemberProfileCard>(&encoded).is_err());
}

/// Plan slice FF1: a card carries a friend code of ten code characters or
/// none; a code of any other character does not decode.
#[test]
fn room_member_profile_card_friend_code_is_ten_code_characters() {
    assert_eq!(MemberFriendCode::new(*b"7K2P9QXMAU"), None);
    assert_eq!(MemberFriendCode::new(*b"7k2p9qxmab"), None);
    let code = MemberFriendCode::new(*b"7K2P9QXMAB").unwrap();
    assert_eq!(code.as_str(), "7K2P9QXMAB");
    let with_code = RoomMemberProfileCardUnsigned {
        friend_code: Some(code),
        ..unsigned()
    };
    let encoded = encode_canonical_body(&with_code).unwrap();
    assert_eq!(
        encoded.len(),
        vector("card.unsigned").len() + MEMBER_FRIEND_CODE_CHARS
    );
    assert_eq!(
        decode_canonical_body::<RoomMemberProfileCardUnsigned>(&encoded).unwrap(),
        with_code
    );
    // The code's last character comes before the avatar's tag.
    let mut invalid = encoded;
    let last = invalid.len() - 2;
    invalid[last] = b'U';
    assert!(decode_canonical_body::<RoomMemberProfileCardUnsigned>(&invalid).is_err());
}

/// Test round 1, T9: a card carries a small avatar or none; bytes that are
/// no small avatar -- no image, too wide, animated -- make no card, and a
/// card whose photo breaks does not decode.
#[test]
fn room_member_profile_card_avatar_is_a_small_avatar() {
    let max = PROFILE_SMALL_AVATAR_MAX_DIMENSION;
    let mut animated = png(16, 16, 200);
    animated.splice(33..33, [0, 0, 0, 0, b'a', b'c', b'T', b'L', 0, 0, 0, 0]);
    for bytes in [b"not an image".to_vec(), png(max + 1, 16, 200), animated] {
        let invalid = RoomMemberProfileCardUnsigned {
            small_avatar: avatar(bytes),
            ..unsigned()
        };
        assert_eq!(
            invalid.validate_shape(),
            Err(RoomMemberProfileCardShapeError::InvalidAvatar)
        );
        assert_eq!(
            signed(invalid.clone()).validate_shape(),
            Err(RoomMemberProfileCardShapeError::InvalidAvatar)
        );
        assert!(encode_canonical_body(&invalid).is_err());
    }
    let largest = RoomMemberProfileCardUnsigned {
        small_avatar: avatar(png(max, max, 200)),
        ..unsigned()
    };
    largest.validate_shape().unwrap();

    // The vector's photo with its PNG signature broken.
    let mut broken = vector("avatar.signed");
    let png_at = broken
        .windows(8)
        .position(|window| window == b"\x89PNG\r\n\x1a\n")
        .unwrap();
    broken[png_at + 1] = b'Q';
    assert!(decode_canonical_body::<RoomMemberProfileCard>(&broken).is_err());
    // Unbroken, it decodes to the vector's photo.
    let decoded: RoomMemberProfileCard = decode_canonical_body(&vector("avatar.signed")).unwrap();
    assert_eq!(
        decoded.unsigned.small_avatar.unwrap().as_slice(),
        vector("avatar_png")
    );
}
