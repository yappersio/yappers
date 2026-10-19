use hub_core::{
    codec::encode_canonical_body,
    ids::RoomId,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    wire::WireVersion,
};

#[test]
fn room_document_identifiers_have_stable_vectors() {
    let channel_id = derive_room_channel_id(&RoomChannelIdBody {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([0x11; 32]),
        nonce: [0x22; 32],
    })
    .unwrap();

    assert_eq!(
        hex(channel_id.as_bytes()),
        "9a8998c2f15d60ba714aa044b9f24aff5f1543d9de0966706eba5e47eba793b8"
    );
}

#[test]
fn room_document_selectors_fail_closed() {
    for invalid in [
        RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x33; 32]),
            nonce: [0; 32],
        },
        RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0; 32]),
            nonce: [0x22; 32],
        },
    ] {
        assert!(encode_canonical_body(&invalid).is_err());
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        write!(&mut output, "{byte:02x}").unwrap();
    }
    output
}
