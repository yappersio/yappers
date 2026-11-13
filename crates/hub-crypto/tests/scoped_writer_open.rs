use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    room_scoped_operation::{SignedRoomScopedOperation, derive_room_scoped_operation_id},
    room_scoped_writer::{decode_room_scoped_writer_opened, derive_room_scoped_segment_id},
    wire::Ed25519PublicKey,
};
use hub_crypto::{CryptoError, verify_room_scoped_operation_signature};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/scoped-writer-open-signature-vectors.txt")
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
fn scoped_writer_open_matches_independent_openssl_vector() {
    let mut operation: SignedRoomScopedOperation =
        decode_canonical_body(&vector("signed")).unwrap();
    let public_key = Ed25519PublicKey::from_bytes(vector("public_key").try_into().unwrap());

    assert_eq!(
        encode_canonical_body(&operation.unsigned).unwrap(),
        vector("unsigned")
    );
    assert_eq!(
        signature_preimage(
            SignatureDomain::RoomScopedOperation,
            &encode_canonical_body(&operation.unsigned).unwrap()
        )
        .unwrap(),
        vector("preimage")
    );
    verify_room_scoped_operation_signature(public_key, &operation).unwrap();

    let mut opened = decode_room_scoped_writer_opened(&operation).unwrap();
    assert_eq!(operation.unsigned.id_body.author_seq, 2);
    assert_eq!(opened.next_segment.segment_sequence, 1);
    assert_eq!(
        derive_room_scoped_segment_id(&opened.next_segment)
            .unwrap()
            .as_bytes()
            .as_slice(),
        vector("segment_id")
    );

    opened.next_segment.branch_nonce[0] ^= 1;
    operation.unsigned.id_body.operation_body =
        BoundedBytes::new(encode_canonical_body(&opened).unwrap()).unwrap();
    operation.unsigned.operation_id =
        derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();

    assert_eq!(
        decode_room_scoped_writer_opened(&operation).unwrap(),
        opened
    );
    assert!(matches!(
        verify_room_scoped_operation_signature(public_key, &operation),
        Err(CryptoError::InvalidSignature)
    ));
}

#[test]
#[ignore = "manual scoped-writer-open signature fixture regeneration"]
fn print_scoped_writer_open_signature_vectors() {
    use ed25519_dalek::Signer;
    use hub_core::{room_scoped_operation::RoomScopedOperationUnsigned, wire::Ed25519Signature};

    let unsigned: RoomScopedOperationUnsigned = decode_canonical_body(&vector_from(
        include_str!("../../../testdata/wire-v1/scoped-writer-open-vectors.txt"),
        "opened.unsigned",
    ))
    .unwrap();
    let signing = ed25519_dalek::SigningKey::from_bytes(&[5; 32]);
    let preimage = signature_preimage(
        SignatureDomain::RoomScopedOperation,
        &encode_canonical_body(&unsigned).unwrap(),
    )
    .unwrap();
    let signed = SignedRoomScopedOperation {
        version: hub_core::wire::WireVersion::new(),
        unsigned: unsigned.clone(),
        device_signature: Ed25519Signature::from_bytes(signing.sign(&preimage).to_bytes()),
    };
    let opened = decode_room_scoped_writer_opened(&signed).unwrap();
    let mut output = String::from("# Ed25519 signature over the scoped writer-open fixture.\n");
    for (name, bytes) in [
        ("public_key", signing.verifying_key().as_bytes().to_vec()),
        ("preimage", preimage),
        ("unsigned", encode_canonical_body(&unsigned).unwrap()),
        ("signed", encode_canonical_body(&signed).unwrap()),
        (
            "segment_id",
            derive_room_scoped_segment_id(&opened.next_segment)
                .unwrap()
                .as_bytes()
                .to_vec(),
        ),
    ] {
        output.push_str(name);
        output.push('=');
        output.push_str(&data_encoding::HEXLOWER.encode(&bytes));
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

fn vector_from(source: &str, name: &str) -> Vec<u8> {
    let hex = source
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
