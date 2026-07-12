use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::encode_canonical_body,
    control::{DeviceSyncBodyV1, MailboxCommand, PairingBodyV1},
    device_sync::{
        DeviceSyncRecordPayloadV1, DeviceSyncRecordV1, SyncBudgetV1, SyncHeadsV1, SyncOpenV1,
    },
    friend::{
        FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendRequestBody, FriendRequestPayload,
    },
    governance::{
        DeviceAuthorizedPayloadV1, DeviceRevokedPayloadV1, DocumentIdBodyV1, GovernanceOpIdBodyV1,
        OperationIdBodyV1, RootGovernanceEnvelopeV1, RootGovernanceUnsignedV1, ScopeIdBodyV1,
        SignedOpUnsignedV1, SignedOpV1, derive_document_id, derive_governance_op_id,
        derive_operation_id, derive_scope_id,
    },
    hub_card::{HubCardUnsignedV1, HubCardV1},
    ids::{
        AccountId, DeliveryId, DeviceId, FriendRequestId, IrohEndpointId, MailboxInboxId,
        ManifestId, PairingSessionId,
    },
    manifest::{
        ActiveDeviceEntryV1, DeviceManifestCheckpointUnsignedV1, DeviceManifestCheckpointV1,
        DeviceManifestV1, ManifestGovernanceProofV1, ManifestIdBodyV1, ManifestProofBytesV1,
        TransportBindingUnsignedV1, TransportBindingV1, derive_manifest_id,
    },
    packet::{
        KeySlotAadV1, PacketAadV1, PacketEnvelopeV1, PacketIdBodyV1, PacketSignableV1,
        PayloadDescriptorV1, RecipientKeySlotV1, derive_packet_id,
    },
    receipt::{ReceiptUnsignedV1, ReceiptV1},
    relationship::{
        RelationshipCausalParentsV1, RelationshipContactRequestedV1, RelationshipEventBodyV1,
        RelationshipEventIdBodyV1, RelationshipEventUnsignedV1, RelationshipLaneEventsV1,
        RelationshipLaneProofV1, SignedRelationshipEventV1, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrierV2,
    wire::{
        CapabilitySecretV1, ContentTypeV1, DescriptorCarrierKindV1, DeviceOperationKindV1,
        DeviceSyncCarrierKindV1, DeviceSyncRecordKindV1, DocumentKindV1, Ed25519PublicKeyV1,
        Ed25519SignatureV1, FriendSubmissionSecretV1, GovernanceActionKindV1, HpkeEncapsulationV1,
        KeyWrapSuiteV1, MailboxCommandCarrierKind, PacketKindV1, PacketNonceV1,
        PairingCarrierKindV1, PayloadClassV1, ReceiptStatusV1, RelationshipEventKindV1,
        WireVersionV1, WrappedKeyCiphertextV1, X25519PublicKeyV1, derive_encryption_key_id,
    },
};

pub(super) struct FixtureGraph {
    pub(super) capability_secret: CapabilitySecretV1,
    pub(super) encryption_public_key: X25519PublicKeyV1,
    pub(super) transport_binding_unsigned: TransportBindingUnsignedV1,
    pub(super) transport_binding: TransportBindingV1,
    pub(super) device_authorized: DeviceAuthorizedPayloadV1,
    pub(super) device_revoked: DeviceRevokedPayloadV1,
    pub(super) governance_id_body: GovernanceOpIdBodyV1,
    pub(super) root_governance_unsigned: RootGovernanceUnsignedV1,
    pub(super) root_governance: RootGovernanceEnvelopeV1,
    pub(super) scope_id_body: ScopeIdBodyV1,
    pub(super) document_id_body: DocumentIdBodyV1,
    pub(super) operation_id_body: OperationIdBodyV1,
    pub(super) signed_op_unsigned: SignedOpUnsignedV1,
    pub(super) signed_op: SignedOpV1,
    pub(super) manifest_id_body: ManifestIdBodyV1,
    pub(super) manifest: DeviceManifestV1,
    pub(super) checkpoint_unsigned: DeviceManifestCheckpointUnsignedV1,
    pub(super) checkpoint: DeviceManifestCheckpointV1,
    pub(super) manifest_proof: ManifestGovernanceProofV1,
    pub(super) hub_card_unsigned: HubCardUnsignedV1,
    pub(super) hub_card: HubCardV1,
    pub(super) packet_aad: PacketAadV1,
    pub(super) key_slot_aad: KeySlotAadV1,
    pub(super) packet_id_body: PacketIdBodyV1,
    pub(super) packet_signable: PacketSignableV1,
    pub(super) packet: PacketEnvelopeV1,
    pub(super) payload_descriptor: PayloadDescriptorV1,
    pub(super) receipt_unsigned: ReceiptUnsignedV1,
    pub(super) receipt: ReceiptV1,
    pub(super) friend_request: FriendRequestBody,
    pub(super) friend_request_payload: FriendRequestPayload,
    pub(super) device_sync: DeviceSyncBodyV1,
    pub(super) device_sync_record: DeviceSyncRecordV1,
    pub(super) sync_open: SyncOpenV1,
    pub(super) pairing: PairingBodyV1,
    pub(super) mailbox_command: MailboxCommand,
}

