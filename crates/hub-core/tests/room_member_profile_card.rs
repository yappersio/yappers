use hub_core::{
    bounded::{BoundedBytes, BoundedString},
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body},
    domains::SignatureDomain,
    ids::{AccountId, DeviceId, ManifestId, RoomId},
    limits::{PROFILE_SMALL_AVATAR_BYTES, ROOM_MEMBER_PROFILE_CARD_BYTES},
    message::MessageType,
    room_member_profile_card::{
        RoomMemberProfileCard, RoomMemberProfileCardShapeError, RoomMemberProfileCardUnsigned,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

#[test]
fn room_member_profile_card_round_trips_canonically() {
    let card = card(7);
    let unsigned = card.unsigned.clone();

    assert_round_trip(&unsigned);
    assert_round_trip(&card);
    assert!(encode_canonical_body(&card).unwrap().len() <= ROOM_MEMBER_PROFILE_CARD_BYTES);
}

#[test]
fn room_member_profile_card_is_room_scoped_and_deterministic() {
    let first = encode_canonical_body(&card(7)).unwrap();
    let second = encode_canonical_body(&card(7)).unwrap();
    let other_room = encode_canonical_body(&card(8)).unwrap();

    assert_eq!(first, second);
    assert_ne!(first, other_room);
    assert_eq!(
        *blake3::hash(&first).as_bytes(),
        [
            56, 46, 13, 72, 146, 17, 222, 212, 84, 251, 69, 38, 177, 250, 254, 147, 0, 10, 214,
            128, 64, 183, 199, 88, 217, 195, 61, 92, 81, 109, 66, 163,
        ]
    );
    assert_eq!(
        SignatureDomain::RoomMemberProfileCard.as_bytes(),
        b"hub.room-member-profile-card.v1"
    );
    assert_eq!(
        SignatureDomain::RoomMemberProfileCard.message_type(),
        MessageType::DeviceOperation
    );
}

#[test]
fn room_member_profile_card_rejects_invalid_selectors_and_signature() {
    let mut unsigned = card(7).unsigned;
    unsigned.room_id = RoomId::from_bytes([0; 32]);
    assert_eq!(
        unsigned.validate_shape(),
        Err(RoomMemberProfileCardShapeError::ZeroRoomId)
    );

    let mut signed = card(7);
    signed.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        signed.validate_shape(),
        Err(RoomMemberProfileCardShapeError::ZeroSignature)
    );
}

#[test]
fn room_member_profile_card_rejects_over_limit_canonical_input() {
    assert!(matches!(
        decode_canonical_body::<RoomMemberProfileCard>(&vec![
            0;
            ROOM_MEMBER_PROFILE_CARD_BYTES + 1
        ]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}

fn card(room_byte: u8) -> RoomMemberProfileCard {
    RoomMemberProfileCard {
        version: WireVersion::new(),
        unsigned: RoomMemberProfileCardUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([room_byte; 32]),
            account_id: AccountId::from_bytes([2; 32]),
            manifest_id: ManifestId::from_bytes([3; 32]),
            manifest_generation: 1,
            signer_device_id: DeviceId::from_bytes([4; 32]),
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([5; 32]),
            profile_revision: 1,
            display_name: BoundedString::new("Ada".to_owned()).unwrap(),
            small_avatar: Some(
                BoundedBytes::<PROFILE_SMALL_AVATAR_BYTES>::new(vec![6; 12]).unwrap(),
            ),
            issued_at_ms: 1,
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

fn assert_round_trip<T>(value: &T)
where
    T: CanonicalBody + PartialEq + std::fmt::Debug,
{
    let encoded = encode_canonical_body(value).unwrap();
    assert_eq!(decode_canonical_body::<T>(&encoded).unwrap(), *value);
}
