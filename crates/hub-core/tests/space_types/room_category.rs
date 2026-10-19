use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::RoomId,
    room_category::{RoomCategoryIdBody, RoomCategoryShapeError, derive_room_category_id},
    wire::WireVersion,
};

#[test]
fn category_identity_has_stable_canonical_vector() {
    let body = RoomCategoryIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([0x11; 32]),
        nonce: [0x22; 32],
    };
    let encoded = encode_canonical_body(&body).unwrap();

    assert_eq!(
        decode_canonical_body::<RoomCategoryIdBody>(&encoded).unwrap(),
        body
    );
    assert_eq!(
        hex(&encoded),
        "0111111111111111111111111111111111111111111111111111111111111111112222222222222222222222222222222222222222222222222222222222222222"
    );
    assert_eq!(
        hex(derive_room_category_id(&body).unwrap().as_bytes()),
        "3e68dff6ef18edcd8ae9c3f0e193809e45a70c176dd48a6132caca993a6ebf4d"
    );
}

#[test]
fn category_identity_rejects_zero_scope_and_nonce() {
    let valid = RoomCategoryIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([0x11; 32]),
        nonce: [0x22; 32],
    };
    assert_eq!(
        RoomCategoryIdBody {
            room_id: RoomId::from_bytes([0; 32]),
            ..valid
        }
        .validate_shape(),
        Err(RoomCategoryShapeError::ZeroRoomId)
    );
    assert_eq!(
        RoomCategoryIdBody {
            nonce: [0; 32],
            ..valid
        }
        .validate_shape(),
        Err(RoomCategoryShapeError::ZeroNonce)
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
