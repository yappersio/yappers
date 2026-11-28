use hub_core::{
    bounded::BoundedString,
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    domain::{OperationCausalParents, ProfileDisplayName, ProfileSet, ProfileSetExt},
    ids::{AccountId, DeviceId, ManifestId, ProfilePhotoHash},
    limits::{
        ABOUT_STATUS_BYTES, DISPLAY_NAME_BYTES, MAX_JS_SAFE_INTEGER, PROFILE_CARD_BYTES,
        PROFILE_EXTENSION_BYTES, PROFILE_SMALL_AVATAR_BYTES,
    },
    profile_avatar::ProfileAvatarBlobRef,
    profile_card::{ProfileCard, ProfileCardExt, ProfileCardShapeError, ProfileCardUnsigned},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
fn profile() -> ProfileSet {
    ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: ProfileSetExt::default(),
    }
}

#[test]
fn profile_bytes_stay_exact_and_the_avatar_ref_roundtrips_beside_unknown_fields() {
    let exact = [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0];
    let decoded = decode_canonical_body::<ProfileSet>(&exact).unwrap();
    assert_eq!(decoded, profile());
    assert_eq!(encode_canonical_body(&decoded).unwrap(), exact);

    let mut referenced = profile();
    referenced.ext.small_avatar_ref = ProfileAvatarBlobRef::of(&[9; 400]);
    // An unknown even field must survive alongside the newly understood photo reference.
    let opaque: OpaqueExtensions = postcard::from_bytes(&[3, 6, 1, 9]).unwrap();
    referenced.ext.unknown = opaque.unknown;
    let encoded = encode_canonical_body(&referenced).unwrap();
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&encoded).unwrap(),
        referenced
    );
}

#[test]
fn avatar_references_reject_zero_hash_empty_and_oversized_photos() {
    let reference = ProfileAvatarBlobRef::of(&[9; 400]).unwrap();
    for invalid in [
        ProfileAvatarBlobRef {
            hash: ProfilePhotoHash::from_bytes([0; 32]),
            ..reference
        },
        ProfileAvatarBlobRef {
            bytes: 0,
            ..reference
        },
        ProfileAvatarBlobRef {
            bytes: PROFILE_SMALL_AVATAR_BYTES as u64 + 1,
            ..reference
        },
    ] {
        let mut body = profile();
        body.ext.small_avatar_ref = Some(invalid);
        assert!(encode_canonical_body(&body).is_err());
    }
    assert!(ProfileAvatarBlobRef::of(&[]).is_none());
    assert!(ProfileAvatarBlobRef::of(&vec![9; PROFILE_SMALL_AVATAR_BYTES + 1]).is_none());
}

fn unsigned_card() -> ProfileCardUnsigned {
    ProfileCardUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        manifest_id: ManifestId::from_bytes([2; 32]),
        manifest_generation: 1,
        signer_device_id: DeviceId::from_bytes([3; 32]),
        signer_device_generation: 1,
        signer_public_key: Ed25519PublicKey::from_bytes([4; 32]),
        profile_revision: 1,
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        issued_at_ms: 1,
        ext: ProfileCardExt::default(),
    }
}

#[test]
fn card_photo_reference_roundtrips() {
    let reference = ProfileAvatarBlobRef::of(&[9; 400]).unwrap();
    let card = ProfileCardUnsigned {
        ext: ProfileCardExt {
            small_avatar_ref: Some(reference),
            ..ProfileCardExt::default()
        },
        ..unsigned_card()
    };
    let encoded = encode_canonical_body(&card).unwrap();
    assert_eq!(
        decode_canonical_body::<ProfileCardUnsigned>(&encoded).unwrap(),
        card
    );
}

