//! Live/offline request identity and the separately bounded live admission region.
use super::*;
use crate::{
    codec::{CanonicalBytes, WireBody},
    friend::{FriendRequestBody, FriendRequestBodyExtensions},
    limits::{FRIEND_DECISION_BODY_BYTES, FRIEND_REQUEST_BODY_BYTES},
    message::MessageType,
    request_work::RequestWork,
};

#[test]
fn live_request_preserves_exact_signed_node_and_work_is_nineteen_bytes() {
    let request = request();
    let node = derive_relationship_mailbox_request_id(&request).unwrap();
    let body = FriendRequestBody {
        request: CanonicalBytes::from_value(&request).unwrap(),
        ext: FriendRequestBodyExtensions {
            work: Some(RequestWork { nonce: [0x55; 16] }),
            ..Default::default()
        },
    };
    assert_eq!(body.ext.encoded_len(), 19);
    let bytes = encode_canonical_body(&body).unwrap();
    assert!(bytes.ends_with(&[vec![18, 2, 16], vec![0x55; 16]].concat()));
    let decoded = decode_canonical_body::<FriendRequestBody>(&bytes).unwrap();
    assert_eq!(
        decoded.request.as_bytes(),
        encode_canonical_body(&request).unwrap()
    );
    assert_eq!(
        derive_relationship_mailbox_request_id(&decoded.request.decode().unwrap()).unwrap(),
        node
    );
    assert_eq!(FriendRequestBody::MESSAGE_TYPE, MessageType::FriendRequest);
    assert_eq!(FRIEND_REQUEST_BODY_BYTES, 3738);
    assert_eq!(FRIEND_DECISION_BODY_BYTES, 524_288);
}

#[test]
fn live_region_retains_future_even_fields_and_critical_is_unknown() {
    let mut body = FriendRequestBody {
        request: CanonicalBytes::from_value(&maximum::request()).unwrap(),
        ext: FriendRequestBodyExtensions::default(),
    };
    body.ext.unknown.push(4, vec![7; 61]);
    assert_eq!(body.ext.encoded_len(), 64);
    let bytes = encode_canonical_body(&body).unwrap();
    assert!(bytes.len() > 3600 && bytes.len() <= 3738);
    assert_eq!(
        encode_canonical_body(&decode_canonical_body::<FriendRequestBody>(&bytes).unwrap())
            .unwrap(),
        bytes
    );
    body.ext = FriendRequestBodyExtensions::default();
    body.ext.unknown.push(3, vec![1]);
    assert!(matches!(
        decode_canonical_body::<FriendRequestBody>(&postcard::to_allocvec(&body).unwrap()),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    assert!(decode_canonical_body::<FriendRequestBody>(&vec![0; 3705]).is_err());
}
