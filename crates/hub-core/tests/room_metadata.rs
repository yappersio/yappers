use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, DeviceId, ManifestId, RoomBrandingBlobHash, RoomBrandingId, RoomId,
        RoomOperationId,
    },
    limits::{
        ROOM_AVATAR_DECODED_ALLOC_BYTES, ROOM_AVATAR_ENCODED_BYTES, ROOM_AVATAR_MAX_DIMENSION,
        ROOM_AVATAR_MAX_PIXELS, ROOM_METADATA_ACTION_BYTES,
    },
    room_metadata::{
        RoomAvatarContentRef, RoomAvatarMediaType, RoomMetadataAction, RoomMetadataActionKind,
        RoomMetadataAvatarChangeKind, RoomMetadataNameChangeKind, RoomMetadataShapeError,
        decode_room_metadata_action, derive_room_branding_blob_hash, derive_room_branding_id,
    },
    room_operation::{
        RoomAuthorityReference, RoomOperationIdBody, RoomOperationKind, RoomOperationUnsigned,
        SignedRoomOperation, derive_room_operation_id,
    },
    wire::{Ed25519Signature, WireVersion},
};

const AVATAR_REF_HEX: &str = "01040404040404040404040404040404040404040404040404040404040404040405050505050505050505050505050505050505050505050505050505050505058080040180048004";
const METADATA_ACTION_HEX: &str = "0101010303030303030303030303030303030303030303030303030303030303030303020109436176652043726577030101040404040404040404040404040404040404040404040404040404040404040405050505050505050505050505050505050505050505050505050505050505058080040180048004";

#[test]
fn room_metadata_action_round_trips_and_has_stable_codes() {
    let action = action();
    let avatar = action.avatar.as_ref().unwrap();

    assert_round_trip(avatar);
    assert_round_trip(&action);
    assert_eq!(RoomOperationKind::METADATA.code(), 5);
    assert_eq!(RoomMetadataActionKind::UPDATED.code(), 1);
    assert_eq!(RoomMetadataNameChangeKind::UNCHANGED.code(), 1);
    assert_eq!(RoomMetadataNameChangeKind::SET.code(), 2);
    assert_eq!(RoomMetadataAvatarChangeKind::UNCHANGED.code(), 1);
    assert_eq!(RoomMetadataAvatarChangeKind::REMOVE.code(), 2);
    assert_eq!(RoomMetadataAvatarChangeKind::SET.code(), 3);
    assert_eq!(RoomAvatarMediaType::PNG.code(), 1);
    assert_eq!(RoomAvatarMediaType::JPEG.code(), 2);
    assert_eq!(RoomAvatarMediaType::WEBP.code(), 3);
}

#[test]
fn room_metadata_canonical_vectors_are_frozen() {
    assert_eq!(
        hex(&encode_canonical_body(&avatar()).unwrap()),
        AVATAR_REF_HEX
    );
    assert_eq!(
        hex(&encode_canonical_body(&action()).unwrap()),
        METADATA_ACTION_HEX
    );
}

#[test]
fn room_branding_derivations_are_domain_separated_and_stable() {
    let bytes = b"validated-room-avatar";
    assert_eq!(
        derive_room_branding_id(bytes).into_bytes(),
        [
            149, 243, 231, 154, 31, 43, 105, 126, 70, 183, 49, 164, 149, 129, 254, 47, 3, 75, 153,
            47, 195, 125, 250, 9, 208, 0, 27, 178, 91, 126, 231, 162,
        ]
    );
    assert_eq!(
        derive_room_branding_blob_hash(bytes).into_bytes(),
        [
            8, 160, 187, 179, 210, 69, 28, 113, 181, 224, 33, 178, 201, 18, 127, 111, 46, 0, 16,
            113, 180, 68, 39, 168, 203, 248, 74, 73, 180, 250, 195, 255,
        ]
    );
    assert_eq!(
        derive_room_branding_id(bytes),
        RoomBrandingId::from_bytes(blake3::derive_key("hub.room-branding-id.v1", bytes))
    );
    assert_eq!(
        derive_room_branding_blob_hash(bytes),
        RoomBrandingBlobHash::from_bytes(*blake3::hash(bytes).as_bytes())
    );
    assert_ne!(
        derive_room_branding_id(bytes).as_bytes(),
        derive_room_branding_blob_hash(bytes).as_bytes()
    );
}