#[test]
fn poke_opt_in_is_absent_by_default_and_roundtrips_in_both_profiles() {
    assert_eq!(profile().ext.accepts_pokes, None);
    assert_eq!(unsigned_card().ext.accepts_pokes, None);

    let mut accepting = profile();
    accepting.ext.accepts_pokes = Some(true);
    // Core profile bytes, then ext: field 8, one value byte, true.
    let golden = [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 3, 8, 1, 1];
    assert_eq!(encode_canonical_body(&accepting).unwrap(), golden);
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&golden).unwrap(),
        accepting
    );
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&golden)
            .unwrap()
            .ext
            .accepts_pokes,
        Some(true)
    );

    let card = ProfileCardUnsigned {
        ext: ProfileCardExt {
            accepts_pokes: Some(true),
            ..ProfileCardExt::default()
        },
        ..unsigned_card()
    };
    let encoded = encode_canonical_body(&card).unwrap();
    let mut card_golden = vec![1];
    card_golden.extend([1; 32]);
    card_golden.extend([2; 32]);
    card_golden.push(1);
    card_golden.extend([3; 32]);
    card_golden.push(1);
    card_golden.extend([4; 32]);
    card_golden.push(1);
    card_golden.extend([3, b'A', b'd', b'a']);
    card_golden.extend([0, 0]);
    card_golden.push(1);
    card_golden.extend([3, 10, 1, 1]);
    assert_eq!(encoded, card_golden);
    assert_eq!(
        decode_canonical_body::<ProfileCardUnsigned>(&encoded)
            .unwrap()
            .ext
            .accepts_pokes,
        Some(true)
    );
}

#[test]
fn profile_ext_fields_four_and_six_are_kept_as_unknown_and_reencode_byte_equal() {
    // Empty-ext core profile, then ext entries: field 4 -> [1], field 6 -> [9, 9].
    let bytes = [
        1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 7, 4, 1, 1, 6, 2, 9, 9,
    ];
    let decoded = decode_canonical_body::<ProfileSet>(&bytes).unwrap();
    assert_eq!(decoded.ext.accepts_pokes, None);
    assert_eq!(
        decoded.ext.unknown.iter().collect::<Vec<_>>(),
        [(4, &[1_u8][..]), (6, &[9_u8, 9][..])]
    );
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
    // Both fields stay ignorable: a profile that knows the poke field still reads them.
    let mut knowing = decoded;
    knowing.ext.accepts_pokes = Some(true);
    let encoded = encode_canonical_body(&knowing).unwrap();
    let read = decode_canonical_body::<ProfileSet>(&encoded).unwrap();
    assert_eq!(read.ext.accepts_pokes, Some(true));
    assert_eq!(read.ext.unknown.len(), 2);
}

#[test]
fn an_unset_poke_flag_is_absent_never_false() {
    let mut profile = profile();
    profile.ext.accepts_pokes = Some(false);
    assert!(encode_canonical_body(&profile).is_err());

    let card = ProfileCardUnsigned {
        ext: ProfileCardExt {
            accepts_pokes: Some(false),
            ..ProfileCardExt::default()
        },
        ..unsigned_card()
    };
    assert_eq!(
        card.validate_shape(),
        Err(ProfileCardShapeError::InvalidPokesFlag)
    );
    assert!(encode_canonical_body(&card).is_err());
}

/// The bot lane's fields (ProfileSet 4/6, card 6/8) fit the one region beside every poke and photo field.
#[test]
fn all_profile_and_card_extension_fields_fit_the_cap() {
    let reference = ProfileAvatarBlobRef::of(&[9; 55_138]).unwrap();
    let bot_commands = {
        let mut value = vec![0xAA; 32];
        value.extend([0xD0, 0x03]);
        value
    };
    let mut entries = vec![4, 1, 1, 6, 34];
    entries.extend(bot_commands.clone());
    let mut region = vec![u8::try_from(entries.len()).unwrap()];
    region.extend(entries);
    let opaque: OpaqueExtensions = postcard::from_bytes(&region).unwrap();
    let mut card_entries = vec![6, 1, 1, 8, 34];
    card_entries.extend(bot_commands);
    let mut card_region = vec![u8::try_from(card_entries.len()).unwrap()];
    card_region.extend(card_entries);
    let card_opaque: OpaqueExtensions = postcard::from_bytes(&card_region).unwrap();

    let mut profile = profile();
    profile.ext.small_avatar_ref = Some(reference);
    profile.ext.accepts_pokes = Some(true);
    profile.ext.unknown = opaque.unknown.clone();
    let encoded = encode_canonical_body(&profile).unwrap();
    assert!(encoded.len() <= PROFILE_CARD_BYTES);
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&encoded).unwrap(),
        profile
    );

    let card = ProfileCardUnsigned {
        ext: ProfileCardExt {
            banner: Some(
                hub_core::domain::ProfileBannerKey::new("region-anatolia".to_owned()).unwrap(),
            ),
            small_avatar_ref: Some(reference),
            accepts_pokes: Some(true),
            unknown: card_opaque.unknown,
        },
        ..unsigned_card()
    };
    let encoded = encode_canonical_body(&card).unwrap();
    assert!(encoded.len() <= PROFILE_CARD_BYTES);
    assert_eq!(
        decode_canonical_body::<ProfileCardUnsigned>(&encoded).unwrap(),
        card
    );
}

