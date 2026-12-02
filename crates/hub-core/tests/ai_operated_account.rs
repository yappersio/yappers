//! The AI-operated flag (docs/design/bot-mcp.md 5.8): even field 10 of the account's own profile
//! operation, carried as even field 12 of the profile card friends receive and even field 12 of
//! the member card Space members receive. An unset flag is absent, never `false`; only an
//! automated account sets it; a reader without the field (an older build) skips it and keeps the
//! record.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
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

fn profile(ext: ProfileSetExt) -> ProfileSet {
    ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext,
    }
}

#[test]
fn the_profile_operation_carries_the_flag_as_even_field_10() {
    let operated = profile(ProfileSetExt {
        automated: Some(true),
        ai_operated: Some(true),
        ..ProfileSetExt::default()
    });
    // Version, revision, no parents, "Ada", no about, status or banner, then the region: the
    // automated flag (field 4) and the AI-operated flag (field 10).
    let exact = [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 6, 4, 1, 1, 10, 1, 1];
    assert_eq!(hex(&encode_canonical_body(&operated).unwrap()), hex(&exact));
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&exact).unwrap(),
        operated
    );

    // `false` is never written, and a person (no automated flag) is never AI-operated.
    for ext in [
        ProfileSetExt {
            automated: Some(true),
            ai_operated: Some(false),
            ..ProfileSetExt::default()
        },
        ProfileSetExt {
            ai_operated: Some(true),
            ..ProfileSetExt::default()
        },
    ] {
        assert!(encode_canonical_body(&profile(ext)).is_err());
    }
    assert!(
        decode_canonical_body::<ProfileSet>(&[1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 3, 10, 1, 1])
            .is_err()
    );
}

#[test]
fn an_older_reader_keeps_the_profile_operation_and_skips_the_flag() {
    // What this build writes for field 10, an older reader sees under a field it does not know:
    // the same shape under the next free even field (12) is kept opaque and re-encodes equal, so
    // the signature still verifies.
    let bytes = [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 6, 4, 1, 1, 12, 1, 1];
    let decoded = decode_canonical_body::<ProfileSet>(&bytes).unwrap();
    assert_eq!(decoded.ext.automated, Some(true));
    assert_eq!(decoded.ext.ai_operated, None);
    assert_eq!(decoded.ext.unknown.len(), 1);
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
fn the_profile_card_carries_the_flag_as_even_field_12() {
    let person = encode_canonical_body(&profile_card(ProfileCardExt::default())).unwrap();
    let operated = profile_card(ProfileCardExt {
        automated: Some(true),
        ai_operated: Some(true),
        ..ProfileCardExt::default()
    });
    let encoded = encode_canonical_body(&operated).unwrap();
    assert_eq!(
        hex(&encoded),
        hex(&[person.as_slice(), &[6, 6, 1, 1, 12, 1, 1]].concat())
    );
    assert_eq!(
        decode_canonical_body::<ProfileCardUnsigned>(&encoded).unwrap(),
        operated
    );

    for ext in [
        ProfileCardExt {
            automated: Some(true),
            ai_operated: Some(false),
            ..ProfileCardExt::default()
        },
        ProfileCardExt {
            ai_operated: Some(true),
            ..ProfileCardExt::default()
        },
    ] {
        assert_eq!(
            profile_card(ext).validate_shape(),
            Err(ProfileCardShapeError::InvalidAiOperatedFlag)
        );
    }

    // An older reader: the entry under a field it does not know (14) is skipped, the card kept.
    let older = [person.as_slice(), &[6, 6, 1, 1, 14, 1, 1]].concat();
    let decoded = decode_canonical_body::<ProfileCardUnsigned>(&older).unwrap();
    assert_eq!(decoded.ext.automated, Some(true));
    assert_eq!(decoded.ext.ai_operated, None);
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
fn the_member_card_carries_the_flag_as_even_field_12() {
    let operated = member_card(MemberCardExt {
        automated: Some(true),
        ai_operated: Some(true),
        ..MemberCardExt::default()
    });
    let encoded = encode_canonical_body(&operated).unwrap();
    assert_eq!(hex(&encoded), hex(&vector("ai_operated.unsigned")));
    assert_eq!(
        decode_canonical_body::<RoomMemberProfileCardUnsigned>(&encoded).unwrap(),
        operated
    );

    for ext in [
        MemberCardExt {
            automated: Some(true),
            ai_operated: Some(false),
            ..MemberCardExt::default()
        },
        MemberCardExt {
            ai_operated: Some(true),
            ..MemberCardExt::default()
        },
    ] {
        assert_eq!(
            member_card(ext).validate_shape(),
            Err(RoomMemberProfileCardShapeError::InvalidAiOperatedFlag)
        );
    }

    // An older reader keeps the card: the entry under a field it does not know is skipped.
    let older = [vector("card.unsigned").as_slice(), &[6, 8, 1, 1, 14, 1, 1]].concat();
    let decoded = decode_canonical_body::<RoomMemberProfileCardUnsigned>(&older).unwrap();
    assert_eq!(decoded.ext.automated, Some(true));
    assert_eq!(decoded.ext.ai_operated, None);
}