#[test]
fn metadata_code_registries_and_trailing_fields_fail_closed() {
    let mut encoded = encode_canonical_body(&action()).unwrap();
    encoded[1] = 2;
    assert!(decode_canonical_body::<RoomMetadataAction>(&encoded).is_err());

    let compact = RoomMetadataAction {
        version: WireVersion::new(),
        action_kind: RoomMetadataActionKind::UPDATED,
        metadata_parent: None,
        display_name_kind: RoomMetadataNameChangeKind::UNCHANGED,
        display_name: None,
        avatar_kind: RoomMetadataAvatarChangeKind::REMOVE,
        avatar: None,
    };
    let encoded = encode_canonical_body(&compact).unwrap();
    let mut unknown_name = encoded.clone();
    unknown_name[3] = 3;
    assert!(decode_canonical_body::<RoomMetadataAction>(&unknown_name).is_err());
    let mut unknown_avatar = encoded;
    unknown_avatar[5] = 4;
    assert!(decode_canonical_body::<RoomMetadataAction>(&unknown_avatar).is_err());

    let mut unknown_media = encode_canonical_body(&avatar()).unwrap();
    unknown_media[68] = 4;
    assert!(decode_canonical_body::<RoomAvatarContentRef>(&unknown_media).is_err());

    let mut trailing = encode_canonical_body(&action()).unwrap();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomMetadataAction>(&trailing).is_err());
}

#[test]
fn room_metadata_changes_are_exact_and_nonempty() {
    let mut value = action();
    value.display_name_kind = RoomMetadataNameChangeKind::UNCHANGED;
    value.display_name = None;
    value.avatar_kind = RoomMetadataAvatarChangeKind::UNCHANGED;
    value.avatar = None;
    assert_eq!(
        value.validate_shape(),
        Err(RoomMetadataShapeError::EmptyChange)
    );

    let mut value = action();
    value.display_name = None;
    assert_eq!(
        value.validate_shape(),
        Err(RoomMetadataShapeError::InvalidDisplayNameChange)
    );

    let mut value = action();
    value.avatar_kind = RoomMetadataAvatarChangeKind::REMOVE;
    assert_eq!(
        value.validate_shape(),
        Err(RoomMetadataShapeError::InvalidAvatarChange)
    );

    let mut value = action();
    value.display_name = Some(BoundedString::new(" bad ".to_owned()).unwrap());
    assert_eq!(
        value.validate_shape(),
        Err(RoomMetadataShapeError::InvalidDisplayName)
    );
}

#[test]
fn room_avatar_reference_enforces_identity_size_and_dimensions() {
    let mut reference = avatar();
    reference.branding_id = RoomBrandingId::from_bytes([0; 32]);
    assert_eq!(
        reference.validate_shape(),
        Err(RoomMetadataShapeError::ZeroBrandingId)
    );

    let mut reference = avatar();
    reference.blob_hash = RoomBrandingBlobHash::from_bytes([0; 32]);
    assert_eq!(
        reference.validate_shape(),
        Err(RoomMetadataShapeError::ZeroBlobHash)
    );

    let mut reference = avatar();
    reference.encoded_bytes = 0;
    assert_eq!(
        reference.validate_shape(),
        Err(RoomMetadataShapeError::InvalidAvatarSize)
    );

    let mut reference = avatar();
    reference.encoded_bytes = u32::try_from(ROOM_AVATAR_ENCODED_BYTES).unwrap() + 1;
    assert_eq!(
        reference.validate_shape(),
        Err(RoomMetadataShapeError::InvalidAvatarSize)
    );

    let mut reference = avatar();
    reference.pixel_width = 0;
    assert_eq!(
        reference.validate_shape(),
        Err(RoomMetadataShapeError::InvalidAvatarDimensions)
    );

    let mut reference = avatar();
    reference.pixel_width = ROOM_AVATAR_MAX_DIMENSION + 1;
    assert_eq!(
        reference.validate_shape(),
        Err(RoomMetadataShapeError::InvalidAvatarDimensions)
    );

    let mut reference = avatar();
    reference.encoded_bytes = u32::try_from(ROOM_AVATAR_ENCODED_BYTES).unwrap();
    reference.pixel_width = ROOM_AVATAR_MAX_DIMENSION;
    reference.pixel_height = ROOM_AVATAR_MAX_DIMENSION;
    assert_eq!(
        u32::from(reference.pixel_width) * u32::from(reference.pixel_height),
        ROOM_AVATAR_MAX_PIXELS
    );
    assert!(reference.validate_shape().is_ok());
    assert_eq!(ROOM_AVATAR_DECODED_ALLOC_BYTES, 8 * 1_024 * 1_024);
}

