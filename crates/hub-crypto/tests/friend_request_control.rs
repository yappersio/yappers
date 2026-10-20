#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    codec::decode_canonical_body,
    domains::{SignatureDomain, signature_preimage},
    friend_request_attempt::derive_friend_request_attempt_id,
    friend_request_control::*,
    ids::{AccountId, DeviceId, ManifestId, RelationshipEpochId},
    wire::Ed25519Signature,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_friend_cancellation_signature, verify_friend_rejection_signature,
    verify_friend_request_signature,
};

fn vector(name: &str) -> Vec<u8> {
    let value = include_str!("../../hub-core/tests/support/friend_request_control_vectors.txt")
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
struct FixedEntropy(u8);
impl EntropySource for FixedEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}
fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut FixedEntropy(seed)).unwrap()
}

#[test]
fn friendship_control_signatures_match_independent_hubsig_and_ed25519_vectors() {
    let device = device(5);
    assert_eq!(
        device.signing_key().public_key().as_bytes().as_slice(),
        vector("public_key")
    );
    macro_rules! check {
        ($name:literal, $body:ty, $domain:ident, $sign:ident, $verify:ident) => {{
            let unsigned: $body =
                decode_canonical_body(&vector(concat!($name, ".unsigned"))).unwrap();
            assert_eq!(
                signature_preimage(
                    SignatureDomain::$domain,
                    &encode_canonical_body(&unsigned).unwrap()
                )
                .unwrap(),
                vector(concat!($name, ".transcript"))
            );
            let signed = device.$sign(unsigned).unwrap();
            assert_eq!(
                signed.device_signature.as_bytes().as_slice(),
                vector(concat!($name, ".signature"))
            );
            $verify(device.signing_key().public_key(), &signed).unwrap();
        }};
    }
    check!(
        "request",
        FriendRequestUnsigned,
        FriendRequest,
        sign_friend_request,
        verify_friend_request_signature
    );
    check!(
        "rejection",
        FriendRejectionUnsigned,
        FriendRejection,
        sign_friend_rejection,
        verify_friend_rejection_signature
    );
    check!(
        "cancellation",
        FriendCancellationUnsigned,
        FriendCancellation,
        sign_friend_cancellation,
        verify_friend_cancellation_signature
    );
}

#[test]
fn friendship_control_rejects_foreign_keys_and_cross_carrier_signature_domains() {
    let signer = device(5);
    let other = device(9);
    macro_rules! check {
        ($name:literal, $body:ty, $sign:ident, $verify:ident) => {{
            let unsigned: $body =
                decode_canonical_body(&vector(concat!($name, ".unsigned"))).unwrap();
            let mut signed = signer.$sign(unsigned).unwrap();
            assert_eq!(
                $verify(other.signing_key().public_key(), &signed),
                Err(CryptoError::InvalidSignature)
            );
            signed.device_signature = Ed25519Signature::from_bytes(
                vector(concat!($name, ".wrong_signature"))
                    .try_into()
                    .unwrap(),
            );
            assert_eq!(
                $verify(signer.signing_key().public_key(), &signed),
                Err(CryptoError::InvalidSignature)
            );
        }};
    }
    check!(
        "request",
        FriendRequestUnsigned,
        sign_friend_request,
        verify_friend_request_signature
    );
    check!(
        "rejection",
        FriendRejectionUnsigned,
        sign_friend_rejection,
        verify_friend_rejection_signature
    );
    check!(
        "cancellation",
        FriendCancellationUnsigned,
        sign_friend_cancellation,
        verify_friend_cancellation_signature
    );
}

#[test]
fn friendship_request_signature_binds_all_tuple_fields_after_identifier_recomputation() {
    let device = device(5);
    let unsigned: FriendRequestUnsigned =
        decode_canonical_body(&vector("request.unsigned")).unwrap();
    let signed = device.sign_friend_request(unsigned).unwrap();
    for field in 0..7 {
        let mut changed = signed.clone();
        let body = &mut changed.unsigned;
        match field {
            0 => body.target.attempt.sender_account_id = AccountId::from_bytes([9; 32]),
            1 => body.target.attempt.recipient_account_id = AccountId::from_bytes([9; 32]),
            2 => body.target.attempt.relationship_epoch = RelationshipEpochId::from_bytes([9; 32]),
            3 => body.target.attempt.author_device_id = DeviceId::from_bytes([9; 32]),
            4 => body.target.attempt.device_attempt_sequence += 1,
            5 => body.author_manifest_id = ManifestId::from_bytes([9; 32]),
            _ => body.author_device_generation += 1,
        }
        body.target.attempt_id = derive_friend_request_attempt_id(&body.target.attempt).unwrap();
        body.validate_shape().unwrap();
        assert_eq!(
            verify_friend_request_signature(device.signing_key().public_key(), &changed),
            Err(CryptoError::InvalidSignature)
        );
    }
}

