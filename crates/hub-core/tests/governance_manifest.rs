#[path = "support/forward_region.rs"]
mod forward_region;
#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

#[test]
fn source_and_governance_regions_are_forwarded_and_committed_to_their_ids() {
    let account = AccountId::from_bytes([1; 32]);
    let device = DeviceId::from_bytes([2; 32]);
    forward_region::check!(
        root_envelope(account, device).unsigned,
        governance_op_id,
        derive_governance_op_id
    );
    forward_region::check!(
        signed_op(account, device).unsigned,
        operation_id,
        derive_operation_id
    );
}

#[test]
fn a_signed_envelope_checks_its_nested_region_without_truncating_it() {
    use hub_core::codec::UnknownPart;
    for field in [2, 3] {
        let mut envelope = root_envelope(
            AccountId::from_bytes([1; 32]),
            DeviceId::from_bytes([2; 32]),
        );
        envelope.unsigned.id_body.ext = postcard::from_bytes(&[3, field, 1, 0xa5]).unwrap();
        envelope.unsigned.governance_op_id =
            derive_governance_op_id(&envelope.unsigned.id_body).unwrap();
        let raw = postcard::to_allocvec(&envelope).unwrap();
        let decoded = decode_canonical_body::<GovernanceEnvelope>(&raw);
        if field == 2 {
            assert_eq!(decoded.unwrap(), envelope);
            assert_eq!(encode_canonical_body(&envelope).unwrap(), raw);
        } else {
            assert!(matches!(
                decoded,
                Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
            ));
            assert!(matches!(
                encode_canonical_body(&envelope),
                Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
            ));
        }
    }
}

use std::fmt::Write as _;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, decode_canonical_body, decode_wire_frame, encode_wire_frame},
    frame::encode_frame,
    governance::{
        DeviceAuthorizedPayload, DeviceRevokedWithLanesPayload, GovernanceEnvelope,
        GovernanceOpIdBody, GovernanceUnsigned, OperationIdBody, ScopeIdBody, SignedOp,
        SignedOpUnsigned, derive_document_id, derive_governance_op_id, derive_operation_id,
        derive_scope_id,
    },
    ids::{
        AccountId, DeviceId, DocumentId, GovernanceOpId, IrohEndpointId, ManifestId, OperationId,
        ScopeId,
    },
    manifest::{
        ActiveDeviceEntry, DeviceManifest, DeviceManifestCheckpoint,
        DeviceManifestCheckpointUnsigned, ManifestGovernanceProof, ManifestIdBody,
        ManifestProofBytes, derive_manifest_id,
    },
    message::MessageType,
    wire::{
        DeviceOperationKind, DocumentKind, Ed25519PublicKey, Ed25519Signature,
        GovernanceActionKind, SparseMerkleRoot, WireVersion, X25519PublicKey,
    },
};

fn bytes32(value: u8) -> [u8; 32] {
    [value; 32]
}

fn endpoint() -> IrohEndpointId {
    IrohEndpointId::from_bytes(bytes32(3))
}

fn root_envelope(account_id: AccountId, device_id: DeviceId) -> GovernanceEnvelope {
    let authorized = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id,
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes(bytes32(5)),
        encryption_public_key: X25519PublicKey::from_bytes(bytes32(6)),
        iroh_endpoint_id: endpoint(),
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::AUTHORIZE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&authorized).unwrap()).unwrap(),
    };
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([8; 64]),
    }
}

fn signed_op(account_id: AccountId, device_id: DeviceId) -> SignedOp {
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        scope_id: ScopeId::from_bytes(bytes32(10)),
        document_id: DocumentId::from_bytes(bytes32(11)),
        author_device_id: device_id,
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes(bytes32(12)),
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 100,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1, 2, 3]).unwrap(),
    };
    SignedOp {
        version: WireVersion::new(),
        unsigned: SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([13; 64]),
    }
}

