use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        decode_canonical_body, decode_v1_frame, decode_v2_frame, encode_canonical_body,
        encode_v1_frame, encode_v2_frame,
    },
    friend::{
        FRIEND_DECISION_CONTENT_TYPE, FRIEND_REQUEST_CONTENT_TYPE, FriendDecisionBodyV1,
        FriendDecisionPayloadV1, FriendRequestBodyV1, FriendRequestPayloadV1, FriendShapeError,
    },
    friend_v2::{
        FRIEND_REQUEST_CONTENT_TYPE_V2, FriendOuterV2Error, FriendPacketBodyV2, FriendRequestBodyV2,
    },
    governance::{OperationIdBodyV1, SignedOpUnsignedV1, SignedOpV1, derive_operation_id},
    hub_card::{HubCardShapeError, HubCardUnsignedV1, HubCardV1},
    ids::{
        AccountId, DeliveryId, DeviceId, DocumentId, EncryptionKeyId, FriendRequestId,
        GovernanceOpId, IrohEndpointId, MailboxInboxId, ManifestId, ScopeId,
    },
    manifest::{
        ActiveDeviceEntryV1, DeviceManifestV1, ManifestGovernanceProofV1, ManifestIdBodyV1,
        ManifestProofBytesV1, TransportBindingUnsignedV1, TransportBindingV1, derive_manifest_id,
    },
    packet::{PacketAadV1, PacketEnvelopeV1, PacketIdBodyV1, RecipientKeySlotV1, derive_packet_id},
    wire::{
        ContentTypeV1, DeviceOperationKindV1, Ed25519PublicKeyV1, Ed25519SignatureV1,
        FriendDecisionKindV1, FriendSubmissionSecretV1, HpkeEncapsulationV1, KeyWrapSuiteV1,
        PacketKindV1, PacketNonceV1, PayloadClassV1, WireVersionV1, WireVersionV2,
        WrappedKeyCiphertextV1, X25519PublicKeyV1,
    },
};

fn bytes32(value: u8) -> [u8; 32] {
    [value; 32]
}

fn string<const N: usize>(value: &str) -> BoundedString<N> {
    BoundedString::new(value.to_owned()).unwrap()
}

fn binding(account_id: AccountId, device_id: DeviceId) -> TransportBindingV1 {
    TransportBindingV1 {
        version: WireVersionV1::new(),
        unsigned: TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id,
            device_id,
            device_generation: 1,
            iroh_endpoint_id: IrohEndpointId::from_bytes(bytes32(3)),
            addressing_generation: 1,
            direct_addresses: BoundedVec::new(vec![string("127.0.0.1:1000")]).unwrap(),
            relay_urls: BoundedVec::new(vec![string("https://relay.example")]).unwrap(),
        },
        device_signature: Ed25519SignatureV1::from_bytes([4; 64]),
    }
}

fn proof(
    account_id: AccountId,
    device_id: DeviceId,
    transport_binding: &TransportBindingV1,
    mailbox_inbox_id: MailboxInboxId,
) -> ManifestGovernanceProofV1 {
    let id_body = ManifestIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        generation: 1,
        governance_heads: BoundedVec::<GovernanceOpId, 32>::new(Vec::new()).unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntryV1 {
            device_id,
            device_generation: 1,
            signing_public_key: Ed25519PublicKeyV1::from_bytes(bytes32(5)),
            encryption_public_key: X25519PublicKeyV1::from_bytes(bytes32(6)),
            transport_binding: transport_binding.clone(),
        }])
        .unwrap(),
        mailbox_inbox_id,
    };
    ManifestGovernanceProofV1 {
        version: WireVersionV1::new(),
        manifest: DeviceManifestV1 {
            version: WireVersionV1::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        },
        governance_operations: BoundedVec::new(Vec::new()).unwrap(),
        checkpoint: None,
    }
}

