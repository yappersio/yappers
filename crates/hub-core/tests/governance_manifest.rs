use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalWireError, decode_canonical_body, decode_wire_frame, encode_canonical_body,
        encode_wire_frame,
    },
    frame::encode_frame,
    governance::{
        DeviceAuthorizedPayloadV1, DeviceRevokedPayloadV1, DeviceRevokedWithLanesPayloadV1,
        GovernanceOpIdBodyV1, OperationIdBodyV1, RootGovernanceEnvelopeV1,
        RootGovernanceUnsignedV1, ScopeIdBodyV1, SignedOpUnsignedV1, SignedOpV1,
        derive_document_id, derive_governance_op_id, derive_operation_id, derive_scope_id,
    },
    ids::{
        AccountId, DeviceId, DocumentId, GovernanceOpId, IrohEndpointId, MailboxInboxId,
        ManifestId, OperationId, ScopeId,
    },
    manifest::{
        ActiveDeviceEntryV1, DeviceManifestV1, ManifestGovernanceProofV1, ManifestIdBodyV1,
        ManifestProofBytesV1, TransportBindingUnsignedV1, TransportBindingV1, derive_manifest_id,
    },
    message::MessageType,
    wire::{
        DeviceOperationKindV1, DocumentKindV1, Ed25519PublicKeyV1, Ed25519SignatureV1,
        GovernanceActionKindV1, SparseMerkleRootV1, WireVersion, X25519PublicKeyV1,
    },
};

fn bytes32(value: u8) -> [u8; 32] {
    [value; 32]
}

