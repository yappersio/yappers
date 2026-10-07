use hub_core::{
    ALPN_PROFILE_PHOTO,
    codec::{decode_canonical_body, decode_wire_frame, encode_canonical_body, encode_wire_frame},
    ids::{AccountId, ProfilePhotoHash},
    limits::max_body_bytes,
    message::MessageType,
    profile_avatar::ProfileAvatarBlobRef,
    profile_photo::{
        PROFILE_PHOTO_REQUEST_BODY_BYTES, PROFILE_PHOTO_RESPONSE_BODY_BYTES, ProfilePhotoRequest,
        ProfilePhotoResponse,
    },
    wire::WireVersion,
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/profile-photo-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

#[test]
fn photo_request_and_both_response_forms_match_frozen_body_and_frame_goldens() {
    let request = ProfilePhotoRequest {
        version: WireVersion::new(),
        owner_account: AccountId::from_bytes([0x11; 32]),
        requester_account: AccountId::from_bytes([0x22; 32]),
        photo: ProfileAvatarBlobRef {
            hash: ProfilePhotoHash::from_bytes([0x33; 32]),
            bytes: 65,
        },
        ext: Default::default(),
    };
    assert_eq!(
        encode_canonical_body(&request).unwrap(),
        vector("request_body")
    );
    assert_eq!(
        encode_wire_frame(&request).unwrap(),
        vector("request_frame")
    );
    assert_eq!(
        decode_wire_frame::<ProfilePhotoRequest>(&vector("request_frame")).unwrap(),
        request
    );
    for name in ["response_none", "response_some"] {
        let response: ProfilePhotoResponse =
            decode_canonical_body(&vector(&format!("{name}_body"))).unwrap();
        assert_eq!(
            encode_canonical_body(&response).unwrap(),
            vector(&format!("{name}_body"))
        );
        assert_eq!(
            encode_wire_frame(&response).unwrap(),
            vector(&format!("{name}_frame"))
        );
        assert_eq!(
            decode_wire_frame::<ProfilePhotoResponse>(&vector(&format!("{name}_frame"))).unwrap(),
            response
        );
        assert_eq!(response.photo.is_some(), name == "response_some");
    }
    assert_eq!(ALPN_PROFILE_PHOTO, b"/hub/profile-photo/1");
    assert_eq!(
        max_body_bytes(MessageType::ProfilePhotoRequest),
        PROFILE_PHOTO_REQUEST_BODY_BYTES
    );
    assert_eq!(
        max_body_bytes(MessageType::ProfilePhotoResponse),
        PROFILE_PHOTO_RESPONSE_BODY_BYTES
    );
    assert!(decode_wire_frame::<ProfilePhotoResponse>(&vector("request_frame")).is_err());
    assert!(decode_wire_frame::<ProfilePhotoRequest>(&vector("response_none_frame")).is_err());
}