fn hub_card() -> HubCardV1 {
    let account_id = AccountId::from_bytes(bytes32(1));
    let device_id = DeviceId::from_bytes(bytes32(2));
    let mailbox_inbox_id = MailboxInboxId::from_bytes(bytes32(7));
    let transport_binding = binding(account_id, device_id);
    let proof = proof(account_id, device_id, &transport_binding, mailbox_inbox_id);
    let manifest_id = proof.manifest.manifest_id;
    let proof_bytes = ManifestProofBytesV1::new(encode_canonical_body(&proof).unwrap()).unwrap();

    HubCardV1 {
        version: WireVersionV1::new(),
        unsigned: HubCardUnsignedV1 {
            version: WireVersionV1::new(),
            account_id,
            rotation_epoch: 0,
            signer_device_id: device_id,
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKeyV1::from_bytes(bytes32(5)),
            transport_binding,
            manifest_id,
            manifest_generation: 1,
            inline_manifest_proof: Some(proof_bytes),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes(bytes32(8)),
            mailbox_service_direct_addresses: BoundedVec::new(vec![
                string("127.0.0.1:2000"),
                string("127.0.0.1:3000"),
            ])
            .unwrap(),
            mailbox_service_relay_urls: BoundedVec::new(vec![
                string("https://mail-a.example"),
                string("https://mail-b.example"),
            ])
            .unwrap(),
            mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecretV1::from_bytes([9; 16]),
        },
        device_signature: Ed25519SignatureV1::from_bytes([10; 64]),
    }
}

fn signed_op(card: &HubCardV1) -> SignedOpV1 {
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: card.unsigned.account_id,
        scope_id: ScopeId::from_bytes(bytes32(30)),
        document_id: DocumentId::from_bytes(bytes32(31)),
        author_device_id: card.unsigned.signer_device_id,
        author_device_generation: card.unsigned.signer_device_generation,
        author_manifest_id: card.unsigned.manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 100,
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1, 2, 3]).unwrap(),
    };
    SignedOpV1 {
        version: WireVersionV1::new(),
        unsigned: SignedOpUnsignedV1 {
            version: WireVersionV1::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([32; 64]),
    }
}

fn packet(
    card: &HubCardV1,
    kind: PacketKindV1,
    payload_class: PayloadClassV1,
    schema_version: u16,
) -> PacketEnvelopeV1 {
    let content_type = if kind == PacketKindV1::FRIEND_REQUEST {
        FRIEND_REQUEST_CONTENT_TYPE
    } else if kind == PacketKindV1::FRIEND_DECISION {
        FRIEND_DECISION_CONTENT_TYPE
    } else {
        "application/octet-stream"
    };
    let packet_aad = PacketAadV1 {
        version: WireVersionV1::new(),
        delivery_id: DeliveryId::from_bytes([11; 16]),
        delivery_revision: 0,
        from_account: card.unsigned.account_id,
        from_device: card.unsigned.signer_device_id,
        from_device_generation: card.unsigned.signer_device_generation,
        to_account: AccountId::from_bytes(bytes32(12)),
        packet_seq: 1,
        nonce: PacketNonceV1::from_bytes([13; 24]),
        created_at_ms: 1_000,
        expires_at_ms: None,
        sender_manifest_id: card.unsigned.manifest_id,
        recipient_manifest_id: ManifestId::from_bytes(bytes32(14)),
        kind,
        content_type: ContentTypeV1::new(content_type.to_owned()).unwrap(),
        schema_version,
        payload_class,
        key_wrap_suite: KeyWrapSuiteV1::new(),
    };
    let slots = BoundedVec::new(vec![RecipientKeySlotV1 {
        target_device: DeviceId::from_bytes(bytes32(15)),
        target_device_generation: 1,
        encryption_key_id: EncryptionKeyId::from_bytes(bytes32(16)),
        hpke_enc: HpkeEncapsulationV1::from_bytes(bytes32(17)),
        wrapped_key_ciphertext: WrappedKeyCiphertextV1::from_bytes([18; 48]),
    }])
    .unwrap();
    let ciphertext = BoundedBytes::new(vec![19; 32]).unwrap();
    let packet_id = derive_packet_id(&PacketIdBodyV1 {
        version: WireVersionV1::new(),
        packet_aad: packet_aad.clone(),
        recipient_key_slots: slots.clone(),
        ciphertext: ciphertext.clone(),
    })
    .unwrap();

    PacketEnvelopeV1 {
        version: packet_aad.version,
        delivery_id: packet_aad.delivery_id,
        delivery_revision: packet_aad.delivery_revision,
        from_account: packet_aad.from_account,
        from_device: packet_aad.from_device,
        from_device_generation: packet_aad.from_device_generation,
        to_account: packet_aad.to_account,
        packet_seq: packet_aad.packet_seq,
        nonce: packet_aad.nonce,
        created_at_ms: packet_aad.created_at_ms,
        expires_at_ms: packet_aad.expires_at_ms,
        sender_manifest_id: packet_aad.sender_manifest_id,
        recipient_manifest_id: packet_aad.recipient_manifest_id,
        kind: packet_aad.kind,
        content_type: packet_aad.content_type,
        schema_version: packet_aad.schema_version,
        payload_class: packet_aad.payload_class,
        key_wrap_suite: packet_aad.key_wrap_suite,
        recipient_key_slots: slots,
        ciphertext,
        packet_id,
        device_signature: Ed25519SignatureV1::from_bytes([20; 64]),
    }
}