/// A friend's card names a revision from 1 to `MAX_JS_SAFE_INTEGER`, so the app's webview reads
/// every revision it keeps exactly.
#[test]
fn card_revision_is_nonzero_and_exact_in_the_webview() {
    let card = |profile_revision| ProfileCardUnsigned {
        profile_revision,
        ..unsigned_card()
    };
    assert_eq!(card(MAX_JS_SAFE_INTEGER).validate_shape(), Ok(()));
    for invalid in [0, MAX_JS_SAFE_INTEGER + 1, u64::MAX] {
        assert_eq!(
            card(invalid).validate_shape(),
            Err(ProfileCardShapeError::InvalidProfileRevision)
        );
        assert!(encode_canonical_body(&card(invalid)).is_err());
    }
}

#[test]
fn a_profile_name_cannot_hide_a_bidi_override_or_control() {
    let card = |name: &str| ProfileCardUnsigned {
        display_name: ProfileDisplayName::new(name.to_owned()).unwrap(),
        ..unsigned_card()
    };
    for invalid in [
        "",
        "Ada\nLovelace",
        "Ada\u{202E}Lovelace",
        "Ada\u{2066}Lovelace",
    ] {
        assert_eq!(
            card(invalid).validate_shape(),
            Err(ProfileCardShapeError::InvalidDisplayName),
            "{invalid:?}"
        );
        assert!(encode_canonical_body(&card(invalid)).is_err());
        assert_eq!(
            ProfileCard {
                version: WireVersion::new(),
                device_signature: Ed25519Signature::from_bytes([5; 64]),
                unsigned: card(invalid),
            }
            .validate_shape(),
            Err(ProfileCardShapeError::InvalidDisplayName)
        );
    }
    assert_eq!(card("Ada Lovelace").validate_shape(), Ok(()));
}

/// A profile card carries no photo bytes, only its reference: a maximal card's core is exactly the
/// bound less its extension region.
#[test]
fn maximal_profile_card_core_is_the_exact_bound() {
    let card = ProfileCard {
        version: WireVersion::new(),
        device_signature: Ed25519Signature::from_bytes([5; 64]),
        unsigned: ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            manifest_id: ManifestId::from_bytes([2; 32]),
            manifest_generation: u32::MAX,
            signer_device_id: DeviceId::from_bytes([3; 32]),
            signer_device_generation: u32::MAX,
            signer_public_key: Ed25519PublicKey::from_bytes([4; 32]),
            profile_revision: MAX_JS_SAFE_INTEGER,
            display_name: ProfileDisplayName::new("d".repeat(DISPLAY_NAME_BYTES)).unwrap(),
            about: Some(BoundedString::new("a".repeat(ABOUT_STATUS_BYTES)).unwrap()),
            status: Some(BoundedString::new("s".repeat(ABOUT_STATUS_BYTES)).unwrap()),
            issued_at_ms: u64::MAX,
            ext: ProfileCardExt::default(),
        },
    };
    let encoded = encode_canonical_body(&card).unwrap();
    assert_eq!(encoded.len() + PROFILE_EXTENSION_BYTES, PROFILE_CARD_BYTES);
    assert_eq!(
        decode_canonical_body::<ProfileCard>(&encoded).unwrap(),
        card
    );
    let unsigned = encode_canonical_body(&card.unsigned).unwrap();
    assert_eq!(unsigned.len() + 65, encoded.len());
}
