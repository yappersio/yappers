use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    domain::{
        AccountContactBlocked, AccountContactUnblocked, AccountOperationBody,
        AccountOperationPayload, AccountRequestExpired, AccountRequestIgnored,
        ActivityRetentionCheckpoint, ContactAccepted, ContactRemoved, ContactRequested,
        PacketActivity, ProfileSet, RequestWithdrawn, RoomMembershipCreated, RoomMembershipJoined,
        RoomMembershipReplaced,
    },
    ids::{AccountId, DeliveryId, FriendRequestId, OperationId, PacketId, RoomId, RoomOperationId},
    limits::{
        ACCOUNT_OPERATION_BODY_BYTES, ACCOUNT_OPERATION_CAUSAL_REFS, PROFILE_SMALL_AVATAR_BYTES,
        ROOM_MEMBERSHIP_ACCOUNT_TIPS, ROOM_MEMBERSHIP_CANONICAL_TIP_BYTES,
        ROOM_MEMBERSHIP_FRONTIER_TIPS, SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    },
    room_join::RoomMembershipWitness,
    wire::{AccountOperationKind, ActivityDirection, ContentType, PacketKind, WireVersion},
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
        (AccountOperationKind::ROOM_MEMBERSHIP_JOINED, 12),
        (AccountOperationKind::ROOM_MEMBERSHIP_CREATED, 13),
        (AccountOperationKind::ROOM_MEMBERSHIP_REPLACED, 14),
    ];
    for (kind, code) in operation_codes {
        assert_eq!(kind.code(), code);
        assert_eq!(AccountOperationKind::from_code(code).unwrap(), kind);
    }
    assert!(AccountOperationKind::from_code(0).is_err());
    assert!(AccountOperationKind::from_code(15).is_err());

    assert_eq!(ActivityDirection::SENT.code(), 1);
    assert_eq!(ActivityDirection::RECEIVED.code(), 2);
    assert!(ActivityDirection::from_code(0).is_err());
    assert!(ActivityDirection::from_code(3).is_err());
}

