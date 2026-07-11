use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    domain::{
        AccountOperationBodyV1, AccountOperationPayloadV1, ContactAcceptedV1, ContactBlockedV1,
        ContactRemovedV1, ContactRequestedV1, ContactUnblockedV1, PacketActivityV1, ProfileSetV1,
        RequestExpiredV1, RequestIgnoredV1, RequestWithdrawnV1,
    },
    ids::{AccountId, DeliveryId, FriendRequestId, OperationId, PacketId},
    limits::{
        ACCOUNT_OPERATION_BODY_BYTES, ACCOUNT_OPERATION_CAUSAL_REFS, PROFILE_SMALL_AVATAR_BYTES,
        SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    },
    wire::{AccountOperationKindV1, ActivityDirectionV1, PacketKindV1, WireVersionV1},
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

fn carrier<T: hub_core::codec::CanonicalBodyV1>(
    kind: AccountOperationKindV1,
    body: &T,
) -> AccountOperationPayloadV1 {
    AccountOperationPayloadV1 {
        version: WireVersionV1::new(),
        operation_kind: kind,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        operation_body: BoundedBytes::new(encode_canonical_body(body).unwrap()).unwrap(),
    }
}

fn assert_carrier_roundtrip<T: hub_core::codec::CanonicalBodyV1>(
    kind: AccountOperationKindV1,
    body: T,
) {
    let value = carrier(kind, &body);
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<AccountOperationPayloadV1>(&encoded).unwrap(),
        value
    );
}

#[test]
fn account_operation_and_activity_codes_are_exact_and_closed() {
    let operation_codes = [
        (AccountOperationKindV1::PROFILE_SET, 1),
        (AccountOperationKindV1::CONTACT_REQUESTED, 2),
        (AccountOperationKindV1::CONTACT_ACCEPTED, 3),
        (AccountOperationKindV1::REQUEST_IGNORED, 4),
        (AccountOperationKindV1::CONTACT_BLOCKED, 5),
        (AccountOperationKindV1::CONTACT_UNBLOCKED, 6),
        (AccountOperationKindV1::REQUEST_WITHDRAWN, 7),
        (AccountOperationKindV1::REQUEST_EXPIRED, 8),
        (AccountOperationKindV1::CONTACT_REMOVED, 9),
        (AccountOperationKindV1::ACTIVITY_PACKET, 10),
    ];
    for (kind, code) in operation_codes {
        assert_eq!(kind.code(), code);
        assert_eq!(AccountOperationKindV1::from_code(code).unwrap(), kind);
    }
    assert!(AccountOperationKindV1::from_code(0).is_err());
    assert!(AccountOperationKindV1::from_code(11).is_err());

    assert_eq!(ActivityDirectionV1::SENT.code(), 1);
    assert_eq!(ActivityDirectionV1::RECEIVED.code(), 2);
    assert!(ActivityDirectionV1::from_code(0).is_err());
    assert!(ActivityDirectionV1::from_code(3).is_err());
}

