#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    friend_request_attempt::{FriendRequestAttemptBody, derive_friend_request_attempt_id},
    ids::{AccountId, DeviceId, RelationshipEpochId},
    limits::FRIEND_REQUEST_ATTEMPT_BODY_BYTES,
    wire::WireVersion,
};

fn fixture(sequence: u64) -> FriendRequestAttemptBody {
    FriendRequestAttemptBody {
        ext: Default::default(),
        version: WireVersion::new(),
        sender_account_id: AccountId::from_bytes([1; 32]),
        recipient_account_id: AccountId::from_bytes([2; 32]),
        relationship_epoch: RelationshipEpochId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([4; 32]),
        device_attempt_sequence: sequence,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn attempt_bytes_and_identifiers_match_independent_vectors() {
    // Manually concatenated version/selectors and unsigned LEB128 sequence.
    // Hashes independently produced with Python 3.13 / blake3-py 1.0.9,
    // derive_key_context="hub.friend-request-attempt-id.v1".
    const PREFIX: &str = concat!(
        "01",
        "0101010101010101010101010101010101010101010101010101010101010101",
        "0202020202020202020202020202020202020202020202020202020202020202",
        "0303030303030303030303030303030303030303030303030303030303030303",
        "0404040404040404040404040404040404040404040404040404040404040404"
    );
    for (sequence, suffix, length, expected_id) in [
        (
            1,
            "01",
            130,
            "586e42610c2ebc600ff1bdfdfbb9edf8e665ac82324d4652790c3775606ad605",
        ),
        (
            300,
            "ac02",
            131,
            "18521d0e5d04e9cd7ebf6b3398c1f28f365b6c3f1e880443f601652521453383",
        ),
        (
            u64::MAX,
            "ffffffffffffffffff01",
            139,
            "de63cf09585cc6e2fe4e99013a63133fccb5c6124ddd59cffa43ade9ef22e208",
        ),
    ] {
        let body = fixture(sequence);
        let encoded = encode_canonical_body(&body).unwrap();
        assert_eq!(encoded.len(), length);
        assert_eq!(hex(&encoded), format!("{PREFIX}{suffix}"));
        assert_eq!(
            hex(derive_friend_request_attempt_id(&body).unwrap().as_bytes()),
            expected_id
        );
        let replay = decode_canonical_body::<FriendRequestAttemptBody>(&encoded).unwrap();
        assert_eq!(replay, body);
        assert_eq!(
            derive_friend_request_attempt_id(&body).unwrap(),
            derive_friend_request_attempt_id(&replay).unwrap()
        );
    }
    assert_eq!(
        FRIEND_REQUEST_ATTEMPT_BODY_BYTES,
        139 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
}

#[test]
fn attempt_identity_binds_every_tuple_component_and_separates_devices() {
    let base = fixture(300);
    let mut ids = std::collections::BTreeSet::new();
    ids.insert(derive_friend_request_attempt_id(&base).unwrap());
    for field in 0..5 {
        let mut changed = base.clone();
        match field {
            0 => changed.sender_account_id = AccountId::from_bytes([9; 32]),
            1 => changed.recipient_account_id = AccountId::from_bytes([9; 32]),
            2 => changed.relationship_epoch = RelationshipEpochId::from_bytes([9; 32]),
            3 => changed.author_device_id = DeviceId::from_bytes([9; 32]),
            _ => changed.device_attempt_sequence += 1,
        }
        assert!(ids.insert(derive_friend_request_attempt_id(&changed).unwrap()));
    }
    let mut reverse = base;
    std::mem::swap(
        &mut reverse.sender_account_id,
        &mut reverse.recipient_account_id,
    );
    assert!(ids.insert(derive_friend_request_attempt_id(&reverse).unwrap()));
    assert_eq!(ids.len(), 7);
}

#[test]
fn attempt_rejects_zero_selectors_and_sequence_before_hashing_or_decoding() {
    for field in 0..5 {
        let mut invalid = fixture(1);
        match field {
            0 => invalid.sender_account_id = AccountId::from_bytes([0; 32]),
            1 => invalid.recipient_account_id = AccountId::from_bytes([0; 32]),
            2 => invalid.relationship_epoch = RelationshipEpochId::from_bytes([0; 32]),
            3 => invalid.author_device_id = DeviceId::from_bytes([0; 32]),
            _ => invalid.device_attempt_sequence = 0,
        }
        assert!(derive_friend_request_attempt_id(&invalid).is_err());
        let bytes = postcard::to_allocvec(&invalid).unwrap();
        assert!(decode_canonical_body::<FriendRequestAttemptBody>(&bytes).is_err());
    }
}

#[test]
fn attempt_decoder_rejects_unknown_version_noncanonical_and_oversized_bytes() {
    let encoded = encode_canonical_body(&fixture(1)).unwrap();
    let mut future = encoded.clone();
    future[0] = 2;
    assert!(decode_canonical_body::<FriendRequestAttemptBody>(&future).is_err());
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert!(matches!(
        decode_canonical_body::<FriendRequestAttemptBody>(&trailing),
        Err(CanonicalWireError::NonCanonical)
    ));
    trailing.push(0);
    assert!(matches!(
        decode_canonical_body::<FriendRequestAttemptBody>(&trailing),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    let mut overlong_version = vec![0x81, 0];
    overlong_version.extend_from_slice(&encoded[1..]);
    let mut overlong_sequence = encoded[..encoded.len() - 1].to_vec();
    overlong_sequence.extend_from_slice(&[0x81, 0]);
    for bytes in [overlong_version, overlong_sequence] {
        assert!(matches!(
            decode_canonical_body::<FriendRequestAttemptBody>(&bytes),
            Err(CanonicalWireError::NonCanonical)
        ));
    }
    assert!(matches!(
        decode_canonical_body::<FriendRequestAttemptBody>(
            &[0; FRIEND_REQUEST_ATTEMPT_BODY_BYTES + 1]
        ),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    assert!(
        decode_canonical_body::<FriendRequestAttemptBody>(&encoded[..encoded.len() - 1]).is_err()
    );
    assert!(decode_canonical_body::<FriendRequestAttemptBody>(&[]).is_err());
}