impl FixtureGraph {
    pub(super) fn new() -> Self {
        let version = WireVersionV1::new();
        let account_id = AccountId::from_bytes(bytes32(1));
        let device_id = DeviceId::from_bytes(bytes32(2));
        let signing_public_key = Ed25519PublicKeyV1::from_bytes(bytes32(3));
        let encryption_public_key = X25519PublicKeyV1::from_bytes(bytes32(4));
        let mailbox_inbox_id = MailboxInboxId::from_bytes(bytes32(5));
        let capability_secret = CapabilitySecretV1::from_bytes(bytes32(6));
        let recipient_account_id = AccountId::from_bytes(bytes32(22));
        let recipient_device_id = DeviceId::from_bytes(bytes32(23));
        let recipient_manifest_id = ManifestId::from_bytes(bytes32(24));
        let recipient_encryption_public_key = X25519PublicKeyV1::from_bytes(bytes32(25));

        let transport_binding_unsigned = TransportBindingUnsignedV1 {
            version,
            account_id,
            device_id,
            device_generation: 1,
            iroh_endpoint_id: IrohEndpointId::from_bytes(bytes32(7)),
            addressing_generation: 1,
            direct_addresses: BoundedVec::new(vec![bounded_string("127.0.0.1:1")])
                .expect("fixture direct address must fit"),
            relay_urls: BoundedVec::new(vec![bounded_string("https://relay.example")])
                .expect("fixture relay URL must fit"),
        };
        let transport_binding = TransportBindingV1 {
            version,
            unsigned: transport_binding_unsigned.clone(),
            device_signature: signature_bytes(8),
        };

        let device_authorized = DeviceAuthorizedPayloadV1 {
            version,
            device_id,
            device_generation: 1,
            signing_public_key,
            encryption_public_key,
            initial_transport_binding: transport_binding.clone(),
            mailbox_inbox_id,
        };
        let governance_id_body = GovernanceOpIdBodyV1 {
            version,
            account_id,
            parents: BoundedVec::new(Vec::new()).expect("empty parents must fit"),
            logical_height: 0,
            action_kind: GovernanceActionKindV1::AUTHORIZE,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(
                encode_canonical_body(&device_authorized)
                    .expect("fixture authorization must encode"),
            )
            .expect("fixture authorization payload must fit"),
        };
        let root_governance_unsigned = RootGovernanceUnsignedV1 {
            version,
            governance_op_id: derive_governance_op_id(&governance_id_body)
                .expect("fixture governance id must derive"),
            id_body: governance_id_body.clone(),
        };
        let root_governance = RootGovernanceEnvelopeV1 {
            version,
            unsigned: root_governance_unsigned.clone(),
            root_signature: signature_bytes(9),
        };

        let manifest_id_body = ManifestIdBodyV1 {
            version,
            account_id,
            generation: 1,
            governance_heads: BoundedVec::new(vec![root_governance_unsigned.governance_op_id])
                .expect("fixture governance head must fit"),
            active_devices: BoundedVec::new(vec![ActiveDeviceEntryV1 {
                device_id,
                device_generation: 1,
                signing_public_key,
                encryption_public_key,
                transport_binding: transport_binding.clone(),
            }])
            .expect("fixture active device must fit"),
            mailbox_inbox_id,
        };
        let manifest = DeviceManifestV1 {
            version,
            manifest_id: derive_manifest_id(&manifest_id_body)
                .expect("fixture manifest id must derive"),
            id_body: manifest_id_body.clone(),
        };
        let checkpoint_unsigned = DeviceManifestCheckpointUnsignedV1 {
            version,
            account_id,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            governance_heads: manifest.id_body.governance_heads.clone(),
        };
        let checkpoint = DeviceManifestCheckpointV1 {
            version,
            unsigned: checkpoint_unsigned.clone(),
            root_signature: signature_bytes(10),
        };
        let manifest_proof = ManifestGovernanceProofV1 {
            version,
            manifest: manifest.clone(),
            governance_operations: BoundedVec::new(vec![root_governance.clone()])
                .expect("fixture governance proof must fit"),
            checkpoint: Some(checkpoint.clone()),
        };
        let proof_bytes = ManifestProofBytesV1::new(
            encode_canonical_body(&manifest_proof).expect("fixture manifest proof must encode"),
        )
        .expect("fixture manifest proof must fit");

        let hub_card_unsigned = HubCardUnsignedV1 {
            version,
            account_id,
            rotation_epoch: 1,
            signer_device_id: device_id,
            signer_device_generation: 1,
            signer_public_key: signing_public_key,
            transport_binding: transport_binding.clone(),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(proof_bytes.clone()),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes(bytes32(11)),
            mailbox_service_direct_addresses: BoundedVec::new(Vec::new())
                .expect("empty mailbox addresses must fit"),
            mailbox_service_relay_urls: BoundedVec::new(Vec::new())
                .expect("empty mailbox relay URLs must fit"),
            mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecretV1::from_bytes([12; 16]),
        };
        let hub_card = HubCardV1 {
            version,
            unsigned: hub_card_unsigned.clone(),
            device_signature: signature_bytes(13),
        };

        let scope_id_body = ScopeIdBodyV1::account(account_id);
        let scope_id = derive_scope_id(&scope_id_body).expect("fixture scope id must derive");
        let document_id_body = DocumentIdBodyV1 {
            version,
            scope_id,
            document_kind: DocumentKindV1::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        };
        let operation_id_body = OperationIdBodyV1 {
            version,
            account_id,
            scope_id,
            document_id: derive_document_id(&document_id_body)
                .expect("fixture document id must derive"),
            author_device_id: device_id,
            author_device_generation: 1,
            author_manifest_id: manifest.manifest_id,
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: 1,
            carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(vec![1]).expect("fixture operation payload must fit"),
        };
        let signed_op_unsigned = SignedOpUnsignedV1 {
            version,
            operation_id: derive_operation_id(&operation_id_body)
                .expect("fixture operation id must derive"),
            id_body: operation_id_body.clone(),
        };
        let signed_op = SignedOpV1 {
            version,
            unsigned: signed_op_unsigned.clone(),
            device_signature: signature_bytes(14),
        };
        let device_revoked = DeviceRevokedPayloadV1 {
            version,
            device_id,
            device_generation: 1,
            frozen_seq: signed_op_unsigned.id_body.source_seq,
            frozen_head: Some(signed_op_unsigned.operation_id),
        };

        let recipient_slot = RecipientKeySlotV1 {
            target_device: recipient_device_id,
            target_device_generation: 2,
            encryption_key_id: derive_encryption_key_id(&recipient_encryption_public_key),
            hpke_enc: HpkeEncapsulationV1::from_bytes(bytes32(26)),
            wrapped_key_ciphertext: WrappedKeyCiphertextV1::from_bytes([27; 48]),
        };
        let packet_route = PacketRoute {
            from_account: account_id,
            from_device: device_id,
            sender_manifest_id: manifest.manifest_id,
            to_account: recipient_account_id,
            recipient_manifest_id,
        };
        let packet = build_packet(
            PacketKindV1::FRIEND_REQUEST,
            FRIEND_REQUEST_CONTENT_TYPE,
            17,
            &packet_route,
            &recipient_slot,
        );
        let packet_aad = packet.packet_aad();
        let key_slot_aad = KeySlotAadV1::from_packet_and_slot(
            packet_aad.clone(),
            packet
                .recipient_key_slots
                .as_slice()
                .first()
                .expect("fixture slot exists"),
        );
        let packet_id_body = packet.packet_id_body();
        let packet_signable = packet.packet_signable();
        let payload_descriptor = PayloadDescriptorV1 {
            version,
            descriptor_kind: DescriptorCarrierKindV1::OPAQUE_DESCRIPTOR,
            schema_version: 1,
            descriptor_bytes: BoundedBytes::new(vec![2])
                .expect("fixture descriptor payload must fit"),
        };
        let receipt_unsigned = ReceiptUnsignedV1 {
            version,
            delivery_id: packet.delivery_id,
            delivery_revision: packet.delivery_revision,
            packet_id: packet.packet_id,
            sender_account: account_id,
            receiver_account: recipient_account_id,
            receiving_device: recipient_device_id,
            receiving_device_generation: 2,
            recipient_manifest_id,
            receipt_seq: 1,
            status: ReceiptStatusV1::RECEIVED,
            received_at_ms: 2,
        };
        let receipt = ReceiptV1 {
            version,
            unsigned: receipt_unsigned.clone(),
            device_signature: signature_bytes(19),
        };

        let request_id = FriendRequestId::from_bytes([20; 16]);
        let requested_body = RelationshipContactRequestedV1 {
            version,
            request_id,
            peer_account: recipient_account_id,
        };
        let requested_id_body = RelationshipEventIdBodyV1 {
            version,
            account_id,
            peer_account: recipient_account_id,
            author_device_id: device_id,
            author_device_generation: 1,
            author_manifest_id: manifest.manifest_id,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParentsV1::new(Vec::new())
                .expect("fixture relationship parents fit"),
            created_at_ms: 3,
            event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
            event_body: RelationshipEventBodyV1::new(
                encode_canonical_body(&requested_body).expect("fixture relationship body encodes"),
            )
            .expect("fixture relationship body fits"),
        };
        let requested_event_id = derive_relationship_event_id(&requested_id_body)
            .expect("fixture relationship event id derives");
        let requested_event = SignedRelationshipEventV1 {
            version,
            unsigned: RelationshipEventUnsignedV1 {
                version,
                event_id: requested_event_id,
                id_body: requested_id_body,
            },
            device_signature: signature_bytes(20),
        };
        let friend_request = FriendRequestBody {
            version,
            sender_manifest_governance_proof: proof_bytes,
            packet: packet.clone(),
        };
        let friend_request_payload = FriendRequestPayload {
            version,
            request_id,
            proof: RelationshipLaneProofCarrierV2::active(RelationshipLaneProofV1 {
                version,
                target_event_id: requested_event_id,
                events: RelationshipLaneEventsV1::new(vec![requested_event])
                    .expect("fixture relationship lane fits"),
            }),
            return_hub_card: hub_card.clone(),
            display_name: FriendDisplayName::new("A".to_owned())
                .expect("fixture display name fits"),
            small_avatar: None,
        };

        let sync_open = SyncOpenV1 {
            version,
            account_id,
            document_id: derive_document_id(&document_id_body).expect("fixture document id"),
            document: document_id_body.clone(),
            manifest_id: manifest.manifest_id,
            device_id,
            device_generation: 1,
            advertised_heads: SyncHeadsV1::new(vec![[30; 32]]).expect("fixture sync heads"),
            budget: SyncBudgetV1::profile_maximum(),
        };
        let device_sync_record = DeviceSyncRecordV1 {
            version,
            record_kind: DeviceSyncRecordKindV1::SYNC_OPEN,
            schema_version: 1,
            payload: DeviceSyncRecordPayloadV1::new(
                encode_canonical_body(&sync_open).expect("fixture sync open"),
            )
            .expect("fixture sync record payload"),
        };
        let device_sync = DeviceSyncBodyV1 {
            version,
            control_kind: DeviceSyncCarrierKindV1::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: BoundedBytes::new(
                encode_canonical_body(&device_sync_record).expect("fixture sync record"),
            )
            .expect("fixture sync payload must fit"),
        };
        let pairing = PairingBodyV1 {
            version,
            control_kind: PairingCarrierKindV1::OPAQUE_PAYLOAD,
            session_id: PairingSessionId::from_bytes([21; 16]),
            expires_at_ms: 3,
            schema_version: 1,
            payload: BoundedBytes::new(vec![4]).expect("fixture pairing payload must fit"),
        };
        let mailbox_command = MailboxCommand {
            version,
            command_kind: MailboxCommandCarrierKind::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: BoundedBytes::new(vec![5]).expect("fixture mailbox payload must fit"),
        };

        Self {
            capability_secret,
            encryption_public_key,
            transport_binding_unsigned,
            transport_binding,
            device_authorized,
            device_revoked,
            governance_id_body,
            root_governance_unsigned,
            root_governance,
            scope_id_body,
            document_id_body,
            operation_id_body,
            signed_op_unsigned,
            signed_op,
            manifest_id_body,
            manifest,
            checkpoint_unsigned,
            checkpoint,
            manifest_proof,
            hub_card_unsigned,
            hub_card,
            packet_aad,
            key_slot_aad,
            packet_id_body,
            packet_signable,
            packet,
            payload_descriptor,
            receipt_unsigned,
            receipt,
            friend_request,
            friend_request_payload,
            device_sync,
            device_sync_record,
            sync_open,
            pairing,
            mailbox_command,
        }
    }
}

