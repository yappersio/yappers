#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    domain::{
        AccountCheckpoint, AccountCheckpointCoveredHead, AccountOperationBody,
        AccountOperationPayload, DeviceFeatures, ProfileBannerKey, ProfileSet,
        SpaceDirectoryJoined, SpaceDirectoryLeft,
    },
    ids::{AccountId, DeviceId, IrohEndpointId, OperationId, RoomId, RoomOperationId},
    limits::{
        ACCOUNT_OPERATION_BODY_BYTES, ACCOUNT_OPERATION_CAUSAL_REFS, PROFILE_BANNER_KEY_BYTES,
        PROFILE_EXTENSION_BYTES, PROFILE_SMALL_AVATAR_BYTES, SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
        SMALL_EXTENSION_BYTES, SPACE_DIRECTORY_BOOTSTRAP_HINTS, SPACE_DIRECTORY_JOINED_BYTES,
        SPACE_DIRECTORY_LEFT_BYTES, SPACE_DIRECTORY_ROOMS,
    },
    wire::{AccountOperationKind, ActivityDirection, SpaceDirectoryLeftReason, WireVersion},
};
use serde::Serialize;

fn operation_id(marker: u8) -> OperationId {
    OperationId::from_bytes([marker; 32])
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn declaration() -> DeviceFeatures {
    DeviceFeatures {
        version: WireVersion::new(),
        features: 0,
        ext: Default::default(),
    }
}

fn carrier<T: hub_core::codec::CanonicalBody>(
    kind: AccountOperationKind,
    body: &T,
) -> AccountOperationPayload {
    AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: kind,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        operation_body: BoundedBytes::new(encode_canonical_body(body).unwrap()).unwrap(),
    }
}

fn assert_carrier_roundtrip<T: hub_core::codec::CanonicalBody>(
    kind: AccountOperationKind,
    body: T,
) {
    let value = carrier(kind, &body);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountOperationPayload>(&encoded).unwrap(),
        value
    );
}

#[test]
fn account_operation_and_activity_codes_are_exact_and_closed() {
    let operation_codes = [
        (AccountOperationKind::PROFILE_SET, 1),
        (AccountOperationKind::SPACE_DIRECTORY_JOINED, 15),
        (AccountOperationKind::SPACE_DIRECTORY_LEFT, 16),
        (AccountOperationKind::ACCOUNT_CHECKPOINT, 17),
        (AccountOperationKind::DEVICE_FEATURES, 18),
        (AccountOperationKind::SIBLING_WAKE_STATE, 19),
        (AccountOperationKind::SIBLING_WAKE_READS, 20),
        (AccountOperationKind::RING_HOLDS, 21),
        (AccountOperationKind::READ_RECEIPTS, 22),
        (AccountOperationKind::PERSONAL_SOUNDS, 23),
    ];
    for (kind, code) in operation_codes {
        assert_eq!(kind.code(), code);
        assert!(kind.is_known());
        assert_eq!(
            postcard::from_bytes::<AccountOperationKind>(&[code as u8]).unwrap(),
            kind
        );
    }
    // The registry is open: an unknown code decodes, and is not known.
    for code in [0_u8, 127] {
        assert!(
            !postcard::from_bytes::<AccountOperationKind>(&[code])
                .unwrap()
                .is_known()
        );
    }

    assert_eq!(SpaceDirectoryLeftReason::LEFT.code(), 1);
    assert_eq!(SpaceDirectoryLeftReason::REMOVED.code(), 2);
    assert!(!SpaceDirectoryLeftReason::from_code(0).unwrap().is_known());
    assert!(!SpaceDirectoryLeftReason::from_code(3).unwrap().is_known());

    assert_eq!(ActivityDirection::SENT.code(), 1);
    assert_eq!(ActivityDirection::RECEIVED.code(), 2);
    assert!(!ActivityDirection::from_code(0).unwrap().is_known());
    assert!(!ActivityDirection::from_code(3).unwrap().is_known());
}

#[test]
fn space_directory_contract_names_and_limits_are_exact() {
    assert_eq!(
        <SpaceDirectoryJoined as hub_core::codec::CanonicalBody>::BODY_NAME,
        "space-directory-joined-v1"
    );
    assert_eq!(
        <SpaceDirectoryLeft as hub_core::codec::CanonicalBody>::BODY_NAME,
        "space-directory-left-v1"
    );
    assert_eq!(SPACE_DIRECTORY_ROOMS, 1_024);
    assert_eq!(SPACE_DIRECTORY_BOOTSTRAP_HINTS, 4);
    assert_eq!(SPACE_DIRECTORY_JOINED_BYTES, 322);
    assert_eq!(SPACE_DIRECTORY_LEFT_BYTES, 66);
}

