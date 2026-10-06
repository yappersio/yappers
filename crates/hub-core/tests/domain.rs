use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    domain::{
        AccountContactBlocked, AccountContactUnblocked, AccountOperationBody,
        AccountOperationPayload, AccountRequestExpired, AccountRequestIgnored,
        ActivityRetentionCheckpoint, ContactAccepted, ContactRemoved, ContactRequested,
        PacketActivity, ProfileBannerKey, ProfileSet, RequestWithdrawn, SpaceDirectoryJoined,
        SpaceDirectoryLeft,
    },
    ids::{
        AccountId, DeliveryId, FriendRequestId, IrohEndpointId, OperationId, PacketId, RoomId,
        RoomOperationId,
    },
    limits::{
        ACCOUNT_OPERATION_BODY_BYTES, ACCOUNT_OPERATION_CAUSAL_REFS, PROFILE_BANNER_KEY_BYTES,
        PROFILE_EXTENSION_BYTES, PROFILE_SMALL_AVATAR_BYTES, SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
        SPACE_DIRECTORY_BOOTSTRAP_HINTS, SPACE_DIRECTORY_JOINED_BYTES, SPACE_DIRECTORY_LEFT_BYTES,
        SPACE_DIRECTORY_ROOMS,
    },
    wire::{
        AccountOperationKind, ActivityDirection, ContentType, PacketKind, SpaceDirectoryLeftReason,
        WireVersion,
    },
};
use serde::Serialize;