fn refresh_packet_id(packet: &mut PacketEnvelopeV1) {
    packet.packet_id = derive_packet_id(&packet.packet_id_body()).unwrap();
}

fn packet_v2(card: &HubCardV1, kind: PacketKindV1) -> PacketEnvelopeV1 {
    let mut packet = packet(card, kind, PayloadClassV1::INLINE, 2);
    if kind == PacketKindV1::FRIEND_REQUEST {
        packet.content_type =
            ContentTypeV1::new(FRIEND_REQUEST_CONTENT_TYPE_V2.to_owned()).unwrap();
    }
    refresh_packet_id(&mut packet);
    packet
}

#[test]
fn hub_card_round_trips_as_wire_body() {
    let card = hub_card();
    let frame = encode_v1_frame(&card).unwrap();
    assert_eq!(decode_v1_frame::<HubCardV1>(&frame).unwrap(), card);
}

#[test]
fn hub_card_rejects_noncanonical_manifest_proof() {
    let mut card = hub_card();
    card.unsigned.inline_manifest_proof = Some(BoundedBytes::new(vec![0xff]).unwrap());
    assert_eq!(
        card.unsigned.validate_shape(),
        Err(HubCardShapeError::InvalidManifestProof)
    );
}

#[test]
fn hub_card_rejects_manifest_selector_mismatch() {
    let mut card = hub_card();
    card.unsigned.manifest_generation = 2;
    assert_eq!(
        card.unsigned.validate_shape(),
        Err(HubCardShapeError::ManifestSelectorMismatch)
    );
}

#[test]
fn hub_card_rejects_duplicate_mailbox_hints() {
    let mut card = hub_card();
    card.unsigned.mailbox_service_direct_addresses =
        BoundedVec::new(vec![string("127.0.0.1:2000"), string("127.0.0.1:2000")]).unwrap();
    assert_eq!(
        card.unsigned.validate_shape(),
        Err(HubCardShapeError::MailboxDirectAddressesNotSortedUnique)
    );
}