#[test]
fn every_kind_accepts_its_selected_canonical_body() {
    let declaration = hub_core::domain::DeviceFeatures {
        version: WireVersion::new(),
        features: 0,
        ext: Default::default(),
    };
    assert_eq!(encode_canonical_body(&declaration).unwrap(), [1, 0]);
    assert_carrier_roundtrip(AccountOperationKind::DEVICE_FEATURES, declaration);
    assert_carrier_roundtrip(
        AccountOperationKind::DEVICE_FEATURES,
        hub_core::domain::DeviceFeatures {
            version: WireVersion::new(),
            features: u64::MAX,
            ext: Default::default(),
        },
    );
    let reference = operation_id(9);
    assert_carrier_roundtrip(
        AccountOperationKind::PROFILE_SET,
        ProfileSet {
            version: WireVersion::new(),
            revision: 1,
            profile_parents: BoundedVec::new(Vec::new()).unwrap(),
            display_name: BoundedString::new("Hub User".to_owned()).unwrap(),
            about: None,
            status: None,
            banner: None,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::SPACE_DIRECTORY_JOINED,
        space_directory_joined(13, 14, 2),
    );
    assert_carrier_roundtrip(
        AccountOperationKind::SPACE_DIRECTORY_LEFT,
        SpaceDirectoryLeft {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([16; 32]),
            membership_operation_id: RoomOperationId::from_bytes([17; 32]),
            reason: SpaceDirectoryLeftReason::REMOVED,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::ACCOUNT_CHECKPOINT,
        AccountCheckpoint {
            version: WireVersion::new(),
            previous: Some(reference),
            covered: BoundedVec::new(vec![AccountCheckpointCoveredHead {
                device_id: DeviceId::from_bytes([18; 32]),
                device_generation: 1,
                source_seq: 4,
                operation_id: operation_id(19),
            }])
            .unwrap(),
            current_count: 2,
            current_digest: [20; 32],
            ext: Default::default(),
        },
    );
}

#[test]
fn carrier_reports_an_unknown_kind_and_rejects_a_wrong_selected_body() {
    let wrong = carrier(AccountOperationKind::PROFILE_SET, &declaration());
    assert!(matches!(
        encode_canonical_body(&wrong),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    // A kind this build does not know decodes as unknown, never as malformed.
    let valid = carrier(AccountOperationKind::DEVICE_FEATURES, &declaration());
    let mut encoded = encode_canonical_body(&valid).unwrap();
    encoded[1] = 127;
    assert!(matches!(
        decode_canonical_body::<AccountOperationPayload>(&encoded),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(127)))
    ));
}

fn bootstrap_hint(marker: u8) -> (AccountId, IrohEndpointId) {
    let endpoint_id = IrohEndpointId::from_bytes([marker.saturating_add(100); 32]);
    (account(marker), endpoint_id)
}

fn space_directory_joined(room: u8, incarnation: u8, hints: u8) -> SpaceDirectoryJoined {
    SpaceDirectoryJoined {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([room; 32]),
        membership_operation_id: RoomOperationId::from_bytes([incarnation; 32]),
        bootstrap: BoundedVec::new((1..=hints).map(bootstrap_hint).collect()).unwrap(),
        ext: Default::default(),
    }
}

#[test]
fn space_directory_shapes_fail_closed() {
    let maximal = space_directory_joined(1, 2, 4);
    assert_eq!(
        encode_canonical_body(&maximal).unwrap().len(),
        SPACE_DIRECTORY_JOINED_BYTES
    );
    let too_many: Vec<_> = (1..=5).map(bootstrap_hint).collect();
    assert!(BoundedVec::<_, SPACE_DIRECTORY_BOOTSTRAP_HINTS>::new(too_many).is_err());
    assert!(encode_canonical_body(&space_directory_joined(1, 2, 0)).is_ok());
    assert!(encode_canonical_body(&space_directory_joined(0, 2, 1)).is_err());
    assert!(encode_canonical_body(&space_directory_joined(1, 0, 1)).is_err());

    let mut unsorted = space_directory_joined(1, 2, 2);
    let mut hints = unsorted.bootstrap.into_inner();
    hints.reverse();
    unsorted.bootstrap = BoundedVec::new(hints).unwrap();
    assert!(encode_canonical_body(&unsorted).is_err());

    let mut duplicate = space_directory_joined(1, 2, 0);
    duplicate.bootstrap = BoundedVec::new(vec![bootstrap_hint(1), bootstrap_hint(1)]).unwrap();
    assert!(encode_canonical_body(&duplicate).is_err());

    let mut zero_account = space_directory_joined(1, 2, 0);
    zero_account.bootstrap = BoundedVec::new(vec![bootstrap_hint(0)]).unwrap();
    assert!(encode_canonical_body(&zero_account).is_err());

    let left = |room: u8, incarnation: u8| SpaceDirectoryLeft {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([room; 32]),
        membership_operation_id: RoomOperationId::from_bytes([incarnation; 32]),
        reason: SpaceDirectoryLeftReason::LEFT,
        ext: Default::default(),
    };
    assert_eq!(
        encode_canonical_body(&left(1, 2)).unwrap().len(),
        SPACE_DIRECTORY_LEFT_BYTES
    );
    assert!(encode_canonical_body(&left(0, 2)).is_err());
    assert!(encode_canonical_body(&left(1, 0)).is_err());

    let mut unknown_reason = encode_canonical_body(&left(1, 2)).unwrap();
    *unknown_reason.last_mut().unwrap() = 3;
    let decoded = decode_canonical_body::<SpaceDirectoryLeft>(&unknown_reason).unwrap();
    assert_eq!(decoded.reason.code(), 3);
    assert!(
        !decoded.reason.is_known(),
        "a later reason decodes, unknown"
    );
}

#[test]
fn causal_and_profile_parents_must_be_strictly_sorted_and_unique() {
    let mut outer = carrier(AccountOperationKind::DEVICE_FEATURES, &declaration());
    outer.causal_parents = BoundedVec::new(vec![operation_id(2), operation_id(1)]).unwrap();
    assert!(encode_canonical_body(&outer).is_err());
    outer.causal_parents = BoundedVec::new(vec![operation_id(1), operation_id(1)]).unwrap();
    assert!(encode_canonical_body(&outer).is_err());

    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: BoundedVec::new(vec![operation_id(2), operation_id(1)]).unwrap(),
        display_name: BoundedString::new(String::new()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&profile).is_err());
}

#[test]
fn profile_revision_must_be_nonzero() {
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 0,
        profile_parents: BoundedVec::new(Vec::new()).unwrap(),
        display_name: BoundedString::new(String::new()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&profile).is_err());
}