#[test]
fn every_kind_accepts_its_selected_canonical_body() {
    let peer = account(7);
    let request_id = request(8);
    let reference = operation_id(9);
    assert_carrier_roundtrip(
        AccountOperationKindV1::PROFILE_SET,
        ProfileSetV1 {
            version: WireVersionV1::new(),
            revision: 1,
            profile_parents: BoundedVec::new(Vec::new()).unwrap(),
            display_name: BoundedString::new("Hub User".to_owned()).unwrap(),
            about: None,
            status: None,
            small_avatar: None,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::CONTACT_REQUESTED,
        ContactRequestedV1 {
            version: WireVersionV1::new(),
            request_id,
            peer_account: peer,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::CONTACT_ACCEPTED,
        ContactAcceptedV1 {
            version: WireVersionV1::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::REQUEST_IGNORED,
        RequestIgnoredV1 {
            version: WireVersionV1::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::CONTACT_BLOCKED,
        ContactBlockedV1 {
            version: WireVersionV1::new(),
            peer_account: peer,
            request_id: Some(request_id),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::CONTACT_UNBLOCKED,
        ContactUnblockedV1 {
            version: WireVersionV1::new(),
            peer_account: peer,
            blocked_operation_id: reference,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::REQUEST_WITHDRAWN,
        RequestWithdrawnV1 {
            version: WireVersionV1::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::REQUEST_EXPIRED,
        RequestExpiredV1 {
            version: WireVersionV1::new(),
            request_id,
            peer_account: peer,
            requested_operation_id: reference,
            ignored_operation_id: Some(operation_id(10)),
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::CONTACT_REMOVED,
        ContactRemovedV1 {
            version: WireVersionV1::new(),
            request_id,
            peer_account: peer,
            accepted_operation_id: reference,
        },
    );
    assert_carrier_roundtrip(
        AccountOperationKindV1::ACTIVITY_PACKET,
        PacketActivityV1 {
            version: WireVersionV1::new(),
            direction: ActivityDirectionV1::SENT,
            peer_account: peer,
            delivery_id: DeliveryId::from_bytes([11; 16]),
            packet_id: PacketId::from_bytes([12; 32]),
            delivery_revision: 3,
            packet_kind: PacketKindV1::GENERIC,
            byte_count: 1,
        },
    );
}

#[test]
fn carrier_rejects_unknown_kind_and_wrong_selected_body() {
    let requested = ContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id: request(1),
        peer_account: account(2),
    };
    let wrong = carrier(AccountOperationKindV1::PROFILE_SET, &requested);
    assert!(matches!(
        encode_canonical_body(&wrong),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    let valid = carrier(AccountOperationKindV1::CONTACT_REQUESTED, &requested);
    let mut encoded = encode_canonical_body(&valid).unwrap();
    encoded[1] = 11;
    assert!(matches!(
        decode_canonical_body::<AccountOperationPayloadV1>(&encoded),
        Err(CanonicalWireError::Decode(_))
    ));
}

#[test]
fn causal_and_profile_parents_must_be_strictly_sorted_and_unique() {
    let requested = ContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id: request(1),
        peer_account: account(2),
    };
    let mut outer = carrier(AccountOperationKindV1::CONTACT_REQUESTED, &requested);
    outer.causal_parents = BoundedVec::new(vec![operation_id(2), operation_id(1)]).unwrap();
    assert!(encode_canonical_body(&outer).is_err());
    outer.causal_parents = BoundedVec::new(vec![operation_id(1), operation_id(1)]).unwrap();
    assert!(encode_canonical_body(&outer).is_err());

    let profile = ProfileSetV1 {
        version: WireVersionV1::new(),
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
    let profile = ProfileSetV1 {
        version: WireVersionV1::new(),
        revision: 0,
        profile_parents: BoundedVec::new(Vec::new()).unwrap(),
        display_name: BoundedString::new(String::new()).unwrap(),
        about: None,
        status: None,
        small_avatar: None,
    };
    assert!(encode_canonical_body(&profile).is_err());

    let activity = PacketActivityV1 {
        version: WireVersionV1::new(),
        direction: ActivityDirectionV1::RECEIVED,
        peer_account: account(1),
        delivery_id: DeliveryId::from_bytes([2; 16]),
        packet_id: PacketId::from_bytes([3; 32]),
        delivery_revision: 0,
        packet_kind: PacketKindV1::GENERIC,
        byte_count: 0,
    };
    assert!(encode_canonical_body(&activity).is_err());
}

#[test]
fn maximal_profile_fills_the_exact_account_payload_budget() {
    let profile_parents = (0..ACCOUNT_OPERATION_CAUSAL_REFS)
        .map(|index| operation_id(index as u8))
        .collect();
    let profile = ProfileSetV1 {
        version: WireVersionV1::new(),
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
    let payload = AccountOperationPayloadV1 {
        version: WireVersionV1::new(),
        operation_kind: AccountOperationKindV1::PROFILE_SET,
        causal_parents: BoundedVec::new(causal_parents).unwrap(),
        operation_body: AccountOperationBodyV1::new(profile_bytes).unwrap(),
    };
    let encoded = encode_canonical_body(&payload).unwrap();
    assert_eq!(encoded.len(), SIGNED_OP_DOMAIN_PAYLOAD_BYTES);
    assert_eq!(
        decode_canonical_body::<AccountOperationPayloadV1>(&encoded).unwrap(),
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
        version: WireVersionV1,
        operation_kind: AccountOperationKindV1,
        causal_parents: &'a BoundedVec<OperationId, ACCOUNT_OPERATION_CAUSAL_REFS>,
    }

    let requested = ContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id: request(1),
        peer_account: account(2),
    };
    let payload = carrier(AccountOperationKindV1::CONTACT_REQUESTED, &requested);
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
