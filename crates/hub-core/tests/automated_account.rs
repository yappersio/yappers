//! The automated-account flag (a bot, docs/design/bot-accounts.md): even field 4 of the account's
//! own profile operation, carried as even field 6 of the profile card friends receive and even
//! field 8 of the member card Space members receive. An unset flag is absent, never `false`, and
//! a reader without the field (an older build) skips it and keeps the record.

use hub_core::{
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    domain::{OperationCausalParents, ProfileDisplayName, ProfileSet, ProfileSetExt},
    ids::{AccountId, DeviceId, ManifestId, RoomId},
    profile_card::{ProfileCardExt, ProfileCardShapeError, ProfileCardUnsigned},
    room_member_profile_card::{
        MemberCardExt, RoomMemberProfileCardShapeError, RoomMemberProfileCardUnsigned,
    },
    wire::{Ed25519PublicKey, WireVersion},
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn vector(name: &str) -> Vec<u8> {
    let source = include_str!("../../../testdata/wire-v1/room-member-profile-card-vectors.txt");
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

/// An extension region holding only `field` as an unknown entry with the byte 1: what a reader
/// without the field sees.
fn unknown_only(field: u8) -> OpaqueExtensions {
    postcard::from_bytes(&[3, field, 1, 1]).unwrap()
}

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
fn the_profile_operation_carries_the_flag_as_even_field_4() {
    let mut automated = profile();
    automated.ext.automated = Some(true);
    // Version, revision, no parents, "Ada", no about, status or banner, then the region.
    let exact = [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 3, 4, 1, 1];
    assert_eq!(
        hex(&encode_canonical_body(&automated).unwrap()),
        hex(&exact)
    );
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&exact).unwrap(),
        automated
    );

    // A person's profile has no region at all.
    assert_eq!(
        encode_canonical_body(&profile()).unwrap(),
        [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0]
    );

    // `false` is never written: an unset flag is absent.
    let mut unset = profile();
    unset.ext.automated = Some(false);
    assert!(encode_canonical_body(&unset).is_err());
    assert!(
        decode_canonical_body::<ProfileSet>(&[1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 3, 4, 1, 0])
            .is_err()
    );
}

#[test]
fn an_older_reader_keeps_the_profile_operation_and_skips_the_flag() {
    // The same bytes with the entry under a field this build does not know either (even 10)
    // decode as a reader without field 4 decodes them: the profile, the flag kept opaque.
    let bytes = [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 3, 10, 1, 1];
    let decoded = decode_canonical_body::<ProfileSet>(&bytes).unwrap();
    assert_eq!(decoded.display_name, profile().display_name);
    assert_eq!(decoded.ext.automated, None);
    assert_eq!(decoded.ext.unknown, unknown_only(10).unknown);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
}

fn profile_card(ext: ProfileCardExt) -> ProfileCardUnsigned {
    ProfileCardUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([3; 32]),
        manifest_id: ManifestId::from_bytes([4; 32]),
        manifest_generation: 1,
        signer_device_id: DeviceId::from_bytes([5; 32]),
        signer_device_generation: 1,
        signer_public_key: Ed25519PublicKey::from_bytes([6; 32]),
        profile_revision: 2,
        display_name: ProfileDisplayName::new("Bot".to_owned()).unwrap(),
        about: None,
        status: None,
        issued_at_ms: 1_790_000_000_000,
        ext,
    }
}

#[test]
fn the_profile_card_carries_the_flag_as_even_field_6() {
    let person = encode_canonical_body(&profile_card(ProfileCardExt::default())).unwrap();
    let bot = profile_card(ProfileCardExt {
        automated: Some(true),
        ..ProfileCardExt::default()
    });
    let encoded = encode_canonical_body(&bot).unwrap();
    assert_eq!(
        hex(&encoded),
        hex(&[person.as_slice(), &[3, 6, 1, 1]].concat())
    );
    assert_eq!(
        decode_canonical_body::<ProfileCardUnsigned>(&encoded).unwrap(),
        bot
    );

    let unset = profile_card(ProfileCardExt {
        automated: Some(false),
        ..ProfileCardExt::default()
    });
    assert_eq!(
        unset.validate_shape(),
        Err(ProfileCardShapeError::InvalidAutomatedFlag)
    );

    // An older reader: the entry under a field it does not know is skipped, the card kept.
    let older = [person.as_slice(), &[3, 10, 1, 1]].concat();
    let decoded = decode_canonical_body::<ProfileCardUnsigned>(&older).unwrap();
    assert_eq!(decoded.ext.automated, None);
    assert_eq!(decoded.display_name.as_str(), "Bot");
}

/// The member card vector's card ("card"): revision 7 of the display name "Ada".
fn member_card(ext: MemberCardExt) -> RoomMemberProfileCardUnsigned {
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
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        issued_at_ms: 1_790_000_000_000,
        ext,
    }
}

#[test]
fn the_member_card_carries_the_flag_as_even_field_8() {
    let bot = member_card(MemberCardExt {
        automated: Some(true),
        ..MemberCardExt::default()
    });
    let encoded = encode_canonical_body(&bot).unwrap();
    assert_eq!(hex(&encoded), hex(&vector("automated.unsigned")));
    assert_eq!(
        hex(&encoded),
        hex(&[vector("card.unsigned").as_slice(), &[3, 8, 1, 1]].concat())
    );
    assert_eq!(
        decode_canonical_body::<RoomMemberProfileCardUnsigned>(&encoded).unwrap(),
        bot
    );

    let unset = member_card(MemberCardExt {
        automated: Some(false),
        ..MemberCardExt::default()
    });
    assert_eq!(
        unset.validate_shape(),
        Err(RoomMemberProfileCardShapeError::InvalidAutomatedFlag)
    );

    // An older reader keeps the card: the entry under a field it does not know is skipped.
    // Field 12: the card's fields run to 10 (the command list reference).
    let older = [vector("card.unsigned").as_slice(), &[3, 12, 1, 1]].concat();
    let decoded = decode_canonical_body::<RoomMemberProfileCardUnsigned>(&older).unwrap();
    assert_eq!(decoded.ext.automated, None);
    assert_eq!(decoded.display_name.as_str(), "Ada");
}