#[test]
fn maximal_profile_fits_the_account_payload_budget() {
    let profile_parents = (0..ACCOUNT_OPERATION_CAUSAL_REFS)
        .map(|index| operation_id(index as u8))
        .collect();
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: u64::MAX,
        profile_parents: BoundedVec::new(profile_parents).unwrap(),
        display_name: BoundedString::new("d".repeat(128)).unwrap(),
        about: Some(BoundedString::new("a".repeat(4_096)).unwrap()),
        status: Some(BoundedString::new("s".repeat(4_096)).unwrap()),
        banner: Some(ProfileBannerKey::new("k".repeat(PROFILE_BANNER_KEY_BYTES)).unwrap()),
        ext: Default::default(),
    };
    // A maximal profile, its extension region full, fits the body budget.
    let profile_bytes = encode_canonical_body(&profile).unwrap();
    assert!(profile_bytes.len() + PROFILE_EXTENSION_BYTES <= ACCOUNT_OPERATION_BODY_BYTES);

    let causal_parents = (32..64).map(|index| operation_id(index as u8)).collect();
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: BoundedVec::new(causal_parents).unwrap(),
        operation_body: AccountOperationBody::new(profile_bytes).unwrap(),
    };
    // A known kind's code is one byte of the three an open kind may take, and the shorter body
    // takes a two-byte length of the three the bound allows. A maximal body and a full extension
    // region make up the rest of the bound.
    let encoded = encode_canonical_body(&payload).unwrap();
    let header = encoded.len() - payload.operation_body.len();
    assert_eq!(
        header + 2 + 1 + ACCOUNT_OPERATION_BODY_BYTES + SMALL_EXTENSION_BYTES,
        SIGNED_OP_DOMAIN_PAYLOAD_BYTES
    );
    assert_eq!(
        decode_canonical_body::<AccountOperationPayload>(&encoded).unwrap(),
        payload
    );

    assert!(
        BoundedBytes::<PROFILE_SMALL_AVATAR_BYTES>::new(vec![0; PROFILE_SMALL_AVATAR_BYTES + 1])
            .is_err()
    );
}

/// C25: a banner key is 1 to 40 bytes of lowercase ASCII letters, digits and
/// hyphens, held to that however it arrives; a key no catalog has is still a
/// key, which a viewer shows as the default banner.
#[test]
fn profile_banner_key_is_bounded_lowercase_ascii() {
    let longest = "k".repeat(PROFILE_BANNER_KEY_BYTES);
    for key in [
        "a",
        "-",
        "abstract-01",
        "region-anatolia",
        "no-such-backdrop-9",
        longest.as_str(),
    ] {
        assert_eq!(ProfileBannerKey::new(key.to_owned()).unwrap().as_str(), key);
    }
    let too_long = "k".repeat(PROFILE_BANNER_KEY_BYTES + 1);
    for key in [
        "",
        "Abstract-01",
        "a/b",
        "a b",
        "a_b",
        "a.b",
        "\u{e7}ay",
        too_long.as_str(),
    ] {
        assert!(ProfileBannerKey::new(key.to_owned()).is_err(), "{key:?}");
    }

    let banner_at = minimal_profile_bytes().len() + 2;
    let mut profile_bytes = minimal_profile_bytes();
    profile_bytes.extend([1, 3]);
    profile_bytes.extend(b"sky");
    assert!(decode_canonical_body::<ProfileSet>(&profile_bytes).is_ok());
    for (offset, byte) in [(0, b'S'), (1, b'_'), (2, b' ')] {
        let mut malformed = profile_bytes.clone();
        malformed[banner_at + offset] = byte;
        assert!(
            decode_canonical_body::<ProfileSet>(&malformed).is_err(),
            "{offset} {byte}"
        );
    }
    let mut empty = minimal_profile_bytes();
    empty.extend([1, 0]);
    assert!(decode_canonical_body::<ProfileSet>(&empty).is_err());
}

