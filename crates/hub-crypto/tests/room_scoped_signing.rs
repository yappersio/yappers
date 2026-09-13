use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId, ManifestId, RoomId, RoomOperationId},
    room_scope::derive_room_scope_id,
    room_scoped_operation::{
        RoomScopedGrantKind, RoomScopedGrantReference, RoomScopedOperationIdBody,
        RoomScopedOperationUnsigned, SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    wire::Ed25519Signature,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_room_scoped_operation_signature,
};

fn vector(name: &str) -> Vec<u8> {
    let value = include_str!("../../../testdata/wire-v1/room-scoped-operation-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
        .collect()
}

struct FixedEntropy(u8);
impl EntropySource for FixedEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

fn fixture() -> (DeviceKeyBundle, RoomScopedOperationUnsigned) {
    (
        DeviceKeyBundle::generate(1, &mut FixedEntropy(5)).unwrap(),
        decode_canonical_body(&vector("unsigned")).unwrap(),
    )
}

#[test]
fn scoped_signature_matches_independent_ed25519_and_transcript_vectors() {
    // Canonical bytes were assembled separately; Node/OpenSSL signed the fixed test seed.
    let (device, unsigned) = fixture();
    assert_eq!(
        device.signing_key().public_key().as_bytes().as_slice(),
        vector("public_key")
    );
    assert_eq!(
        signature_preimage(
            SignatureDomain::RoomScopedOperation,
            &encode_canonical_body(&unsigned).unwrap()
        )
        .unwrap(),
        vector("transcript")
    );
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    assert_eq!(
        signed.device_signature.as_bytes().as_slice(),
        vector("signature")
    );
    verify_room_scoped_operation_signature(device.signing_key().public_key(), &signed).unwrap();
    let encoded = encode_canonical_body(&signed).unwrap();
    assert_eq!(
        decode_canonical_body::<SignedRoomScopedOperation>(&encoded).unwrap(),
        signed
    );
}

#[test]
fn scoped_signature_rejects_legacy_domain_and_other_device_key() {
    let (device, unsigned) = fixture();
    let mut signed = device.sign_room_scoped_operation(unsigned).unwrap();
    let other = DeviceKeyBundle::generate(1, &mut FixedEntropy(6)).unwrap();
    assert_eq!(
        verify_room_scoped_operation_signature(other.signing_key().public_key(), &signed)
            .unwrap_err(),
        CryptoError::InvalidSignature
    );
    signed.device_signature =
        Ed25519Signature::from_bytes(vector("legacy_domain_signature").try_into().unwrap());
    assert_eq!(
        verify_room_scoped_operation_signature(device.signing_key().public_key(), &signed)
            .unwrap_err(),
        CryptoError::InvalidSignature
    );
}

#[test]
fn scoped_signature_binds_scope_account_manifest_grant_and_generation() {
    let (device, unsigned) = fixture();
    let signed = device.sign_room_scoped_operation(unsigned).unwrap();
    let changes: [fn(&mut RoomScopedOperationIdBody); 5] = [
        |body| body.author_account_id = AccountId::from_bytes([8; 32]),
        |body| body.author_manifest_id = ManifestId::from_bytes([8; 32]),
        |body| body.authority.space_proof.generation.frontier_commitment = [8; 32],
        |body| {
            body.authority.authorizing_grant = RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(RoomOperationId::from_bytes([8; 32])),
            }
        },
        |body| {
            body.scope.room_id = RoomId::from_bytes([8; 32]);
            body.authority.space_proof.scope.room_id = body.scope.room_id;
            body.authority.space_proof.generation.scope_id =
                derive_room_scope_id(&body.authority.space_proof.scope).unwrap();
        },
    ];
    for change in changes {
        let mut changed = signed.clone();
        change(&mut changed.unsigned.id_body);
        // A valid replacement identifier must not hide a changed signed context.
        changed.unsigned.operation_id =
            derive_room_scoped_operation_id(&changed.unsigned.id_body).unwrap();
        assert_eq!(
            verify_room_scoped_operation_signature(device.signing_key().public_key(), &changed)
                .unwrap_err(),
            CryptoError::InvalidSignature
        );
    }
}

#[test]
fn scoped_signer_rejects_wrong_device_or_generation() {
    let (device, unsigned) = fixture();
    for generation_mismatch in [false, true] {
        let mut changed = unsigned.clone();
        if generation_mismatch {
            changed.id_body.author_device_generation = 2;
        } else {
            changed.id_body.author_device_id = DeviceId::from_bytes([8; 32]);
        }
        changed.operation_id = derive_room_scoped_operation_id(&changed.id_body).unwrap();
        assert_eq!(
            device.sign_room_scoped_operation(changed).unwrap_err(),
            CryptoError::SigningIdentityMismatch
        );
    }
}