fn operation_id(marker: u8) -> OperationId {
    OperationId::from_bytes([marker; 32])
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn request(marker: u8) -> FriendRequestId {
    FriendRequestId::from_bytes([marker; 16])
}

fn carrier<T: hub_core::codec::CanonicalBody>(
    kind: AccountOperationKind,
    body: &T,
) -> AccountOperationPayload {
    AccountOperationPayload {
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
        (AccountOperationKind::CONTACT_REQUESTED, 2),
        (AccountOperationKind::CONTACT_ACCEPTED, 3),
        (AccountOperationKind::REQUEST_IGNORED, 4),
        (AccountOperationKind::CONTACT_BLOCKED, 5),
        (AccountOperationKind::CONTACT_UNBLOCKED, 6),
        (AccountOperationKind::REQUEST_WITHDRAWN, 7),
        (AccountOperationKind::REQUEST_EXPIRED, 8),
        (AccountOperationKind::CONTACT_REMOVED, 9),
        (AccountOperationKind::ACTIVITY_PACKET, 10),
        (AccountOperationKind::ACTIVITY_RETENTION_CHECKPOINT, 11),
        (AccountOperationKind::SPACE_DIRECTORY_JOINED, 15),
        (AccountOperationKind::SPACE_DIRECTORY_LEFT, 16),
    ];
    for (kind, code) in operation_codes {
        assert_eq!(kind.code(), code);
        assert!(kind.is_known());
        assert_eq!(
            postcard::from_bytes::<AccountOperationKind>(&[code as u8]).unwrap(),
            kind
        );
    }
    // 12-14 are the retired legacy room-membership records, reserved. The
    // registry is open: an unknown code decodes, and is not known.
    for code in [0_u8, 12, 13, 14, 17] {
        assert!(
            !postcard::from_bytes::<AccountOperationKind>(&[code])
                .unwrap()
                .is_known()
        );
    }

    assert_eq!(SpaceDirectoryLeftReason::LEFT.code(), 1);
    assert_eq!(SpaceDirectoryLeftReason::REMOVED.code(), 2);
    assert!(SpaceDirectoryLeftReason::from_code(0).is_err());
    assert!(SpaceDirectoryLeftReason::from_code(3).is_err());

    assert_eq!(ActivityDirection::SENT.code(), 1);
    assert_eq!(ActivityDirection::RECEIVED.code(), 2);
    assert!(ActivityDirection::from_code(0).is_err());
    assert!(ActivityDirection::from_code(3).is_err());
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
    let peer = account(7);
    let request_id = request(8);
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
            small_avatar: None,
            banner: None,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_REQUESTED,
        ContactRequested {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_ACCEPTED,
        ContactAccepted {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::REQUEST_IGNORED,
        AccountRequestIgnored {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_BLOCKED,
        AccountContactBlocked {
            version: WireVersion::new(),
            peer_account: peer,
            request_id: Some(request_id),
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_UNBLOCKED,
        AccountContactUnblocked {
            version: WireVersion::new(),
            peer_account: peer,
            blocked_operation_id: reference,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::REQUEST_WITHDRAWN,
        RequestWithdrawn {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::REQUEST_EXPIRED,
        AccountRequestExpired {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
            ignored_operation_id: Some(operation_id(10)),
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_REMOVED,
        ContactRemoved {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            accepted_operation_id: reference,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::ACTIVITY_PACKET,
        PacketActivity {
            version: WireVersion::new(),
            direction: ActivityDirection::SENT,
            peer_account: peer,
            delivery_id: DeliveryId::from_bytes([11; 16]),
            packet_id: PacketId::from_bytes([12; 32]),
            delivery_revision: 3,
            packet_kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            byte_count: 1,
            ext: Default::default(),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::ACTIVITY_RETENTION_CHECKPOINT,
        ActivityRetentionCheckpoint {
            version: WireVersion::new(),
            minimum_partition: 202607,
            minimum_generation: 2,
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
}

#[test]
fn carrier_reports_an_unknown_kind_and_rejects_a_wrong_selected_body() {
    let requested = ContactRequested {
        version: WireVersion::new(),
        request_id: request(1),
        peer_account: account(2),
        ext: Default::default(),
    };
    let wrong = carrier(AccountOperationKind::PROFILE_SET, &requested);
    assert!(matches!(
        encode_canonical_body(&wrong),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    let retention = ActivityRetentionCheckpoint {
        version: WireVersion::new(),
        minimum_partition: 202_607,
        minimum_generation: 1,
        ext: Default::default(),
    };
    let wrong = carrier(AccountOperationKind::ACTIVITY_PACKET, &retention);
    assert!(matches!(
        encode_canonical_body(&wrong),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    let valid = carrier(AccountOperationKind::CONTACT_REQUESTED, &requested);
    let mut encoded = encode_canonical_body(&valid).unwrap();
    encoded[1] = 12;
    assert!(matches!(
        decode_canonical_body::<AccountOperationPayload>(&encoded),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(12)))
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
    assert!(decode_canonical_body::<SpaceDirectoryLeft>(&unknown_reason).is_err());
}

#[test]
fn causal_and_profile_parents_must_be_strictly_sorted_and_unique() {
    let requested = ContactRequested {
        version: WireVersion::new(),
        request_id: request(1),
        peer_account: account(2),
        ext: Default::default(),
    };
    let mut outer = carrier(AccountOperationKind::CONTACT_REQUESTED, &requested);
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
        small_avatar: None,
        banner: None,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&profile).is_err());
}

#[test]
fn profile_revision_and_activity_bytes_must_be_nonzero() {
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 0,
        profile_parents: BoundedVec::new(Vec::new()).unwrap(),
        display_name: BoundedString::new(String::new()).unwrap(),
        about: None,
        status: None,
        small_avatar: None,
        banner: None,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&profile).is_err());

    let activity = PacketActivity {
        version: WireVersion::new(),
        direction: ActivityDirection::RECEIVED,
        peer_account: account(1),
        delivery_id: DeliveryId::from_bytes([2; 16]),
        packet_id: PacketId::from_bytes([3; 32]),
        delivery_revision: 0,
        packet_kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        byte_count: 0,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&activity).is_err());
}

#[test]
fn activity_retention_checkpoint_requires_valid_partition_and_generation() {
    for minimum_partition in [199_912, 202_600, 202_613, 1_000_001] {
        let checkpoint = ActivityRetentionCheckpoint {
            version: WireVersion::new(),
            minimum_partition,
            minimum_generation: 1,
            ext: Default::default(),
        };
        assert!(encode_canonical_body(&checkpoint).is_err());
    }

    let checkpoint = ActivityRetentionCheckpoint {
        version: WireVersion::new(),
        minimum_partition: 202_607,
        minimum_generation: 0,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&checkpoint).is_err());

    for minimum_partition in [200_001, 999_912] {
        let checkpoint = ActivityRetentionCheckpoint {
            version: WireVersion::new(),
            minimum_partition,
            minimum_generation: u32::MAX,
            ext: Default::default(),
        };
        let encoded = encode_canonical_body(&checkpoint).unwrap();
        assert_eq!(
            decode_canonical_body::<ActivityRetentionCheckpoint>(&encoded).unwrap(),
            checkpoint
        );
    }
}

#[test]
fn maximal_profile_fills_the_account_payload_budget_but_its_region() {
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
        small_avatar: Some(BoundedBytes::new(vec![0; PROFILE_SMALL_AVATAR_BYTES]).unwrap()),
        banner: Some(ProfileBannerKey::new("k".repeat(PROFILE_BANNER_KEY_BYTES)).unwrap()),
        ext: Default::default(),
    };
    // The bound leaves room for a whole extension region.
    let profile_bytes = encode_canonical_body(&profile).unwrap();
    assert_eq!(
        profile_bytes.len() + PROFILE_EXTENSION_BYTES,
        ACCOUNT_OPERATION_BODY_BYTES
    );

    let causal_parents = (32..64).map(|index| operation_id(index as u8)).collect();
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: BoundedVec::new(causal_parents).unwrap(),
        operation_body: AccountOperationBody::new(profile_bytes).unwrap(),
    };
    // A known kind's code is one byte of the three an open kind may take.
    let encoded = encode_canonical_body(&payload).unwrap();
    assert_eq!(
        encoded.len() + PROFILE_EXTENSION_BYTES + 2,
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

/// A minimal profile as the build before C25 encoded it, and as a minimal
/// client that writes only the core fields still does: version, revision,
/// no parents, the name "Ada", no about, status or photo.
fn minimal_profile_bytes() -> Vec<u8> {
    vec![1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0]
}

fn minimal_profile(banner: Option<&str>) -> ProfileSet {
    ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: BoundedVec::new(Vec::new()).unwrap(),
        display_name: BoundedString::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        small_avatar: None,
        banner: banner.map(|key| ProfileBannerKey::new(key.to_owned()).unwrap()),
        ext: Default::default(),
    }
}

/// P-FORWARD-COMPAT D5: the banner is a frozen tail field, always encoded in
/// full; a profile stored before it, without the byte, still reads as "no
/// banner"; and the empty extension region written out is a second encoding,
/// refused.
#[test]
fn profile_banner_is_a_frozen_tail_field_encoded_in_full() {
    let core_only = minimal_profile(None);
    let mut full = minimal_profile_bytes();
    full.push(0);
    assert_eq!(encode_canonical_body(&core_only).unwrap(), full);
    for stored in [minimal_profile_bytes(), full.clone()] {
        assert_eq!(
            decode_canonical_body::<ProfileSet>(&stored).unwrap(),
            core_only
        );
    }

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

    let requested = ContactRequested {
        version: WireVersion::new(),
        request_id: request(1),
        peer_account: account(2),
        ext: Default::default(),
    };
    let payload = carrier(AccountOperationKind::CONTACT_REQUESTED, &requested);
    let encoded = encode_canonical_body(&payload).unwrap();
    let prefix = postcard::to_allocvec(&Prefix {
        version: payload.version,
        operation_kind: payload.operation_kind,
        causal_parents: &payload.causal_parents,
    })
    .unwrap();
    assert!(encoded.starts_with(&prefix));
    assert_eq!(&encoded[..2], &[1, 2]);
}