fn manifest(account_id: AccountId, device_id: DeviceId) -> DeviceManifest {
    let entry = ActiveDeviceEntry {
        device_id,
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes(bytes32(5)),
        encryption_public_key: X25519PublicKey::from_bytes(bytes32(6)),
        iroh_endpoint_id: endpoint(),
    };
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: BoundedVec::new(vec![
            GovernanceOpId::from_bytes(bytes32(8)),
            GovernanceOpId::from_bytes(bytes32(9)),
        ])
        .unwrap(),
        active_devices: BoundedVec::new(vec![entry]).unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

#[test]
fn account_scope_body_has_frozen_shape_and_round_trips() {
    let body = ScopeIdBody::account(AccountId::from_bytes(bytes32(1)));
    let encoded = encode_canonical_body(&body).unwrap();
    assert_eq!(encoded.len(), 50);
    assert_eq!(
        decode_canonical_body::<ScopeIdBody>(&encoded).unwrap(),
        body
    );
    let scope_id = derive_scope_id(&body).unwrap();
    let document = hub_core::governance::DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    assert_ne!(derive_document_id(&document).unwrap().into_bytes(), [0; 32]);
}

#[test]
fn governance_and_signed_op_use_derived_ids_and_separate_messages() {
    let account_id = AccountId::from_bytes(bytes32(1));
    let device_id = DeviceId::from_bytes(bytes32(2));
    let root = root_envelope(account_id, device_id);
    let root_frame = encode_wire_frame(&root).unwrap();
    assert_eq!(
        decode_wire_frame::<GovernanceEnvelope>(&root_frame).unwrap(),
        root
    );

    let operation = signed_op(account_id, device_id);
    let operation_frame = encode_wire_frame(&operation).unwrap();
    assert_eq!(
        decode_wire_frame::<SignedOp>(&operation_frame).unwrap(),
        operation
    );
}

#[test]
fn strict_freeze_rejects_mixed_empty_state_and_zero_generation() {
    let mut revoked = DeviceRevokedWithLanesPayload {
        revoked_at_ms: 1,
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes(bytes32(1)),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: Some(OperationId::from_bytes(bytes32(2))),
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    assert!(revoked.validate_freeze_point().is_err());
    revoked.frozen_head = None;
    revoked.validate_freeze_point().unwrap();
    revoked.device_generation = 0;
    assert!(revoked.validate_freeze_point().is_err());
}

#[test]
fn code_three_freezes_source_and_commits_lane_map() {
    let payload = DeviceRevokedWithLanesPayload {
        revoked_at_ms: 1,
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes(bytes32(1)),
        device_generation: 2,
        frozen_seq: 7,
        frozen_head: Some(OperationId::from_bytes(bytes32(2))),
        relationship_lane_map_root: SparseMerkleRoot::from_bytes(bytes32(3)),
        room_lane_map_root: Some(SparseMerkleRoot::from_bytes(bytes32(4))),
    };
    payload.validate_freeze_point().unwrap();

    let mut root = root_envelope(
        AccountId::from_bytes(bytes32(4)),
        DeviceId::from_bytes(bytes32(5)),
    );
    root.unsigned.id_body.action_kind = GovernanceActionKind::REVOKE_WITH_LANES;
    root.unsigned.id_body.action_payload =
        BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap();
    root.unsigned.id_body.validate_shape().unwrap();

    // The retired plain revoke's payload, the same freeze point without lane maps, is refused.
    let mut without_lanes = encode_canonical_body(&payload).unwrap();
    without_lanes.truncate(without_lanes.len() - 32 - 33);
    root.unsigned.id_body.action_payload = BoundedBytes::new(without_lanes).unwrap();
    assert!(root.unsigned.id_body.validate_shape().is_err());
}

#[test]
fn governance_action_kind_rejects_wrong_canonical_payload_schema() {
    let mut root = root_envelope(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    root.unsigned.id_body.action_kind = GovernanceActionKind::REVOKE_WITH_LANES;
    assert!(root.unsigned.id_body.validate_shape().is_err());

    let mut zero_endpoint = root_envelope(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    let mut payload = decode_canonical_body::<DeviceAuthorizedPayload>(
        zero_endpoint.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    payload.iroh_endpoint_id = IrohEndpointId::from_bytes([0; 32]);
    zero_endpoint.unsigned.id_body.action_payload =
        BoundedBytes::new(postcard::to_allocvec(&payload).unwrap()).unwrap();
    assert!(zero_endpoint.unsigned.id_body.validate_shape().is_err());

    let mut endpoint_substitution = root_envelope(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    let mut payload = decode_canonical_body::<DeviceAuthorizedPayload>(
        endpoint_substitution
            .unsigned
            .id_body
            .action_payload
            .as_slice(),
    )
    .unwrap();
    payload.iroh_endpoint_id = IrohEndpointId::from_bytes(bytes32(99));
    endpoint_substitution.unsigned.id_body.action_payload =
        BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap();
    assert!(endpoint_substitution.unsigned.validate_integrity().is_err());
}

#[test]
fn governance_required_identifiers_reject_zero() {
    let mut zero_account = root_envelope(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    zero_account.unsigned.id_body.account_id = AccountId::from_bytes([0; 32]);
    assert_eq!(
        zero_account.unsigned.id_body.validate_shape(),
        Err(hub_core::codec::CanonicalShapeError::new(
            "zero governance account"
        ))
    );

    let mut zero_parent = root_envelope(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    zero_parent.unsigned.id_body.parents =
        BoundedVec::new(vec![GovernanceOpId::from_bytes([0; 32])]).unwrap();
    zero_parent.unsigned.id_body.logical_height = 1;
    assert_eq!(
        zero_parent.unsigned.id_body.validate_shape(),
        Err(hub_core::codec::CanonicalShapeError::new(
            "invalid governance parents"
        ))
    );

    let zero_device = DeviceRevokedWithLanesPayload {
        revoked_at_ms: 1,
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([0; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    assert_eq!(
        zero_device.validate_freeze_point(),
        Err(hub_core::governance::GovernanceShapeError::ZeroDeviceId)
    );

    let zero_head = DeviceRevokedWithLanesPayload {
        revoked_at_ms: 1,
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes(bytes32(2)),
        device_generation: 1,
        frozen_seq: 1,
        frozen_head: Some(OperationId::from_bytes([0; 32])),
        relationship_lane_map_root: SparseMerkleRoot::from_bytes(bytes32(3)),
        room_lane_map_root: None,
    };
    assert_eq!(
        zero_head.validate_freeze_point(),
        Err(hub_core::governance::GovernanceShapeError::ZeroOperationId)
    );
}

#[test]
fn manifest_round_trips_with_derived_id() {
    let value = manifest(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    let frame = encode_wire_frame(&value).unwrap();
    assert_eq!(decode_wire_frame::<DeviceManifest>(&frame).unwrap(), value);
}

fn assert_manifest_id_body_rejected(
    id_body: ManifestIdBody,
    expected: hub_core::manifest::ManifestShapeError,
) {
    assert_eq!(id_body.validate_canonical_order(), Err(expected));
    assert!(derive_manifest_id(&id_body).is_err());

    let invalid = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: ManifestId::from_bytes(bytes32(99)),
        id_body,
    };
    let body = postcard::to_allocvec(&invalid).unwrap();
    let frame = encode_frame(MessageType::DeviceManifest, &body).unwrap();
    assert!(matches!(
        decode_wire_frame::<DeviceManifest>(&frame),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn a_manifest_region_up_to_its_cap_is_kept() {
    fn push_varint(mut value: usize, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }
    fn varint_len(mut value: usize) -> usize {
        let mut len = 1;
        while value >= 0x80 {
            value >>= 7;
            len += 1;
        }
        len
    }
    fn manifest_with_region(encoded_bytes: usize) -> DeviceManifest {
        // Field 60000 (an ignorable even field), then a value that fills the region.
        let field = 60_000_usize;
        let field_len = varint_len(field);
        let mut content_len = encoded_bytes - varint_len(encoded_bytes);
        while varint_len(content_len) + content_len != encoded_bytes {
            content_len -= 1;
        }
        let value_len = content_len - field_len - varint_len(content_len - field_len);
        let mut content = Vec::new();
        push_varint(field, &mut content);
        push_varint(value_len, &mut content);
        content.resize(content.len() + value_len, 0x5a);
        let mut raw = Vec::new();
        push_varint(content.len(), &mut raw);
        raw.extend_from_slice(&content);
        assert_eq!(raw.len(), encoded_bytes);
        let mut manifest = manifest(
            AccountId::from_bytes(bytes32(1)),
            DeviceId::from_bytes(bytes32(2)),
        );
        manifest.id_body.ext = postcard::from_bytes(&raw).unwrap();
        if encoded_bytes > hub_core::limits::MANIFEST_EXTENSION_BYTES {
            manifest.manifest_id = ManifestId::from_bytes([1; 32]);
        } else {
            manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
        }
        manifest
    }

    let at_cap = manifest_with_region(hub_core::limits::MANIFEST_EXTENSION_BYTES);
    let encoded = encode_canonical_body(&at_cap).unwrap();
    assert_eq!(
        decode_canonical_body::<DeviceManifest>(&encoded).unwrap(),
        at_cap
    );
    assert_eq!(
        encode_canonical_body(&decode_canonical_body::<DeviceManifest>(&encoded).unwrap()).unwrap(),
        encoded
    );

    let over = manifest_with_region(hub_core::limits::MANIFEST_EXTENSION_BYTES + 1);
    assert!(matches!(
        encode_canonical_body(&over.id_body),
        Err(hub_core::codec::CanonicalWireError::ExtensionTooLarge { .. })
    ));
}

#[test]
fn manifest_id_body_rejects_zero_account_id() {
    let mut id_body = manifest(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    )
    .id_body;
    id_body.account_id = AccountId::from_bytes([0; 32]);
    assert_manifest_id_body_rejected(
        id_body,
        hub_core::manifest::ManifestShapeError::ZeroAccountId,
    );
}

#[test]
fn manifest_id_body_rejects_zero_generation() {
    let mut id_body = manifest(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    )
    .id_body;
    id_body.generation = 0;
    assert_manifest_id_body_rejected(
        id_body,
        hub_core::manifest::ManifestShapeError::ZeroManifestGeneration,
    );
}

#[test]
fn manifest_id_commits_to_the_required_extension_region() {
    let mut id_body = manifest(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    )
    .id_body;
    let original = derive_manifest_id(&id_body).unwrap();
    id_body.ext = postcard::from_bytes(&[3, 2, 1, 7]).unwrap();
    let changed = derive_manifest_id(&id_body).unwrap();
    assert_ne!(original, changed);
    let encoded = encode_canonical_body(&id_body).unwrap();
    let decoded = decode_canonical_body::<ManifestIdBody>(&encoded).unwrap();
    assert_eq!(decoded, id_body);
    assert_eq!(derive_manifest_id(&decoded).unwrap(), changed);
}

#[test]
fn manifest_id_body_rejects_zero_governance_head() {
    let mut id_body = manifest(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    )
    .id_body;
    id_body.governance_heads = BoundedVec::new(vec![
        GovernanceOpId::from_bytes([0; 32]),
        GovernanceOpId::from_bytes(bytes32(9)),
    ])
    .unwrap();
    assert_manifest_id_body_rejected(
        id_body,
        hub_core::manifest::ManifestShapeError::ZeroGovernanceHead,
    );
}

fn checkpoint_unsigned() -> DeviceManifestCheckpointUnsigned {
    DeviceManifestCheckpointUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes(bytes32(1)),
        manifest_id: ManifestId::from_bytes(bytes32(2)),
        manifest_generation: 1,
        governance_heads: BoundedVec::new(vec![
            GovernanceOpId::from_bytes(bytes32(8)),
            GovernanceOpId::from_bytes(bytes32(9)),
        ])
        .unwrap(),
    }
}

fn assert_checkpoint_unsigned_rejected(
    unsigned: DeviceManifestCheckpointUnsigned,
    expected: hub_core::manifest::ManifestShapeError,
) {
    assert_eq!(unsigned.validate_head_order(), Err(expected));
    assert!(encode_canonical_body(&unsigned).is_err());

    let checkpoint = DeviceManifestCheckpoint {
        version: WireVersion::new(),
        unsigned,
        root_signature: Ed25519Signature::from_bytes([1; 64]),
    };
    assert!(encode_canonical_body(&checkpoint).is_err());
    let body = postcard::to_allocvec(&checkpoint).unwrap();
    assert!(matches!(
        decode_canonical_body::<DeviceManifestCheckpoint>(&body),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn checkpoint_unsigned_rejects_zero_account_id() {
    let mut unsigned = checkpoint_unsigned();
    encode_canonical_body(&unsigned).unwrap();
    unsigned.account_id = AccountId::from_bytes([0; 32]);
    assert_checkpoint_unsigned_rejected(
        unsigned,
        hub_core::manifest::ManifestShapeError::ZeroAccountId,
    );
}

#[test]
fn checkpoint_unsigned_rejects_zero_manifest_id() {
    let mut unsigned = checkpoint_unsigned();
    unsigned.manifest_id = ManifestId::from_bytes([0; 32]);
    assert_checkpoint_unsigned_rejected(
        unsigned,
        hub_core::manifest::ManifestShapeError::ZeroManifestId,
    );
}

#[test]
fn checkpoint_unsigned_rejects_zero_manifest_generation() {
    let mut unsigned = checkpoint_unsigned();
    unsigned.manifest_generation = 0;
    assert_checkpoint_unsigned_rejected(
        unsigned,
        hub_core::manifest::ManifestShapeError::ZeroManifestGeneration,
    );
}

#[test]
fn checkpoint_unsigned_rejects_zero_governance_head() {
    let mut unsigned = checkpoint_unsigned();
    unsigned.governance_heads = BoundedVec::new(vec![
        GovernanceOpId::from_bytes([0; 32]),
        GovernanceOpId::from_bytes(bytes32(9)),
    ])
    .unwrap();
    assert_checkpoint_unsigned_rejected(
        unsigned,
        hub_core::manifest::ManifestShapeError::ZeroGovernanceHead,
    );
}

#[test]
fn decoder_rejects_unsorted_manifest_and_mismatched_id() {
    let mut unsorted = manifest(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    unsorted.id_body.governance_heads = BoundedVec::new(vec![
        GovernanceOpId::from_bytes(bytes32(9)),
        GovernanceOpId::from_bytes(bytes32(8)),
    ])
    .unwrap();
    let body = postcard::to_allocvec(&unsorted).unwrap();
    let frame = encode_frame(MessageType::DeviceManifest, &body).unwrap();
    assert!(matches!(
        decode_wire_frame::<DeviceManifest>(&frame),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    let mut wrong_id = manifest(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    wrong_id.manifest_id = ManifestId::from_bytes(bytes32(99));
    let body = postcard::to_allocvec(&wrong_id).unwrap();
    let frame = encode_frame(MessageType::DeviceManifest, &body).unwrap();
    assert!(matches!(
        decode_wire_frame::<DeviceManifest>(&frame),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn decoder_rejects_nonzero_account_scope_nonce() {
    let mut invalid = ScopeIdBody::account(AccountId::from_bytes(bytes32(1)));
    invalid.scope_nonce[0] = 1;
    let body = postcard::to_allocvec(&invalid).unwrap();
    assert!(matches!(
        decode_canonical_body::<ScopeIdBody>(&body),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn manifest_proof_is_bounded_and_rejects_duplicate_operations() {
    let account_id = AccountId::from_bytes(bytes32(1));
    let device_id = DeviceId::from_bytes(bytes32(2));
    let root = root_envelope(account_id, device_id);
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest(account_id, device_id)))
            .expect("canonical manifest fixture"),
        governance_operations: BoundedVec::new(vec![root.clone()]).unwrap(),
        checkpoint: None,
    };
    let encoded = encode_canonical_body(&proof).unwrap();
    let proof_bytes = ManifestProofBytes::new(encoded.clone()).unwrap();
    assert_eq!(proof_bytes.as_slice(), encoded);
    assert_eq!(
        decode_canonical_body::<ManifestGovernanceProof>(&encoded).unwrap(),
        proof
    );

    let duplicate = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest(account_id, device_id)))
            .expect("canonical manifest fixture"),
        governance_operations: BoundedVec::new(vec![root.clone(), root]).unwrap(),
        checkpoint: None,
    };
    let body = postcard::to_allocvec(&duplicate).unwrap();
    assert!(matches!(
        decode_canonical_body::<ManifestGovernanceProof>(&body),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn manifest_rejects_key_and_endpoint_reuse_across_active_devices() {
    let account_id = AccountId::from_bytes(bytes32(1));
    let mut value = manifest(account_id, DeviceId::from_bytes(bytes32(2)));
    let first = value.id_body.active_devices.as_slice()[0].clone();
    let second_device = DeviceId::from_bytes(bytes32(3));
    let mut second = first.clone();
    second.device_id = second_device;
    second.iroh_endpoint_id = endpoint();
    value.id_body.active_devices = BoundedVec::new(vec![first.clone(), second.clone()]).unwrap();

    assert_eq!(
        value.id_body.validate_canonical_order(),
        Err(hub_core::manifest::ManifestShapeError::DuplicateSigningKey)
    );

    second.signing_public_key = Ed25519PublicKey::from_bytes(bytes32(7));
    value.id_body.active_devices = BoundedVec::new(vec![first.clone(), second.clone()]).unwrap();
    assert_eq!(
        value.id_body.validate_canonical_order(),
        Err(hub_core::manifest::ManifestShapeError::DuplicateEncryptionKey)
    );

    second.encryption_public_key = X25519PublicKey::from_bytes(bytes32(8));
    value.id_body.active_devices = BoundedVec::new(vec![first, second]).unwrap();
    assert_eq!(
        value.id_body.validate_canonical_order(),
        Err(hub_core::manifest::ManifestShapeError::DuplicateIrohEndpointId)
    );
}

const GOLDEN_VECTORS: &str =
    include_str!("../../../testdata/wire-v1/governance-manifest-vectors.txt");

fn golden(name: &str) -> Vec<u8> {
    let prefix = format!("{name}=");
    let hex = GOLDEN_VECTORS
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("missing golden vector {name}"));
    assert_eq!(hex.len() % 2, 0);
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

#[test]
fn canonical_identifier_vectors_are_frozen() {
    for (name, bytes) in canonical_identifier_vectors() {
        assert_eq!(bytes, golden(name), "golden vector changed: {name}");
    }
}

#[test]
#[ignore = "manual governance-manifest fixture regeneration"]
fn print_canonical_identifier_vectors() {
    let mut output = String::from("# Hub governance and manifest canonical vectors.\n");
    for (name, bytes) in canonical_identifier_vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

/// F3: a two-part checkpoint's first part (a device with one removed generation, its freeze and
/// a restatement of it) and a device's checkpoint seen.
fn checkpoint_payloads() -> (
    hub_core::governance::GovernanceCheckpointPayload,
    hub_core::governance::GovernanceCheckpointSeenPayload,
) {
    use hub_core::governance::{
        CheckpointDevice, CheckpointFreeze, CheckpointGeneration, CheckpointRestatement,
        GovernanceCheckpointPayload, GovernanceCheckpointSeenPayload, GovernanceRefs,
    };
    let freeze = CheckpointFreeze {
        governance_op_id: GovernanceOpId::from_bytes(bytes32(12)),
        frozen_seq: 7,
        frozen_head: Some(OperationId::from_bytes(bytes32(13))),
        relationship_lane_map_root: SparseMerkleRoot::from_bytes(bytes32(14)),
        room_lane_map_root: None,
        revoked_at_ms: 1_700_000_000_000,
    };
    let checkpoint = GovernanceCheckpointPayload {
        version: WireVersion::new(),
        base_accepted_count: 41,
        covered_digest: bytes32(15),
        devices: BoundedVec::new(vec![CheckpointDevice {
            device_id: DeviceId::from_bytes(bytes32(2)),
            generations: BoundedVec::new(vec![CheckpointGeneration {
                authorization_ids: GovernanceRefs::new(vec![GovernanceOpId::from_bytes(bytes32(
                    11,
                ))])
                .unwrap(),
                selected_authorization_id: None,
                authorization: None,
                requires_activation: true,
                conflicting_authorizations: false,
                conflict_resolved: false,
                freezes: BoundedVec::new(vec![freeze.clone()]).unwrap(),
                restatements: BoundedVec::new(vec![CheckpointRestatement {
                    freeze,
                    restates: BoundedVec::new(vec![GovernanceOpId::from_bytes(bytes32(16))])
                        .unwrap(),
                }])
                .unwrap(),
                activation_id: Some(GovernanceOpId::from_bytes(bytes32(17))),
            }])
            .unwrap(),
            removed_generations: BoundedVec::new(vec![1]).unwrap(),
        }])
        .unwrap(),
        more_parts: true,
        ext: Default::default(),
    };
    let seen = GovernanceCheckpointSeenPayload {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes(bytes32(1)),
        device_id: DeviceId::from_bytes(bytes32(2)),
        device_generation: 3,
        checkpoint_id: GovernanceOpId::from_bytes(bytes32(18)),
        ext: Default::default(),
    };
    (checkpoint, seen)
}

/// Only a checkpoint part may pass the 8 KiB action payload budget; every other action, an
/// unknown ignorable one included, is held to it.
#[test]
fn only_a_checkpoint_part_passes_the_action_payload_budget() {
    use hub_core::limits::{GOVERNANCE_ACTION_PAYLOAD_BYTES, GOVERNANCE_CHECKPOINT_PART_BYTES};
    assert_eq!(GOVERNANCE_ACTION_PAYLOAD_BYTES, 8_192);
    let body = |kind: GovernanceActionKind, len: usize| {
        let mut body = root_envelope(
            AccountId::from_bytes(bytes32(1)),
            DeviceId::from_bytes(bytes32(2)),
        )
        .unsigned
        .id_body;
        body.action_kind = kind;
        body.action_payload = BoundedBytes::new(vec![0; len]).unwrap();
        body
    };
    let over = GOVERNANCE_ACTION_PAYLOAD_BYTES + 1;
    for kind in [
        GovernanceActionKind::AUTHORIZE,
        GovernanceActionKind::from_code(8).unwrap(),
    ] {
        assert!(
            body(kind, over)
                .validate_shape()
                .is_err_and(|error| error.unknown_part().is_none()),
            "{kind:?}"
        );
    }
    // A checkpoint part is decoded under its own budget: an over-8 KiB part is refused only
    // because these bytes are no checkpoint, never for its size.
    let (checkpoint, _) = checkpoint_payloads();
    let mut large = checkpoint;
    let device = large.devices.as_slice()[0].clone();
    let mut devices = Vec::new();
    for marker in 1..=40_u8 {
        let mut device = device.clone();
        device.device_id = DeviceId::from_bytes([marker; 32]);
        devices.push(device);
    }
    large.devices = BoundedVec::new(devices).unwrap();
    let encoded = hub_core::codec::encode_canonical_body(&large).unwrap();
    assert!(encoded.len() > GOVERNANCE_ACTION_PAYLOAD_BYTES);
    assert!(encoded.len() <= GOVERNANCE_CHECKPOINT_PART_BYTES);
    let mut checkpoint_body = body(GovernanceActionKind::CHECKPOINT, 0);
    checkpoint_body.parents =
        hub_core::governance::GovernanceRefs::new(vec![GovernanceOpId::from_bytes(bytes32(19))])
            .unwrap();
    checkpoint_body.logical_height = 1;
    checkpoint_body.action_payload = BoundedBytes::new(encoded).unwrap();
    checkpoint_body.validate_shape().unwrap();
}

fn canonical_identifier_vectors() -> [(&'static str, Vec<u8>); 12] {
    let account_id = AccountId::from_bytes(bytes32(1));
    let device_id = DeviceId::from_bytes(bytes32(2));
    let scope = ScopeIdBody::account(account_id);
    let scope_id = derive_scope_id(&scope).unwrap();
    let document = hub_core::governance::DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let root = root_envelope(account_id, device_id);
    let operation = signed_op(account_id, device_id);
    let manifest = manifest(account_id, device_id);

    [
        ("SCOPE_BODY", encode_canonical_body(&scope).unwrap()),
        ("SCOPE_ID", scope_id.as_bytes().to_vec()),
        ("DOCUMENT_BODY", encode_canonical_body(&document).unwrap()),
        (
            "DOCUMENT_ID",
            derive_document_id(&document).unwrap().as_bytes().to_vec(),
        ),
        (
            "GOVERNANCE_BODY",
            encode_canonical_body(&root.unsigned.id_body).unwrap(),
        ),
        (
            "GOVERNANCE_ID",
            root.unsigned.governance_op_id.as_bytes().to_vec(),
        ),
        (
            "OPERATION_BODY",
            encode_canonical_body(&operation.unsigned.id_body).unwrap(),
        ),
        (
            "OPERATION_ID",
            operation.unsigned.operation_id.as_bytes().to_vec(),
        ),
        (
            "MANIFEST_BODY",
            encode_canonical_body(&manifest.id_body).unwrap(),
        ),
        ("MANIFEST_ID", manifest.manifest_id.as_bytes().to_vec()),
        (
            "CHECKPOINT_PAYLOAD",
            encode_canonical_body(&checkpoint_payloads().0).unwrap(),
        ),
        (
            "CHECKPOINT_SEEN_PAYLOAD",
            encode_canonical_body(&checkpoint_payloads().1).unwrap(),
        ),
    ]
}

#[test]
fn governance_signer_tags_round_trip_in_nested_closure() {
    use hub_core::{
        codec::decode_canonical_body, governance::GovernanceSigner, ids::AccountId,
        wire::Ed25519PublicKey,
    };
    let root = root_envelope(
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes([2; 32]),
    );
    let bytes = encode_canonical_body(&root).unwrap();
    assert_eq!(bytes[0], 1);
    assert_eq!(
        decode_canonical_body::<GovernanceEnvelope>(&bytes).unwrap(),
        root
    );
    // Raw carrier serialization; action/signature authority is checked by core/crypto.
    let mut device = root.clone();
    device.signer = GovernanceSigner::Device {
        signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
    };
    let mixed = vec![root.clone(), device.clone(), root];
    let encoded = postcard::to_allocvec(&mixed).unwrap();
    assert_eq!(
        postcard::from_bytes::<Vec<GovernanceEnvelope>>(&encoded).unwrap(),
        mixed
    );
    assert_eq!(postcard::to_allocvec(&device).unwrap()[0], 0);
}

/// ADR 0062 R5: a device removal names its instant; one at 0 is no valid removal.
#[test]
fn a_device_removal_without_an_instant_is_refused() {
    let removal = |revoked_at_ms: u64| DeviceRevokedWithLanesPayload {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([7; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
        revoked_at_ms,
        ext: Default::default(),
    };
    let value = removal(1_700_000_000_000);
    value.validate_freeze_point().unwrap();
    let encoded = hub_core::codec::encode_canonical_body(&value).unwrap();
    assert_eq!(
        hub_core::codec::decode_canonical_body::<DeviceRevokedWithLanesPayload>(&encoded).unwrap(),
        value
    );
    assert!(removal(0).validate_freeze_point().is_err());
    assert!(hub_core::codec::encode_canonical_body(&removal(0)).is_err());
}