/// A minimal profile as a minimal client that writes only the core fields
/// does: version, revision, no parents, the name "Ada", no about or status.
fn minimal_profile_bytes() -> Vec<u8> {
    vec![1, 1, 0, 3, b'A', b'd', b'a', 0, 0]
}

fn minimal_profile(banner: Option<&str>) -> ProfileSet {
    ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: BoundedVec::new(Vec::new()).unwrap(),
        display_name: BoundedString::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: banner.map(|key| ProfileBannerKey::new(key.to_owned()).unwrap()),
        ext: Default::default(),
    }
}

/// The banner is always encoded, its absence as one byte: a profile without that
/// byte is cut short and refused, and the empty extension region written out is a
/// second encoding, refused.
#[test]
fn profile_banner_is_encoded_in_full() {
    let core_only = minimal_profile(None);
    let mut full = minimal_profile_bytes();
    full.push(0);
    assert_eq!(encode_canonical_body(&core_only).unwrap(), full);
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&full).unwrap(),
        core_only
    );
    assert!(decode_canonical_body::<ProfileSet>(&minimal_profile_bytes()).is_err());

    let with_banner = minimal_profile(Some("region-anatolia"));
    let mut expected = minimal_profile_bytes();
    expected.extend([1, 15]);
    expected.extend(b"region-anatolia");
    assert_eq!(encode_canonical_body(&with_banner).unwrap(), expected);
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&expected).unwrap(),
        with_banner
    );

    let mut explicit_region = full;
    explicit_region.push(0);
    assert!(matches!(
        decode_canonical_body::<ProfileSet>(&explicit_region),
        Err(CanonicalWireError::NonCanonical)
    ));

    // The account payload carries the body as the author encoded it.
    assert_carrier_roundtrip(AccountOperationKind::PROFILE_SET, with_banner);
}

#[test]
fn account_payload_wire_order_is_explicit_not_a_serde_enum() {
    #[derive(Serialize)]
    struct Prefix<'a> {
        version: WireVersion,
        operation_kind: AccountOperationKind,
        causal_parents: &'a BoundedVec<OperationId, ACCOUNT_OPERATION_CAUSAL_REFS>,
    }

    let payload = carrier(AccountOperationKind::DEVICE_FEATURES, &declaration());
    let encoded = encode_canonical_body(&payload).unwrap();
    let prefix = postcard::to_allocvec(&Prefix {
        version: payload.version,
        operation_kind: payload.operation_kind,
        causal_parents: &payload.causal_parents,
    })
    .unwrap();
    assert!(encoded.starts_with(&prefix));
    assert_eq!(&encoded[..2], &[1, 18]);
}

/// The retired account-operation kinds -- the account-log contact operations (2-9), the signed
/// packet activity and its retention checkpoint (10-11) and the legacy room-membership records
/// (12-14) -- are reserved: a payload naming one is refused as invalid, never read as a newer
/// build's unknown kind.
#[test]
fn retired_account_operation_kinds_are_reserved_and_refused() {
    let reserved: Vec<u16> = (2..=14).collect();
    assert_eq!(AccountOperationKind::RESERVED, reserved.as_slice());
    let valid = carrier(AccountOperationKind::DEVICE_FEATURES, &declaration());
    for code in 2_u8..=14 {
        assert!(AccountOperationKind::is_reserved(u16::from(code)));
        assert!(postcard::from_bytes::<AccountOperationKind>(&[code]).is_err());
        let mut encoded = encode_canonical_body(&valid).unwrap();
        encoded[1] = code;
        let decoded = decode_canonical_body::<AccountOperationPayload>(&encoded);
        assert!(decoded.is_err(), "code {code}");
        assert!(
            !matches!(decoded, Err(CanonicalWireError::Unknown(_))),
            "code {code} must not decode as unknown"
        );
    }
    for code in [0, 1, 15, 18, 19] {
        assert!(!AccountOperationKind::is_reserved(code));
    }
}