#[test]
fn friendship_decision_signatures_bind_recipient_time_manifest_and_exact_target() {
    let device = device(5);
    let rejection: FriendRejectionUnsigned =
        decode_canonical_body(&vector("rejection.unsigned")).unwrap();
    let cancellation: FriendCancellationUnsigned =
        decode_canonical_body(&vector("cancellation.unsigned")).unwrap();
    let signed_reject = device.sign_friend_rejection(rejection).unwrap();
    let signed_cancel = device.sign_friend_cancellation(cancellation).unwrap();
    for timestamp in [false, true] {
        let mut changed = signed_reject.clone();
        if timestamp {
            changed.unsigned.recipient_time_ms += 1;
            changed.unsigned.retry_after_ms += 1;
        } else {
            changed.unsigned.author.manifest_id = ManifestId::from_bytes([9; 32]);
        }
        changed.unsigned.validate_shape().unwrap();
        assert_eq!(
            verify_friend_rejection_signature(device.signing_key().public_key(), &changed),
            Err(CryptoError::InvalidSignature)
        );
    }
    for manifest in [false, true] {
        let mut changed = signed_cancel.clone();
        if manifest {
            changed.unsigned.author.manifest_id = ManifestId::from_bytes([9; 32]);
        } else {
            changed.unsigned.target.attempt.device_attempt_sequence += 1;
            changed.unsigned.target.attempt_id =
                derive_friend_request_attempt_id(&changed.unsigned.target.attempt).unwrap();
        }
        changed.unsigned.validate_shape().unwrap();
        assert_eq!(
            verify_friend_cancellation_signature(device.signing_key().public_key(), &changed),
            Err(CryptoError::InvalidSignature)
        );
    }
}

#[test]
fn friendship_signers_reject_wrong_device_and_generation_for_each_carrier() {
    // Sender-account cancellation may use a sibling device. This verifies only
    // signing shape and the supplied key, not that its manifest authorizes it.
    let sibling = device(9);
    let mut sibling_cancel: FriendCancellationUnsigned =
        decode_canonical_body(&vector("cancellation.unsigned")).unwrap();
    assert_eq!(
        sibling_cancel.target.attempt.author_device_id,
        DeviceId::from_bytes([5; 32])
    );
    assert_eq!(
        sibling_cancel.author.account_id,
        AccountId::from_bytes([1; 32])
    );
    sibling_cancel.author.device_id = sibling.device_id();
    sibling_cancel.author.device_generation = sibling.generation();
    let signed = sibling.sign_friend_cancellation(sibling_cancel).unwrap();
    verify_friend_cancellation_signature(sibling.signing_key().public_key(), &signed).unwrap();
    let device = device(5);
    for generation in [false, true] {
        let mut request: FriendRequestUnsigned =
            decode_canonical_body(&vector("request.unsigned")).unwrap();
        let mut reject: FriendRejectionUnsigned =
            decode_canonical_body(&vector("rejection.unsigned")).unwrap();
        let mut cancel: FriendCancellationUnsigned =
            decode_canonical_body(&vector("cancellation.unsigned")).unwrap();
        if generation {
            request.author_device_generation = 2;
            reject.author.device_generation = 2;
            cancel.author.device_generation = 2;
        } else {
            request.target.attempt.author_device_id = DeviceId::from_bytes([9; 32]);
            request.target.attempt_id =
                derive_friend_request_attempt_id(&request.target.attempt).unwrap();
            reject.author.device_id = DeviceId::from_bytes([9; 32]);
            cancel.author.device_id = DeviceId::from_bytes([9; 32]);
        }
        assert!(matches!(
            device.sign_friend_request(request),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        assert!(matches!(
            device.sign_friend_rejection(reject),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        assert!(matches!(
            device.sign_friend_cancellation(cancel),
            Err(CryptoError::SigningIdentityMismatch)
        ));
    }
}
