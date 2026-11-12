#[path = "support/forward_region.rs"]
mod forward_region;
#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

#[test]
fn scoped_region_is_forwarded_and_committed_to_the_operation_id() {
    let id_body = public_body();
    forward_region::check!(
        RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
            id_body,
        },
        operation_id,
        derive_room_scoped_operation_id
    );
}

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    ids::{AccountId, DeviceId, ManifestId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{ROOM_OPERATION_BODY_BYTES, SIGNED_ROOM_OPERATION_BYTES},
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::*,
    wire::{Ed25519Signature, WireVersion},
};

fn vector(name: &str) -> &'static str {
    include_str!("../../../testdata/wire-v1/room-scoped-operation-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn proof(scope: RoomScopeIdBody) -> RoomScopeProofReference {
    RoomScopeProofReference {
        scope,
        generation: RoomScopeGenerationIdBody {
            version: WireVersion::new(),
            scope_id: derive_room_scope_id(&scope).unwrap(),
            frontier_commitment: [7; 32],
        },
    }
}

fn public_body() -> RoomScopedOperationIdBody {
    let scope = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope,
        author_account_id: AccountId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([5; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([3; 32]),
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(vec![]).unwrap(),
        authority: RoomScopedOperationAuthority {
            space_proof: proof(scope),
            channel_proof: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        },
        created_at_ms: 1_000,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(vec![0x44]).unwrap(),
    }
}

fn writer_body() -> RoomScopedOperationIdBody {
    let mut body = public_body();
    let channel = RoomScopeIdBody {
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        channel_id: Some(RoomChannelId::from_bytes([8; 32])),
        ..body.scope
    };
    body.scope = RoomScopeIdBody {
        kind: RoomScopeKind::WRITER_LANE,
        subject_account_id: Some(body.author_account_id),
        authority_grant_id: Some(RoomOperationId::from_bytes([9; 32])),
        ..channel
    };
    body.authority.channel_proof = Some(proof(channel));
    body.authority.authorizing_grant = RoomScopedGrantReference {
        kind: RoomScopedGrantKind::PUBLIC_OPERATION,
        operation_id: body.scope.authority_grant_id,
    };
    body.operation_kind = RoomOperationKind::MESSAGE;
    body
}

#[test]
fn scoped_operation_matches_fixed_body_identifier_and_unsigned_vectors() {
    let body = public_body();
    let bytes = encode_canonical_body(&body).unwrap();
    assert_eq!(hex(&bytes), vector("body"));
    assert_eq!(
        decode_canonical_body::<RoomScopedOperationIdBody>(&bytes).unwrap(),
        body
    );
    let operation_id = derive_room_scoped_operation_id(&body).unwrap();
    assert_eq!(hex(operation_id.as_bytes()), vector("operation_id"));
    let unsigned = RoomScopedOperationUnsigned {
        version: WireVersion::new(),
        operation_id,
        id_body: body,
    };
    assert_eq!(
        hex(&encode_canonical_body(&unsigned).unwrap()),
        vector("unsigned")
    );
    let mut mismatched = unsigned;
    mismatched.operation_id = RoomOperationId::from_bytes([1; 32]);
    assert!(encode_canonical_body(&mismatched).is_err());
}

#[test]
fn scoped_authority_excludes_private_public_refs_and_binds_writer_grants() {
    let writer = writer_body();
    writer.validate_shape().unwrap();
    let mut public = public_body();
    public.authority.channel_proof = writer.authority.channel_proof;
    assert!(public.validate_shape().is_err());
    let mut invalid = writer.clone();
    invalid.authority.channel_proof = None;
    assert!(invalid.validate_shape().is_err());
    invalid = writer.clone();
    invalid.scope.subject_account_id = Some(AccountId::from_bytes([6; 32]));
    assert!(invalid.validate_shape().is_err());
    invalid = writer.clone();
    invalid.authority.authorizing_grant.operation_id = Some(RoomOperationId::from_bytes([6; 32]));
    assert!(invalid.validate_shape().is_err());
    // A writer lane names its author's membership incarnation, a public
    // operation, never a channel operation (ADR 0055 owner decision 31).
    invalid = writer.clone();
    invalid.authority.authorizing_grant.kind = RoomScopedGrantKind::CHANNEL_OPERATION;
    assert!(invalid.validate_shape().is_err());
    invalid = writer.clone();
    invalid
        .authority
        .channel_proof
        .as_mut()
        .unwrap()
        .generation
        .scope_id = RoomScopeId::from_bytes([6; 32]);
    assert!(invalid.validate_shape().is_err());
    invalid = writer;
    let other_channel = RoomScopeIdBody {
        channel_id: Some(RoomChannelId::from_bytes([6; 32])),
        ..invalid.authority.channel_proof.unwrap().scope
    };
    invalid.authority.channel_proof = Some(proof(other_channel));
    assert!(invalid.validate_shape().is_err());
    let mut catalog = public_body();
    catalog.scope.kind = RoomScopeKind::ACCOUNT_CATALOG;
    catalog.scope.subject_account_id = Some(AccountId::from_bytes([6; 32]));
    // Catalog recipient is not the author; entry access needs separate channel proofs.
    catalog.validate_shape().unwrap();
    assert!(
        RoomScopeProofReference {
            scope: catalog.scope,
            generation: catalog.authority.space_proof.generation
        }
        .validate_shape()
        .is_err()
    );
    let mut channel_creation = public_body();
    channel_creation.scope.kind = RoomScopeKind::CHANNEL_AUTHORITY;
    channel_creation.scope.channel_id = Some(RoomChannelId::from_bytes([8; 32]));
    // Payload admission must restrict absent channel proof to initial creation.
    channel_creation.validate_shape().unwrap();
}

#[test]
fn scoped_operation_rejects_invalid_selectors_sequences_and_encodings() {
    let mut body = public_body();
    body.author_device_generation = 0;
    assert!(body.validate_shape().is_err());
    body = public_body();
    body.author_manifest_id = ManifestId::from_bytes([0; 32]);
    assert!(body.validate_shape().is_err());
    body = public_body();
    body.author_seq = 2;
    assert!(body.validate_shape().is_err());
    body.previous_operation_id = Some(RoomOperationId::from_bytes([0; 32]));
    assert!(body.validate_shape().is_err());
    body = public_body();
    body.causal_parents = BoundedVec::new(vec![RoomOperationId::from_bytes([1; 32]); 2]).unwrap();
    assert!(body.validate_shape().is_err());
    body.causal_parents = BoundedVec::new(vec![RoomOperationId::from_bytes([0; 32])]).unwrap();
    assert!(body.validate_shape().is_err());
    let mut bytes = encode_canonical_body(&public_body()).unwrap();
    bytes[0] = 2;
    assert!(decode_canonical_body::<RoomScopedOperationIdBody>(&bytes).is_err());
    bytes = encode_canonical_body(&public_body()).unwrap();
    assert_eq!(bytes[241], 1); // Golden public grant-kind position.
    // P-FORWARD-COMPAT D3: a grant kind this build does not know is unknown, never malformed.
    bytes[241] = 99;
    assert!(matches!(
        decode_canonical_body::<RoomScopedOperationIdBody>(&bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
    bytes = encode_canonical_body(&public_body()).unwrap();
    bytes.splice(0..1, [0x81, 0]);
    assert!(matches!(
        decode_canonical_body::<RoomScopedOperationIdBody>(&bytes),
        Err(CanonicalWireError::NonCanonical)
    ));
    bytes = encode_canonical_body(&public_body()).unwrap();
    bytes.push(0);
    assert!(matches!(
        decode_canonical_body::<RoomScopedOperationIdBody>(&bytes),
        Err(CanonicalWireError::NonCanonical)
    ));
    bytes.push(0);
    assert!(matches!(
        decode_canonical_body::<RoomScopedOperationIdBody>(&bytes),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    assert!(matches!(
        decode_canonical_body::<SignedRoomScopedOperation>(&vec![
            0;
            SIGNED_ROOM_OPERATION_BYTES + 1
        ]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}

#[test]
fn maximal_scoped_carrier_preserves_existing_encoded_byte_bound() {
    let mut body = writer_body();
    body.author_device_generation = u32::MAX;
    body.author_seq = u64::MAX;
    body.previous_operation_id = Some(RoomOperationId::from_bytes([7; 32]));
    body.created_at_ms = u64::MAX;
    body.causal_parents = BoundedVec::new(
        (1..=32)
            .map(|byte| RoomOperationId::from_bytes([byte; 32]))
            .collect(),
    )
    .unwrap();
    body.operation_body = BoundedBytes::new(vec![0x44; ROOM_OPERATION_BODY_BYTES]).unwrap();
    let unsigned = RoomScopedOperationUnsigned {
        version: WireVersion::new(),
        operation_id: derive_room_scoped_operation_id(&body).unwrap(),
        id_body: body,
    };
    let signed = SignedRoomScopedOperation {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    };
    let bytes = encode_canonical_body(&signed).unwrap();
    assert!(bytes.len() <= SIGNED_ROOM_OPERATION_BYTES);
    assert_eq!(
        decode_canonical_body::<SignedRoomScopedOperation>(&bytes).unwrap(),
        signed
    );
}
