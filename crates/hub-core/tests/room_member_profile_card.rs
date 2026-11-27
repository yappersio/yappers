use hub_core::{
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    domain::ProfileDisplayName,
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, CiphertextBlobHash, DeviceId, ManifestId, RoomId},
    limits::{
        DISPLAY_NAME_BYTES, MAX_JS_SAFE_INTEGER, PROFILE_SMALL_AVATAR_BYTES,
        ROOM_MEMBER_PROFILE_CARD_BYTES, ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES,
    },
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
        ext: MemberCardExt::default(),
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

/// The vector's photo: its 1x1 PNG, named by hash and length.
fn photo() -> MemberPhoto {
    MemberPhoto::of(&vector("avatar_png")).unwrap()
}

/// A card region naming `photo`.
fn photo_ext(photo: MemberPhoto) -> MemberCardExt {
    MemberCardExt {
        photo: Some(photo),
        ..MemberCardExt::default()
    }
}

/// P-PRESENCE-SCALE section 3: the vector's card with a photo, revision 9 a
/// minute after the first, its region naming the vector's 1x1 PNG.
fn with_photo() -> RoomMemberProfileCardUnsigned {
    RoomMemberProfileCardUnsigned {
        profile_revision: 9,
        issued_at_ms: ISSUED_AT_MS + 60_000,
        ext: photo_ext(photo()),
        ..unsigned()
    }
}

/// #150: the vector's invite: a member code and when its ticket was sealed.
fn invite() -> MemberInvite {
    MemberInvite {
        sealed_at_ms: 1_790_000_100_000,
        code: [0x12; 16],
    }
}

/// #150: the vector's card with its photo and its invitation, revision 10
/// ninety seconds after the first.
fn with_invite() -> RoomMemberProfileCardUnsigned {
    RoomMemberProfileCardUnsigned {
        profile_revision: 10,
        issued_at_ms: ISSUED_AT_MS + 90_000,
        ext: MemberCardExt {
            photo: Some(photo()),
            invite: Some(invite()),
            ..MemberCardExt::default()
        },
        ..unsigned()
    }
}