#[test]
fn room_membership_discovery_contract_names_and_limits_are_exact() {
    assert_eq!(
        <RoomMembershipCreated as hub_core::codec::CanonicalBody>::BODY_NAME,
        "room-membership-created-v1"
    );
    assert_eq!(
        <RoomMembershipReplaced as hub_core::codec::CanonicalBody>::BODY_NAME,
        "room-membership-replaced-v1"
    );
    assert_eq!(ROOM_MEMBERSHIP_FRONTIER_TIPS, 64);
    assert_eq!(ROOM_MEMBERSHIP_ACCOUNT_TIPS, 1_024);
    assert_eq!(ROOM_MEMBERSHIP_CANONICAL_TIP_BYTES, 256 * 1_024);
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
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_REQUESTED,
        ContactRequested {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_ACCEPTED,
        ContactAccepted {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::REQUEST_IGNORED,
        AccountRequestIgnored {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_BLOCKED,
        AccountContactBlocked {
            version: WireVersion::new(),
            peer_account: peer,
            request_id: Some(request_id),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_UNBLOCKED,
        AccountContactUnblocked {
            version: WireVersion::new(),
            peer_account: peer,
            blocked_operation_id: reference,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::REQUEST_WITHDRAWN,
        RequestWithdrawn {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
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
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::CONTACT_REMOVED,
        ContactRemoved {
            version: WireVersion::new(),
            request_id,
            peer_account: peer,
            accepted_operation_id: reference,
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
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::ACTIVITY_RETENTION_CHECKPOINT,
        ActivityRetentionCheckpoint {
            version: WireVersion::new(),
            minimum_partition: 202607,
            minimum_generation: 2,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::ROOM_MEMBERSHIP_JOINED,
        RoomMembershipJoined {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([13; 32]),
            membership_witness: RoomMembershipWitness::admin_grant(RoomOperationId::from_bytes(
                [14; 32],
            )),
            provider_account_id: account(15),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::ROOM_MEMBERSHIP_CREATED,
        RoomMembershipCreated {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([16; 32]),
            creator_genesis_operation_id: operation_id(17),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKind::ROOM_MEMBERSHIP_REPLACED,
        RoomMembershipReplaced {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([18; 32]),
            membership_epoch: 2,
            predecessor_membership_operation_ids: BoundedVec::new(vec![
                operation_id(19),
                operation_id(20),
            ])
            .unwrap(),
            membership_witness: RoomMembershipWitness::admin_grant(RoomOperationId::from_bytes(
                [21; 32],
            )),
            provider_account_id: account(22),
        },
    );
}

#[test]
fn carrier_rejects_unknown_kind_and_wrong_selected_body() {
    let requested = ContactRequested {
        version: WireVersion::new(),
        request_id: request(1),
        peer_account: account(2),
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
    };
    let wrong = carrier(AccountOperationKind::ACTIVITY_PACKET, &retention);
    assert!(matches!(
        encode_canonical_body(&wrong),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    let valid = carrier(AccountOperationKind::CONTACT_REQUESTED, &requested);
    let mut encoded = encode_canonical_body(&valid).unwrap();
    encoded[1] = 15;
    assert!(matches!(
        decode_canonical_body::<AccountOperationPayload>(&encoded),
        Err(CanonicalWireError::Decode(_))
    ));
}

#[test]
fn room_membership_discovery_shapes_fail_closed() {
    let created = RoomMembershipCreated {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([0; 32]),
        creator_genesis_operation_id: operation_id(1),
    };
    assert!(encode_canonical_body(&created).is_err());
    let created = RoomMembershipCreated {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        creator_genesis_operation_id: operation_id(0),
    };
    assert!(encode_canonical_body(&created).is_err());

    let replacement = |membership_epoch, predecessors| RoomMembershipReplaced {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        membership_epoch,
        predecessor_membership_operation_ids: BoundedVec::new(predecessors).unwrap(),
        membership_witness: RoomMembershipWitness::admin_grant(RoomOperationId::from_bytes(
            [2; 32],
        )),
        provider_account_id: account(3),
    };
    assert!(encode_canonical_body(&replacement(1, vec![operation_id(1)])).is_err());
    assert!(encode_canonical_body(&replacement(2, Vec::new())).is_err());
    assert!(
        encode_canonical_body(&replacement(2, vec![operation_id(2), operation_id(1)])).is_err()
    );
    assert!(
        encode_canonical_body(&replacement(2, vec![operation_id(1), operation_id(1)])).is_err()
    );

    let mut zero_selector = replacement(2, vec![operation_id(1)]);
    zero_selector.provider_account_id = account(0);
    assert!(encode_canonical_body(&zero_selector).is_err());
    let mut zero_selector = replacement(2, vec![operation_id(1)]);
    zero_selector.room_id = RoomId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_selector).is_err());
    let mut zero_selector = replacement(2, vec![operation_id(1)]);
    zero_selector.membership_witness.operation_id = RoomOperationId::from_bytes([0; 32]);
    assert!(encode_canonical_body(&zero_selector).is_err());

    let maximum = (1..=64).map(operation_id).collect();
    assert!(encode_canonical_body(&replacement(2, maximum)).is_ok());
    let overflow = (1..=65).map(operation_id).collect();
    assert!(BoundedVec::<OperationId, ROOM_MEMBERSHIP_FRONTIER_TIPS>::new(overflow).is_err());
}

#[test]
fn causal_and_profile_parents_must_be_strictly_sorted_and_unique() {
    let requested = ContactRequested {
        version: WireVersion::new(),
        request_id: request(1),
        peer_account: account(2),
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
        };
        assert!(encode_canonical_body(&checkpoint).is_err());
    }

    let checkpoint = ActivityRetentionCheckpoint {
        version: WireVersion::new(),
        minimum_partition: 202_607,
        minimum_generation: 0,
    };
    assert!(encode_canonical_body(&checkpoint).is_err());

    for minimum_partition in [200_001, 999_912] {
        let checkpoint = ActivityRetentionCheckpoint {
            version: WireVersion::new(),
            minimum_partition,
            minimum_generation: u32::MAX,
        };
        let encoded = encode_canonical_body(&checkpoint).unwrap();
        assert_eq!(
            decode_canonical_body::<ActivityRetentionCheckpoint>(&encoded).unwrap(),
            checkpoint
        );
    }
}

#[test]
fn maximal_profile_fills_the_exact_account_payload_budget() {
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
    };
    let profile_bytes = encode_canonical_body(&profile).unwrap();
    assert_eq!(profile_bytes.len(), ACCOUNT_OPERATION_BODY_BYTES);

    let causal_parents = (32..64).map(|index| operation_id(index as u8)).collect();
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: BoundedVec::new(causal_parents).unwrap(),
        operation_body: AccountOperationBody::new(profile_bytes).unwrap(),
    };
    let encoded = encode_canonical_body(&payload).unwrap();
    assert_eq!(encoded.len(), SIGNED_OP_DOMAIN_PAYLOAD_BYTES);
    assert_eq!(
        decode_canonical_body::<AccountOperationPayload>(&encoded).unwrap(),
        payload
    );

    assert!(
        BoundedBytes::<PROFILE_SMALL_AVATAR_BYTES>::new(vec![0; PROFILE_SMALL_AVATAR_BYTES + 1])
            .is_err()
    );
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