#[test]
fn hub_card_rejects_fresh_binding_that_aliases_another_active_device() {
    let mut card = hub_card();
    let proof_bytes = card.unsigned.inline_manifest_proof.clone().unwrap();
    let mut proof =
        decode_canonical_body::<ManifestGovernanceProofV1>(proof_bytes.as_slice()).unwrap();
    let mut devices = proof.manifest.id_body.active_devices.into_inner();
    let mut other_binding = devices[0].transport_binding.clone();
    other_binding.unsigned.device_id = DeviceId::from_bytes(bytes32(22));
    other_binding.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes(bytes32(23));
    devices.push(ActiveDeviceEntryV1 {
        device_id: DeviceId::from_bytes(bytes32(22)),
        device_generation: 1,
        signing_public_key: Ed25519PublicKeyV1::from_bytes(bytes32(24)),
        encryption_public_key: X25519PublicKeyV1::from_bytes(bytes32(25)),
        transport_binding: other_binding,
    });
    proof.manifest.id_body.active_devices = BoundedVec::new(devices).unwrap();
    proof.manifest.manifest_id = derive_manifest_id(&proof.manifest.id_body).unwrap();
    card.unsigned.manifest_id = proof.manifest.manifest_id;
    card.unsigned
        .transport_binding
        .unsigned
        .addressing_generation = 2;
    card.unsigned.transport_binding.unsigned.iroh_endpoint_id =
        IrohEndpointId::from_bytes(bytes32(23));
    card.unsigned.inline_manifest_proof =
        Some(ManifestProofBytesV1::new(encode_canonical_body(&proof).unwrap()).unwrap());

    assert_eq!(
        card.unsigned.validate_shape(),
        Err(HubCardShapeError::TransportEndpointAlias)
    );
}

#[test]
fn friend_request_and_decision_round_trip() {
    let card = hub_card();
    let proof_bytes = card.unsigned.inline_manifest_proof.clone().unwrap();
    let request = FriendRequestBodyV1 {
        version: WireVersionV1::new(),
        sender_manifest_governance_proof: proof_bytes.clone(),
        packet: packet(
            &card,
            PacketKindV1::FRIEND_REQUEST,
            PayloadClassV1::INLINE,
            1,
        ),
    };
    let decision = FriendDecisionBodyV1 {
        version: WireVersionV1::new(),
        sender_manifest_governance_proof: proof_bytes,
        packet: packet(
            &card,
            PacketKindV1::FRIEND_DECISION,
            PayloadClassV1::INLINE,
            1,
        ),
    };

    assert_eq!(
        decode_v1_frame::<FriendRequestBodyV1>(&encode_v1_frame(&request).unwrap()).unwrap(),
        request
    );
    assert_eq!(
        decode_v1_frame::<FriendDecisionBodyV1>(&encode_v1_frame(&decision).unwrap()).unwrap(),
        decision
    );
}

#[test]
fn v2_friend_request_and_generic_packet_round_trip() {
    let card = hub_card();
    let proof = card.unsigned.inline_manifest_proof.clone().unwrap();
    let request = FriendRequestBodyV2 {
        version: WireVersionV2::new(),
        sender_manifest_governance_proof: proof.clone(),
        packet: packet_v2(&card, PacketKindV1::FRIEND_REQUEST),
    };
    let generic = FriendPacketBodyV2 {
        version: WireVersionV2::new(),
        sender_manifest_governance_proof: proof,
        packet: packet_v2(&card, PacketKindV1::GENERIC),
    };

    assert_eq!(
        decode_v2_frame::<FriendRequestBodyV2>(&encode_v2_frame(&request).unwrap()).unwrap(),
        request
    );
    assert_eq!(
        decode_v2_frame::<FriendPacketBodyV2>(&encode_v2_frame(&generic).unwrap()).unwrap(),
        generic
    );
}

#[test]
fn v2_friend_request_rejects_v1_packet_role() {
    let card = hub_card();
    let request = FriendRequestBodyV2 {
        version: WireVersionV2::new(),
        sender_manifest_governance_proof: card.unsigned.inline_manifest_proof.clone().unwrap(),
        packet: packet(
            &card,
            PacketKindV1::FRIEND_REQUEST,
            PayloadClassV1::INLINE,
            1,
        ),
    };
    assert_eq!(
        request.validate_shape(),
        Err(FriendOuterV2Error::PacketRoleMismatch)
    );
}

