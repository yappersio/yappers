#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body},
    friend_request_attempt::{FriendRequestAttemptBody, derive_friend_request_attempt_id},
    friend_request_control::*,
    ids::{AccountId, DeviceId, FriendRequestAttemptId, ManifestId, RelationshipEpochId},
    limits::{
        FRIEND_REQUEST_CONTROL_SIGNED_BYTES, FRIEND_REQUEST_CONTROL_UNSIGNED_BYTES,
        FRIEND_REQUEST_REJECTION_COOLDOWN_MS,
    },
    wire::{Ed25519Signature, WireVersion},
};

fn vector(name: &str) -> Vec<u8> {
    let value = include_str!("support/friend_request_control_vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
        .collect()
}

fn target() -> FriendRequestTarget {
    let attempt = FriendRequestAttemptBody {
        ext: Default::default(),
        version: WireVersion::new(),
        sender_account_id: AccountId::from_bytes([1; 32]),
        recipient_account_id: AccountId::from_bytes([2; 32]),
        relationship_epoch: RelationshipEpochId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        device_attempt_sequence: 300,
    };
    FriendRequestTarget {
        attempt_id: derive_friend_request_attempt_id(&attempt).unwrap(),
        attempt,
    }
}

fn request() -> FriendRequestUnsigned {
    FriendRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        target: target(),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([6; 32]),
    }
}
fn rejection() -> FriendRejectionUnsigned {
    FriendRejectionUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        target: target(),
        author: author(2),
        recipient_time_ms: 1000,
        retry_after_ms: 86_401_000,
    }
}
fn author(account: u8) -> FriendRequestDecisionAuthor {
    FriendRequestDecisionAuthor {
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([5; 32]),
        device_generation: 1,
        manifest_id: ManifestId::from_bytes([6; 32]),
    }
}
fn cancellation() -> FriendCancellationUnsigned {
    FriendCancellationUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        target: target(),
        author: author(1),
    }
}

#[test]
fn friendship_control_unsigned_matches_independently_assembled_vectors() {
    assert_eq!(
        encode_canonical_body(&target().attempt).unwrap(),
        vector("attempt")
    );
    assert_eq!(
        target().attempt_id.as_bytes().as_slice(),
        vector("attempt_id")
    );
    assert_eq!(
        encode_canonical_body(&request()).unwrap(),
        vector("request.unsigned")
    );
    assert_eq!(
        encode_canonical_body(&rejection()).unwrap(),
        vector("rejection.unsigned")
    );
    assert_eq!(
        encode_canonical_body(&cancellation()).unwrap(),
        vector("cancellation.unsigned")
    );
    assert_eq!(
        decode_canonical_body::<FriendRequestUnsigned>(&vector("request.unsigned")).unwrap(),
        request()
    );
    assert_eq!(
        decode_canonical_body::<FriendRejectionUnsigned>(&vector("rejection.unsigned")).unwrap(),
        rejection()
    );
    assert_eq!(
        decode_canonical_body::<FriendCancellationUnsigned>(&vector("cancellation.unsigned"))
            .unwrap(),
        cancellation()
    );
}

#[test]
fn friendship_control_rejects_mismatched_target_and_each_tuple_substitution() {
    for field in 0..6 {
        let mut changed = target();
        match field {
            0 => changed.attempt_id = FriendRequestAttemptId::from_bytes([9; 32]),
            1 => changed.attempt.sender_account_id = AccountId::from_bytes([9; 32]),
            2 => changed.attempt.recipient_account_id = AccountId::from_bytes([9; 32]),
            3 => changed.attempt.relationship_epoch = RelationshipEpochId::from_bytes([9; 32]),
            4 => changed.attempt.author_device_id = DeviceId::from_bytes([9; 32]),
            _ => changed.attempt.device_attempt_sequence += 1,
        }
        assert!(changed.validate_shape().is_err());
        let bytes = postcard::to_allocvec(&FriendRequestUnsigned {
            target: changed.clone(),
            ..request()
        })
        .unwrap();
        assert!(decode_canonical_body::<FriendRequestUnsigned>(&bytes).is_err());
        assert!(
            encode_canonical_body(&FriendRejectionUnsigned {
                target: changed.clone(),
                ..rejection()
            })
            .is_err()
        );
        assert!(
            encode_canonical_body(&FriendCancellationUnsigned {
                target: changed,
                ..cancellation()
            })
            .is_err()
        );
    }
}