fn signed(unsigned: RoomMemberProfileCardUnsigned) -> RoomMemberProfileCard {
    RoomMemberProfileCard {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

/// The server mirror badge is reserved as even field 6, so a reader without
/// it keeps the card and shows no badge.
#[test]
fn a_server_mirror_badge_is_an_ignorable_even_field() {
    let mut card = unsigned();
    card.profile_revision = 11;
    card.ext.server_mirror = Some(true);
    let encoded = encode_canonical_body(&card).unwrap();
    assert!(encoded.ends_with(&[3, 6, 1, 1]), "field 6 entry");
    assert_eq!(
        decode_canonical_body::<RoomMemberProfileCardUnsigned>(&encoded).unwrap(),
        card
    );
    let mut without = card.clone();
    without.ext.server_mirror = None;
    assert_ne!(encode_canonical_body(&without).unwrap(), encoded);
}

#[test]
fn room_member_profile_card_matches_independent_vectors() {
    for (label, expected) in [
        ("card", unsigned()),
        ("renamed", renamed()),
        ("photo", with_photo()),
        ("invite", with_invite()),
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
    // Every field at its widest takes 319 bytes. An empty region is left off
    // a bare body, and a region naming the largest photo takes 38: its
    // length prefix, the field's number and length, the hash and a
    // three-byte length. The region's cap leaves room for fields this build
    // does not know.
    let widest = RoomMemberProfileCardUnsigned {
        manifest_generation: u32::MAX,
        signer_device_generation: u32::MAX,
        profile_revision: MAX_JS_SAFE_INTEGER,
        display_name: name(&"a".repeat(DISPLAY_NAME_BYTES)),
        issued_at_ms: u64::MAX,
        ..unsigned()
    };
    assert_eq!(encode_canonical_body(&widest).unwrap().len(), 319);
    let largest_photo = MemberPhoto {
        bytes: u32::try_from(PROFILE_SMALL_AVATAR_BYTES).unwrap(),
        ..photo()
    };
    let pictured = RoomMemberProfileCardUnsigned {
        ext: photo_ext(largest_photo),
        ..widest
    };
    assert_eq!(encode_canonical_body(&pictured).unwrap().len(), 357);
    assert_eq!(
        encode_canonical_body(&signed(pictured)).unwrap().len(),
        1 + 357 + 64
    );
    assert_eq!(ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES, 575);
    assert_eq!(ROOM_MEMBER_PROFILE_CARD_BYTES, 640);

    // A display name one byte longer does not exist, and does not decode.
    assert!(ProfileDisplayName::new("a".repeat(DISPLAY_NAME_BYTES + 1)).is_err());
    let mut longer = vector("card.unsigned");
    // The name comes before the issue time; an empty region is left off.
    let name_at = longer.len() - 6 - 3 - 1;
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
            RoomMemberProfileCardShapeError::InvalidProfileRevision,
        ),
        // A revision past what the webview reads exactly.
        (
            RoomMemberProfileCardUnsigned {
                profile_revision: MAX_JS_SAFE_INTEGER + 1,
                ..unsigned()
            },
            RoomMemberProfileCardShapeError::InvalidProfileRevision,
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
                display_name: name("Ada\u{202E}Lovelace"),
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

/// #150: a card carries its member invite in even, ignorable field 4, signed
/// with the rest of the card.
#[test]
fn a_member_card_carries_its_invite_in_even_field_four() {
    let card = with_invite();
    let encoded = encode_canonical_body(&card).unwrap();
    assert_eq!(encoded, vector("invite.unsigned"));
    assert_eq!(
        decode_canonical_body::<RoomMemberProfileCardUnsigned>(&encoded)
            .unwrap()
            .ext
            .invite,
        Some(invite())
    );
    // Field 4 is even, so a reader that does not know it may ignore it. It
    // follows the photo (field 2): 04, its value's length, the six-byte seal
    // time and the 16 code bytes.
    assert_eq!(&encoded[encoded.len() - 24..encoded.len() - 22], &[4, 22]);
    let decoded: RoomMemberProfileCard = decode_canonical_body(&vector("invite.signed")).unwrap();
    assert_eq!(decoded.unsigned.ext.invite, Some(invite()));
}

/// #150: a member code is 16 nonzero bytes and its seal time is nonzero and
/// no later than the largest exact webview integer.
#[test]
fn a_member_card_with_a_zero_code_or_seal_time_is_invalid() {
    for invalid in [
        MemberInvite {
            sealed_at_ms: 1_000,
            code: [0; 16],
        },
        MemberInvite {
            sealed_at_ms: 0,
            code: [1; 16],
        },
        MemberInvite {
            sealed_at_ms: MAX_JS_SAFE_INTEGER + 1,
            code: [1; 16],
        },
    ] {
        let card = RoomMemberProfileCardUnsigned {
            ext: MemberCardExt {
                invite: Some(invalid),
                ..MemberCardExt::default()
            },
            ..unsigned()
        };
        assert_eq!(
            card.validate_shape(),
            Err(RoomMemberProfileCardShapeError::InvalidInvite)
        );
        assert_eq!(
            signed(card.clone()).validate_shape(),
            Err(RoomMemberProfileCardShapeError::InvalidInvite)
        );
        assert!(encode_canonical_body(&card).is_err());
    }
}

/// #150: a reader that does not know field 4 keeps the name and photo, and
/// the invite's bytes in its opaque region, so a re-encode changes nothing.
#[test]
fn a_reader_without_the_invite_field_still_reads_the_name_and_photo() {
    #[derive(serde::Deserialize, serde::Serialize)]
    struct OldCard {
        version: WireVersion,
        room_id: RoomId,
        account_id: AccountId,
        manifest_id: ManifestId,
        manifest_generation: u32,
        signer_device_id: DeviceId,
        signer_device_generation: u32,
        signer_public_key: Ed25519PublicKey,
        profile_revision: u64,
        display_name: ProfileDisplayName,
        issued_at_ms: u64,
        ext: OpaqueExtensions,
    }
    let encoded = vector("invite.unsigned");
    let old: OldCard = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.display_name, name("Ada"));
    assert_eq!(old.profile_revision, 10);
    assert_eq!(postcard::to_allocvec(&old).unwrap(), encoded);
}

/// P-PRESENCE-SCALE section 3: a card names its photo by the BLAKE3 hash and
/// length of its bytes, or none; a zero hash, no bytes or more than a small
/// avatar make no card. The photo's content id is its account's alone.
#[test]
fn room_member_profile_card_names_its_photo_by_hash() {
    let photo = photo();
    assert_eq!(photo.hash.as_bytes().to_vec(), vector("photo_hash"));
    assert_eq!(
        usize::try_from(photo.bytes).unwrap(),
        vector("avatar_png").len()
    );
    assert!(MemberPhoto::of(&[]).is_none());
    assert!(MemberPhoto::of(&vec![1; PROFILE_SMALL_AVATAR_BYTES + 1]).is_none());
    for invalid in [
        MemberPhoto {
            hash: CiphertextBlobHash::from_bytes([0; 32]),
            ..photo
        },
        MemberPhoto { bytes: 0, ..photo },
        MemberPhoto {
            bytes: u32::try_from(PROFILE_SMALL_AVATAR_BYTES + 1).unwrap(),
            ..photo
        },
    ] {
        let card = RoomMemberProfileCardUnsigned {
            ext: photo_ext(invalid),
            ..unsigned()
        };
        assert_eq!(
            card.validate_shape(),
            Err(RoomMemberProfileCardShapeError::InvalidPhoto)
        );
        assert_eq!(
            signed(card.clone()).validate_shape(),
            Err(RoomMemberProfileCardShapeError::InvalidPhoto)
        );
        assert!(encode_canonical_body(&card).is_err());
    }

    let decoded: RoomMemberProfileCard = decode_canonical_body(&vector("photo.signed")).unwrap();
    assert_eq!(decoded.unsigned.ext.photo, Some(photo));
    let account = AccountId::from_bytes([3; 32]);
    let content_id = derive_member_photo_content_id(account, &photo);
    assert_eq!(content_id, derive_member_photo_content_id(account, &photo));
    assert_ne!(
        content_id,
        derive_member_photo_content_id(AccountId::from_bytes([4; 32]), &photo)
    );
}
