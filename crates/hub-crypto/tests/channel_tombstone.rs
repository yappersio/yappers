use hub_core::{
    channel_tombstone::decode_scoped_channel_tombstone,
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    room_scoped_operation::{SignedRoomScopedOperation, derive_room_scoped_operation_id},
    wire::Ed25519PublicKey,
};
use hub_crypto::{CryptoError, verify_room_scoped_operation_signature};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/channel-tombstone-signature-vectors.txt")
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

#[test]
fn moderator_tombstone_signature_matches_independent_openssl_vector() {
    let mut operation: SignedRoomScopedOperation =
        decode_canonical_body(&vector("signed")).unwrap();
    let public_key = Ed25519PublicKey::from_bytes(vector("public_key").try_into().unwrap());
    assert_eq!(
        signature_preimage(
            SignatureDomain::RoomScopedOperation,
            &encode_canonical_body(&operation.unsigned).unwrap()
        )
        .unwrap(),
        vector("preimage")
    );
    verify_room_scoped_operation_signature(public_key, &operation).unwrap();
    let tombstone = decode_scoped_channel_tombstone(&operation).unwrap();
    assert_ne!(
        tombstone.message.author_account_id,
        operation.unsigned.id_body.author_account_id
    );
    // A valid shape and supplied-key signature still do not prove moderator authority.
    operation.unsigned.id_body.created_at_ms += 1;
    operation.unsigned.operation_id =
        derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();
    decode_scoped_channel_tombstone(&operation).unwrap();
    assert!(matches!(
        verify_room_scoped_operation_signature(public_key, &operation),
        Err(CryptoError::InvalidSignature)
    ));
}