#[test]
fn room_metadata_parent_rejects_zero() {
    let mut value = action();
    value.metadata_parent = Some(RoomOperationId::from_bytes([0; 32]));
    assert_eq!(
        value.validate_shape(),
        Err(RoomMetadataShapeError::ZeroMetadataParent)
    );
}

#[test]
fn metadata_operation_decode_requires_exact_kind_and_integrity() {
    let action = action();
    let signed = operation(RoomOperationKind::METADATA, &action);
    assert_eq!(decode_room_metadata_action(&signed).unwrap(), action);

    let wrong_kind = operation(RoomOperationKind::CHANNEL, &action);
    assert_eq!(
        decode_room_metadata_action(&wrong_kind),
        Err(RoomMetadataShapeError::WrongOperationKind)
    );

    let mut tampered = operation(RoomOperationKind::METADATA, &action);
    tampered.unsigned.id_body.created_at_ms += 1;
    assert_eq!(
        decode_room_metadata_action(&tampered),
        Err(RoomMetadataShapeError::InvalidOperation)
    );
}

#[test]
fn room_metadata_canonical_input_is_bounded() {
    assert!(encode_canonical_body(&action()).unwrap().len() <= ROOM_METADATA_ACTION_BYTES);
    assert!(matches!(
        decode_canonical_body::<RoomMetadataAction>(&vec![0; ROOM_METADATA_ACTION_BYTES + 1]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}

fn action() -> RoomMetadataAction {
    RoomMetadataAction {
        version: WireVersion::new(),
        action_kind: RoomMetadataActionKind::UPDATED,
        metadata_parent: Some(RoomOperationId::from_bytes([3; 32])),
        display_name_kind: RoomMetadataNameChangeKind::SET,
        display_name: Some(BoundedString::new("Cave Crew".to_owned()).unwrap()),
        avatar_kind: RoomMetadataAvatarChangeKind::SET,
        avatar: Some(avatar()),
    }
}

fn avatar() -> RoomAvatarContentRef {
    RoomAvatarContentRef {
        version: WireVersion::new(),
        branding_id: RoomBrandingId::from_bytes([4; 32]),
        blob_hash: RoomBrandingBlobHash::from_bytes([5; 32]),
        encoded_bytes: 64 * 1_024,
        media_type: RoomAvatarMediaType::PNG,
        pixel_width: 512,
        pixel_height: 512,
    }
}

fn operation(
    operation_kind: RoomOperationKind,
    action: &RoomMetadataAction,
) -> SignedRoomOperation {
    let id_body = RoomOperationIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        author_account_id: AccountId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([3; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([4; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        authority: RoomAuthorityReference {
            epoch: 0,
            governance_operation_id: None,
        },
        created_at_ms: 1,
        operation_kind,
        operation_body: BoundedBytes::new(encode_canonical_body(action).unwrap()).unwrap(),
    };
    SignedRoomOperation {
        version: WireVersion::new(),
        unsigned: RoomOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_operation_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([6; 64]),
    }
}

fn assert_round_trip<T>(value: &T)
where
    T: CanonicalBody + PartialEq + std::fmt::Debug,
{
    let encoded = encode_canonical_body(value).unwrap();
    assert_eq!(decode_canonical_body::<T>(&encoded).unwrap(), *value);
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}
