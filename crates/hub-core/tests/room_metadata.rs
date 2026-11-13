use hub_core::{
    codec::{
        CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    ids::{RoomBrandingBlobHash, RoomBrandingId},
    limits::{
        ROOM_AVATAR_DECODED_ALLOC_BYTES, ROOM_AVATAR_ENCODED_BYTES, ROOM_AVATAR_MAX_DIMENSION,
        ROOM_AVATAR_MAX_PIXELS, ROOM_METADATA_ACTION_BYTES,
    },
    room_metadata::{
        RoomAvatarContentRef, RoomAvatarMediaType, RoomMetadataShapeError,
        derive_room_branding_blob_hash, derive_room_branding_id,
    },
    wire::WireVersion,
};

const AVATAR_REF_HEX: &str = "01040404040404040404040404040404040404040404040404040404040404040405050505050505050505050505050505050505050505050505050505050505058080040180048004";

#[test]
fn room_metadata_canonical_vectors_are_frozen() {
    assert_eq!(
        hex(&encode_canonical_body(&avatar()).unwrap()),
        AVATAR_REF_HEX
    );
    assert_round_trip(&avatar());
    assert_eq!(RoomAvatarMediaType::PNG.code(), 1);
    assert_eq!(RoomAvatarMediaType::JPEG.code(), 2);
    assert_eq!(RoomAvatarMediaType::WEBP.code(), 3);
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
fn a_newer_media_type_is_unknown_and_trailing_fields_fail_closed() {
    let mut unknown_media = encode_canonical_body(&avatar()).unwrap();
    unknown_media[68] = 4;
    assert!(matches!(
        decode_canonical_body::<RoomAvatarContentRef>(&unknown_media),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(4)))
    ));
    let mut newer = avatar();
    newer.media_type = RoomAvatarMediaType::from_code(4).unwrap();
    assert_eq!(
        newer.validate_shape(),
        Err(RoomMetadataShapeError::UnknownAvatarMediaType(4))
    );

    let mut trailing = encode_canonical_body(&avatar()).unwrap();
    trailing.push(0);
    assert!(decode_canonical_body::<RoomAvatarContentRef>(&trailing).is_err());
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
fn room_metadata_canonical_input_is_bounded() {
    assert!(encode_canonical_body(&avatar()).unwrap().len() <= ROOM_METADATA_ACTION_BYTES);
    assert!(matches!(
        decode_canonical_body::<RoomAvatarContentRef>(&vec![0; ROOM_METADATA_ACTION_BYTES + 1]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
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