struct PacketRoute {
    from_account: AccountId,
    from_device: DeviceId,
    sender_manifest_id: ManifestId,
    to_account: AccountId,
    recipient_manifest_id: ManifestId,
}

fn build_packet(
    kind: PacketKindV1,
    content_type: &str,
    marker: u8,
    route: &PacketRoute,
    recipient_slot: &RecipientKeySlotV1,
) -> PacketEnvelopeV1 {
    let packet_aad = PacketAadV1 {
        version: WireVersionV1::new(),
        delivery_id: DeliveryId::from_bytes([marker; 16]),
        delivery_revision: 1,
        from_account: route.from_account,
        from_device: route.from_device,
        from_device_generation: 1,
        to_account: route.to_account,
        packet_seq: u64::from(marker),
        nonce: PacketNonceV1::from_bytes([marker; 24]),
        created_at_ms: 1,
        expires_at_ms: None,
        sender_manifest_id: route.sender_manifest_id,
        recipient_manifest_id: route.recipient_manifest_id,
        kind,
        content_type: ContentTypeV1::new(content_type.to_owned())
            .expect("fixture content type must fit"),
        schema_version: 1,
        payload_class: PayloadClassV1::INLINE,
        key_wrap_suite: KeyWrapSuiteV1::new(),
    };
    let recipient_key_slots =
        BoundedVec::new(vec![recipient_slot.clone()]).expect("fixture recipient slot must fit");
    let ciphertext =
        BoundedBytes::new(vec![marker; 16]).expect("fixture packet ciphertext must fit");
    let packet_id = derive_packet_id(&PacketIdBodyV1 {
        version: WireVersionV1::new(),
        packet_aad: packet_aad.clone(),
        recipient_key_slots: recipient_key_slots.clone(),
        ciphertext: ciphertext.clone(),
    })
    .expect("fixture packet id must derive");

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
        recipient_key_slots,
        ciphertext,
        packet_id,
        device_signature: signature_bytes(marker),
    }
}

fn bounded_string<const N: usize>(value: &str) -> BoundedString<N> {
    BoundedString::new(value.to_owned()).expect("fixture string must fit")
}

const fn bytes32(value: u8) -> [u8; 32] {
    [value; 32]
}

const fn signature_bytes(value: u8) -> Ed25519SignatureV1 {
    Ed25519SignatureV1::from_bytes([value; 64])
}