#[test]
fn friendship_decisions_require_correct_role_and_nonzero_authority_selectors() {
    assert!(
        encode_canonical_body(&FriendRejectionUnsigned {
            author: author(1),
            ..rejection()
        })
        .is_err()
    );
    assert!(
        encode_canonical_body(&FriendCancellationUnsigned {
            author: author(2),
            ..cancellation()
        })
        .is_err()
    );
    for field in 0..3 {
        let mut reject = rejection();
        let mut cancel = cancellation();
        for value in [&mut reject.author, &mut cancel.author] {
            match field {
                0 => value.device_id = DeviceId::from_bytes([0; 32]),
                1 => value.device_generation = 0,
                _ => value.manifest_id = ManifestId::from_bytes([0; 32]),
            }
        }
        assert!(encode_canonical_body(&reject).is_err());
        assert!(encode_canonical_body(&cancel).is_err());
    }
    assert!(
        encode_canonical_body(&FriendRequestUnsigned {
            author_device_generation: 0,
            ..request()
        })
        .is_err()
    );
    assert!(
        encode_canonical_body(&FriendRequestUnsigned {
            author_manifest_id: ManifestId::from_bytes([0; 32]),
            ..request()
        })
        .is_err()
    );
}

#[test]
fn friendship_rejection_deadline_is_exact_and_overflow_fails() {
    assert_eq!(FRIEND_REQUEST_REJECTION_COOLDOWN_MS, 86_400_000);
    for time in [0, 1000, u64::MAX - 86_400_000] {
        let valid = FriendRejectionUnsigned {
            recipient_time_ms: time,
            retry_after_ms: time + 86_400_000,
            ..rejection()
        };
        assert!(encode_canonical_body(&valid).is_ok());
        assert!(
            encode_canonical_body(&FriendRejectionUnsigned {
                retry_after_ms: valid.retry_after_ms - 1,
                ..valid.clone()
            })
            .is_err()
        );
        if valid.retry_after_ms < u64::MAX {
            assert!(
                encode_canonical_body(&FriendRejectionUnsigned {
                    retry_after_ms: valid.retry_after_ms + 1,
                    ..valid.clone()
                })
                .is_err()
            );
        }
    }
    assert!(
        encode_canonical_body(&FriendRejectionUnsigned {
            recipient_time_ms: u64::MAX - 86_400_000 + 1,
            retry_after_ms: 0,
            ..rejection()
        })
        .is_err()
    );
}

fn reject_bad_encoding<T: CanonicalBody>(body: T) {
    let bytes = encode_canonical_body(&body).unwrap();
    let mut unknown = bytes.clone();
    unknown[0] = 2;
    assert!(decode_canonical_body::<T>(&unknown).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    if body.extensions().is_some_and(|region| region.is_empty()) {
        assert!(matches!(
            decode_canonical_body::<T>(&trailing),
            Err(CanonicalWireError::NonCanonical)
        ));
        trailing.push(0);
    }
    assert!(matches!(
        decode_canonical_body::<T>(&trailing),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    let mut overlong = vec![0x81, 0];
    overlong.extend_from_slice(&bytes[1..]);
    assert!(matches!(
        decode_canonical_body::<T>(&overlong),
        Err(CanonicalWireError::NonCanonical)
    ));
    assert!(matches!(
        decode_canonical_body::<T>(&vec![0; T::MAX_BODY_BYTES + 1]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}

#[test]
fn friendship_control_encoding_rejects_unknown_trailing_overlong_and_oversized() {
    reject_bad_encoding(request());
    reject_bad_encoding(rejection());
    reject_bad_encoding(cancellation());
    reject_bad_encoding(SignedFriendRequest {
        version: WireVersion::new(),
        unsigned: request(),
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    });
    reject_bad_encoding(SignedFriendRejection {
        version: WireVersion::new(),
        unsigned: rejection(),
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    });
    reject_bad_encoding(SignedFriendCancellation {
        version: WireVersion::new(),
        unsigned: cancellation(),
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    });
    let mut maximal = rejection();
    maximal.target.attempt.device_attempt_sequence = u64::MAX;
    maximal.target.attempt_id = derive_friend_request_attempt_id(&maximal.target.attempt).unwrap();
    maximal.author.device_generation = u32::MAX;
    maximal.recipient_time_ms = u64::MAX - 86_400_000;
    maximal.retry_after_ms = u64::MAX;
    assert_eq!(
        encode_canonical_body(&maximal).unwrap().len(),
        FRIEND_REQUEST_CONTROL_UNSIGNED_BYTES - 2 * hub_core::limits::SMALL_EXTENSION_BYTES + 1
    );
    let signed = SignedFriendRejection {
        version: WireVersion::new(),
        unsigned: maximal,
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    assert_eq!(
        encode_canonical_body(&signed).unwrap().len(),
        FRIEND_REQUEST_CONTROL_SIGNED_BYTES - 2 * hub_core::limits::SMALL_EXTENSION_BYTES + 1
    );
}
