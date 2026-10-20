#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use ed25519_dalek::{Signer, SigningKey};
use hub_core::{
    codec::decode_canonical_body,
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomOperationId},
    room_target_join::{RoomTargetJoinRequestUnsigned, derive_room_target_join_request_digest},
    wire::Ed25519Signature,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_room_target_join_request_signature,
};

struct FixedEntropy(u8);
impl EntropySource for FixedEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}
fn device(seed: u8, generation: u32) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(generation, &mut FixedEntropy(seed)).unwrap()
}
fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/room-target-join-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
fn basic() -> RoomTargetJoinRequestUnsigned {
    decode_canonical_body(&vector("basic.unsigned")).unwrap()
}

#[test]
fn target_join_signatures_match_independent_basic_and_maximum_vectors() {
    for label in ["basic", "maximum"] {
        let unsigned: RoomTargetJoinRequestUnsigned =
            decode_canonical_body(&vector(&format!("{label}.unsigned"))).unwrap();
        let key = device(5, unsigned.requester_device_generation);
        let signed = key.sign_room_target_join_request(unsigned.clone()).unwrap();
        assert_eq!(
            encode_canonical_body(&signed).unwrap(),
            vector(&format!("{label}.signed"))
        );
        assert_eq!(
            signed.device_signature.as_bytes().as_slice(),
            vector(&format!("{label}.signature"))
        );
        assert_eq!(
            signature_preimage(
                SignatureDomain::RoomTargetJoinRequest,
                &encode_canonical_body(&unsigned).unwrap()
            )
            .unwrap(),
            vector(&format!("{label}.transcript"))
        );
        assert_eq!(
            derive_room_target_join_request_digest(&unsigned)
                .unwrap()
                .as_bytes()
                .as_slice(),
            vector(&format!("{label}.digest"))
        );
        verify_room_target_join_request_signature(key.signing_key().public_key(), &signed).unwrap();
    }
}

#[test]
fn target_join_signatures_bind_every_context_and_domain_without_authority_claims() {
    let key = device(5, 1);
    let original = key.sign_room_target_join_request(basic()).unwrap();
    let mut mutations = Vec::new();
    macro_rules! mutate {
        ($field:ident,$value:expr) => {{
            let mut value = original.clone();
            value.unsigned.$field = $value;
            mutations.push(value);
        }};
    }
    mutate!(room_id, RoomId::from_bytes([9; 32]));
    mutate!(invite_operation_id, RoomOperationId::from_bytes([9; 32]));
    mutate!(requester_account_id, AccountId::from_bytes([9; 32]));
    mutate!(requester_device_id, DeviceId::from_bytes([9; 32]));
    mutate!(requester_device_generation, 2);
    mutate!(requester_manifest_id, ManifestId::from_bytes([9; 32]));
    mutate!(request_nonce, [9; 32]);
    mutate!(requested_at_ms, 1001);
    for mutation in mutations {
        assert!(matches!(
            verify_room_target_join_request_signature(key.signing_key().public_key(), &mutation),
            Err(CryptoError::InvalidSignature)
        ));
    }
    assert!(
        verify_room_target_join_request_signature(
            device(6, 1).signing_key().public_key(),
            &original
        )
        .is_err()
    );
    for domain in [
        SignatureDomain::RoomJoinLinkRequest,
        SignatureDomain::RoomJoinLinkPossession,
        SignatureDomain::RoomScopedOperation,
    ] {
        let bytes = signature_preimage(domain, &encode_canonical_body(&original.unsigned).unwrap())
            .unwrap();
        let mut replay = original.clone();
        replay.device_signature =
            Ed25519Signature::from_bytes(SigningKey::from_bytes(&[5; 32]).sign(&bytes).to_bytes());
        assert!(matches!(
            verify_room_target_join_request_signature(key.signing_key().public_key(), &replay),
            Err(CryptoError::InvalidSignature)
        ));
    }
    assert!(matches!(
        device(6, 1).sign_room_target_join_request(basic()),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    assert!(matches!(
        device(5, 2).sign_room_target_join_request(basic()),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    let mut invalid = original.clone();
    invalid.unsigned.request_nonce = [0; 32];
    assert!(matches!(
        verify_room_target_join_request_signature(key.signing_key().public_key(), &invalid),
        Err(CryptoError::InvalidProtocolBody)
    ));
    assert!(matches!(
        key.sign_room_target_join_request(invalid.unsigned),
        Err(CryptoError::InvalidProtocolBody)
    ));
    // A valid signature is unaffected by the verifier's wall clock: intake is separate.
    assert!(original.unsigned.validate_intake_time(u64::MAX).is_err());
    verify_room_target_join_request_signature(key.signing_key().public_key(), &original).unwrap();
}