#[test]
fn friend_payloads_round_trip_and_exclude_silent_decisions() {
    let card = hub_card();
    let request = FriendRequestPayloadV1 {
        version: WireVersionV1::new(),
        request_id: FriendRequestId::from_bytes([21; 16]),
        contact_requested: signed_op(&card),
        return_hub_card: card.clone(),
        display_name: string("Alice"),
        small_avatar: Some(BoundedBytes::new(vec![22; 64]).unwrap()),
    };
    let decision = FriendDecisionPayloadV1 {
        version: WireVersionV1::new(),
        request_id: request.request_id,
        decision_kind: FriendDecisionKindV1::ACCEPTED,
        relationship_operation: signed_op(&card),
        return_hub_card: card,
    };

    let request_bytes = encode_canonical_body(&request).unwrap();
    assert_eq!(
        decode_canonical_body::<FriendRequestPayloadV1>(&request_bytes).unwrap(),
        request
    );
    let decision_bytes = encode_canonical_body(&decision).unwrap();
    assert_eq!(
        decode_canonical_body::<FriendDecisionPayloadV1>(&decision_bytes).unwrap(),
        decision
    );
    assert!(FriendDecisionKindV1::from_code(5).is_err());
}

#[test]
fn friend_request_rejects_invalid_proof_and_sender_selector() {
    let card = hub_card();
    let mut request = FriendRequestBodyV1 {
        version: WireVersionV1::new(),
        sender_manifest_governance_proof: BoundedBytes::new(vec![0xff]).unwrap(),
        packet: packet(
            &card,
            PacketKindV1::FRIEND_REQUEST,
            PayloadClassV1::INLINE,
            1,
        ),
    };
    assert_eq!(
        request.validate_shape(),
        Err(FriendShapeError::InvalidManifestProof)
    );

    request.sender_manifest_governance_proof = card.unsigned.inline_manifest_proof.clone().unwrap();
    request.packet.sender_manifest_id = ManifestId::from_bytes(bytes32(23));
    refresh_packet_id(&mut request.packet);
    assert_eq!(
        request.validate_shape(),
        Err(FriendShapeError::SenderManifestMismatch)
    );
}

#[test]
fn friend_request_rejects_wrong_packet_metadata() {
    let card = hub_card();
    let proof_bytes = card.unsigned.inline_manifest_proof.clone().unwrap();
    let cases = [
        (
            packet(&card, PacketKindV1::GENERIC, PayloadClassV1::INLINE, 1),
            FriendShapeError::UnexpectedPacketKind,
        ),
        (
            packet(
                &card,
                PacketKindV1::FRIEND_REQUEST,
                PayloadClassV1::CONTENT_REF,
                1,
            ),
            FriendShapeError::UnexpectedPayloadClass,
        ),
        (
            packet(
                &card,
                PacketKindV1::FRIEND_REQUEST,
                PayloadClassV1::INLINE,
                2,
            ),
            FriendShapeError::UnexpectedSchemaVersion,
        ),
    ];

    for (packet, expected) in cases {
        let request = FriendRequestBodyV1 {
            version: WireVersionV1::new(),
            sender_manifest_governance_proof: proof_bytes.clone(),
            packet,
        };
        assert_eq!(request.validate_shape(), Err(expected));
    }

    let mut wrong_content_type = packet(
        &card,
        PacketKindV1::FRIEND_REQUEST,
        PayloadClassV1::INLINE,
        1,
    );
    wrong_content_type.content_type =
        ContentTypeV1::new("application/octet-stream".to_owned()).unwrap();
    refresh_packet_id(&mut wrong_content_type);
    let request = FriendRequestBodyV1 {
        version: WireVersionV1::new(),
        sender_manifest_governance_proof: proof_bytes,
        packet: wrong_content_type,
    };
    assert_eq!(
        request.validate_shape(),
        Err(FriendShapeError::UnexpectedContentType)
    );
}

#[test]
fn friend_profile_fields_enforce_exact_byte_limits() {
    assert!(BoundedString::<128>::new("x".repeat(128)).is_ok());
    assert!(BoundedString::<128>::new("x".repeat(129)).is_err());
    assert!(BoundedBytes::<65_536>::new(vec![0; 65_536]).is_ok());
    assert!(BoundedBytes::<65_536>::new(vec![0; 65_537]).is_err());
}