fn binding(account_id: AccountId, device_id: DeviceId) -> TransportBindingV1 {
    TransportBindingV1 {
        version: WireVersion::new(),
        unsigned: TransportBindingUnsignedV1 {
            version: WireVersion::new(),
            account_id,
            device_id,
            device_generation: 1,
            iroh_endpoint_id: IrohEndpointId::from_bytes(bytes32(3)),
            addressing_generation: 1,
            direct_addresses: BoundedVec::new(vec![
                BoundedString::new("127.0.0.1:1000".to_owned()).unwrap(),
                BoundedString::new("127.0.0.1:2000".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: BoundedVec::new(vec![
                BoundedString::new("https://relay-a.example".to_owned()).unwrap(),
                BoundedString::new("https://relay-b.example".to_owned()).unwrap(),
            ])
            .unwrap(),
        },
        device_signature: Ed25519SignatureV1::from_bytes([4; 64]),
    }
}

fn root_envelope(account_id: AccountId, device_id: DeviceId) -> RootGovernanceEnvelopeV1 {
    let authorized = DeviceAuthorizedPayloadV1 {
        version: WireVersion::new(),
        device_id,
        device_generation: 1,
        signing_public_key: Ed25519PublicKeyV1::from_bytes(bytes32(5)),
        encryption_public_key: X25519PublicKeyV1::from_bytes(bytes32(6)),
        initial_transport_binding: binding(account_id, device_id),
        mailbox_inbox_id: MailboxInboxId::from_bytes(bytes32(14)),
    };
    let id_body = GovernanceOpIdBodyV1 {
        version: WireVersion::new(),
        account_id,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKindV1::AUTHORIZE,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&authorized).unwrap()).unwrap(),
    };
    RootGovernanceEnvelopeV1 {
        version: WireVersion::new(),
        unsigned: RootGovernanceUnsignedV1 {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        root_signature: Ed25519SignatureV1::from_bytes([8; 64]),
    }
}

fn signed_op(account_id: AccountId, device_id: DeviceId) -> SignedOpV1 {
    let id_body = OperationIdBodyV1 {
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
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1, 2, 3]).unwrap(),
    };
    SignedOpV1 {
        version: WireVersion::new(),
        unsigned: SignedOpUnsignedV1 {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([13; 64]),
    }
}

fn manifest(account_id: AccountId, device_id: DeviceId) -> DeviceManifestV1 {
    let entry = ActiveDeviceEntryV1 {
        device_id,
        device_generation: 1,
        signing_public_key: Ed25519PublicKeyV1::from_bytes(bytes32(5)),
        encryption_public_key: X25519PublicKeyV1::from_bytes(bytes32(6)),
        transport_binding: binding(account_id, device_id),
    };
    let id_body = ManifestIdBodyV1 {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: BoundedVec::new(vec![
            GovernanceOpId::from_bytes(bytes32(8)),
            GovernanceOpId::from_bytes(bytes32(9)),
        ])
        .unwrap(),
        active_devices: BoundedVec::new(vec![entry]).unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes(bytes32(10)),
    };
    DeviceManifestV1 {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

#[test]
fn account_scope_body_has_frozen_shape_and_round_trips() {
    let body = ScopeIdBodyV1::account(AccountId::from_bytes(bytes32(1)));
    let encoded = encode_canonical_body(&body).unwrap();
    assert_eq!(encoded.len(), 50);
    assert_eq!(
        decode_canonical_body::<ScopeIdBodyV1>(&encoded).unwrap(),
        body
    );
    let scope_id = derive_scope_id(&body).unwrap();
    let document = hub_core::governance::DocumentIdBodyV1 {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKindV1::ACCOUNT_CORE,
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
        decode_wire_frame::<RootGovernanceEnvelopeV1>(&root_frame).unwrap(),
        root
    );

    let operation = signed_op(account_id, device_id);
    let operation_frame = encode_wire_frame(&operation).unwrap();
    assert_eq!(
        decode_wire_frame::<SignedOpV1>(&operation_frame).unwrap(),
        operation
    );
}

#[test]
fn strict_freeze_rejects_mixed_empty_state_and_zero_generation() {
    let mut revoked = DeviceRevokedPayloadV1 {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes(bytes32(1)),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: Some(OperationId::from_bytes(bytes32(2))),
    };
    assert!(revoked.validate_freeze_point().is_err());
    revoked.frozen_head = None;
    revoked.validate_freeze_point().unwrap();
    revoked.device_generation = 0;
    assert!(revoked.validate_freeze_point().is_err());
}

#[test]
fn code_three_freezes_source_and_commits_lane_map() {
    let payload = DeviceRevokedWithLanesPayloadV1 {
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes(bytes32(1)),
        device_generation: 2,
        frozen_seq: 7,
        frozen_head: Some(OperationId::from_bytes(bytes32(2))),
        lane_map_root: SparseMerkleRootV1::from_bytes(bytes32(3)),
    };
    payload.validate_freeze_point().unwrap();

    let mut root = root_envelope(
        AccountId::from_bytes(bytes32(4)),
        DeviceId::from_bytes(bytes32(5)),
    );
    root.unsigned.id_body.action_kind = GovernanceActionKindV1::REVOKE_WITH_LANES;
    root.unsigned.id_body.action_payload =
        BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap();
    root.unsigned.id_body.validate_shape().unwrap();

    root.unsigned.id_body.action_payload = BoundedBytes::new(
        encode_canonical_body(&DeviceRevokedPayloadV1 {
            version: WireVersion::new(),
            device_id: payload.device_id,
            device_generation: payload.device_generation,
            frozen_seq: payload.frozen_seq,
            frozen_head: payload.frozen_head,
        })
        .unwrap(),
    )
    .unwrap();
    assert!(root.unsigned.id_body.validate_shape().is_err());
}

#[test]
fn governance_action_kind_rejects_wrong_canonical_payload_schema() {
    let mut root = root_envelope(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    root.unsigned.id_body.action_kind = GovernanceActionKindV1::REVOKE;
    assert!(root.unsigned.id_body.validate_shape().is_err());

    let mut wrong_account = root_envelope(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    let mut payload = decode_canonical_body::<DeviceAuthorizedPayloadV1>(
        wrong_account.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    payload.initial_transport_binding.unsigned.account_id = AccountId::from_bytes(bytes32(99));
    wrong_account.unsigned.id_body.action_payload =
        BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap();
    assert!(wrong_account.unsigned.id_body.validate_shape().is_err());
}

#[test]
fn manifest_round_trips_with_derived_id() {
    let value = manifest(
        AccountId::from_bytes(bytes32(1)),
        DeviceId::from_bytes(bytes32(2)),
    );
    let frame = encode_wire_frame(&value).unwrap();
    assert_eq!(
        decode_wire_frame::<DeviceManifestV1>(&frame).unwrap(),
        value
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
        decode_wire_frame::<DeviceManifestV1>(&frame),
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
        decode_wire_frame::<DeviceManifestV1>(&frame),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn decoder_rejects_nonzero_account_scope_nonce() {
    let mut invalid = ScopeIdBodyV1::account(AccountId::from_bytes(bytes32(1)));
    invalid.scope_nonce[0] = 1;
    let body = postcard::to_allocvec(&invalid).unwrap();
    assert!(matches!(
        decode_canonical_body::<ScopeIdBodyV1>(&body),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn manifest_proof_is_bounded_and_rejects_duplicate_operations() {
    let account_id = AccountId::from_bytes(bytes32(1));
    let device_id = DeviceId::from_bytes(bytes32(2));
    let root = root_envelope(account_id, device_id);
    let proof = ManifestGovernanceProofV1 {
        version: WireVersion::new(),
        manifest: manifest(account_id, device_id),
        governance_operations: BoundedVec::new(vec![root.clone()]).unwrap(),
        checkpoint: None,
    };
    let encoded = encode_canonical_body(&proof).unwrap();
    let proof_bytes = ManifestProofBytesV1::new(encoded.clone()).unwrap();
    assert_eq!(proof_bytes.as_slice(), encoded);
    assert_eq!(
        decode_canonical_body::<ManifestGovernanceProofV1>(&encoded).unwrap(),
        proof
    );

    let duplicate = ManifestGovernanceProofV1 {
        version: WireVersion::new(),
        manifest: manifest(account_id, device_id),
        governance_operations: BoundedVec::new(vec![root.clone(), root]).unwrap(),
        checkpoint: None,
    };
    let body = postcard::to_allocvec(&duplicate).unwrap();
    assert!(matches!(
        decode_canonical_body::<ManifestGovernanceProofV1>(&body),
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
    second.transport_binding = binding(account_id, second_device);
    value.id_body.active_devices = BoundedVec::new(vec![first.clone(), second.clone()]).unwrap();

    assert_eq!(
        value.id_body.validate_canonical_order(),
        Err(hub_core::manifest::ManifestShapeError::DuplicateSigningKey)
    );

    second.signing_public_key = Ed25519PublicKeyV1::from_bytes(bytes32(7));
    value.id_body.active_devices = BoundedVec::new(vec![first.clone(), second.clone()]).unwrap();
    assert_eq!(
        value.id_body.validate_canonical_order(),
        Err(hub_core::manifest::ManifestShapeError::DuplicateEncryptionKey)
    );

    second.encryption_public_key = X25519PublicKeyV1::from_bytes(bytes32(8));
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
    let account_id = AccountId::from_bytes(bytes32(1));
    let device_id = DeviceId::from_bytes(bytes32(2));
    let scope = ScopeIdBodyV1::account(account_id);
    let scope_id = derive_scope_id(&scope).unwrap();
    let document = hub_core::governance::DocumentIdBodyV1 {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKindV1::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    };
    let root = root_envelope(account_id, device_id);
    let operation = signed_op(account_id, device_id);
    let manifest = manifest(account_id, device_id);

    assert_eq!(encode_canonical_body(&scope).unwrap(), golden("SCOPE_BODY"));
    assert_eq!(scope_id.as_bytes().as_slice(), golden("SCOPE_ID"));
    assert_eq!(
        encode_canonical_body(&document).unwrap(),
        golden("DOCUMENT_BODY")
    );
    assert_eq!(
        derive_document_id(&document).unwrap().as_bytes().as_slice(),
        golden("DOCUMENT_ID")
    );
    assert_eq!(
        encode_canonical_body(&root.unsigned.id_body).unwrap(),
        golden("GOVERNANCE_BODY")
    );
    assert_eq!(
        root.unsigned.governance_op_id.as_bytes().as_slice(),
        golden("GOVERNANCE_ID")
    );
    assert_eq!(
        encode_canonical_body(&operation.unsigned.id_body).unwrap(),
        golden("OPERATION_BODY")
    );
    assert_eq!(
        operation.unsigned.operation_id.as_bytes().as_slice(),
        golden("OPERATION_ID")
    );
    assert_eq!(
        encode_canonical_body(&manifest.id_body).unwrap(),
        golden("MANIFEST_BODY")
    );
    assert_eq!(
        manifest.manifest_id.as_bytes().as_slice(),
        golden("MANIFEST_ID")
    );
}
