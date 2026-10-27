use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    control::{MailboxCommand, PairingBody},
    device_sync::{DeviceSyncBody, DeviceSyncRecord, SyncBudget, SyncHeads, SyncOpen},
    document::SyncDocumentDescriptor,
    friend::{FRIEND_REQUEST_CONTENT_TYPE, FriendRequestBody, FriendRequestPayload},
    governance::{
        DeviceAuthorizedPayload, DocumentIdBody, GovernanceEnvelope, GovernanceOpIdBody,
        GovernanceUnsigned, OperationIdBody, ScopeIdBody, SignedOp, SignedOpUnsigned,
        derive_document_id, derive_governance_op_id, derive_operation_id, derive_scope_id,
    },
    hub_card::{HubCard, HubCardUnsigned},
    ids::{
        AccountId, DeliveryId, DeviceId, FriendRequestId, IrohEndpointId, MailboxInboxId,
        ManifestId, PairingSessionId,
    },
    manifest::{
        ActiveDeviceEntry, DeviceManifest, DeviceManifestCheckpoint,
        DeviceManifestCheckpointUnsigned, DeviceRouteDirectAddresses, DeviceRouteEnvelope,
        DeviceRouteHintMode, DeviceRouteUnsigned, ManifestGovernanceProof, ManifestIdBody,
        ManifestProofBytes, RelayUrls, derive_manifest_id,
    },
    packet::{
        KeySlotAad, PacketAad, PacketEnvelope, PacketIdBody, PacketSignable, PayloadDescriptor,
        RecipientKeySlot, derive_packet_id,
    },
    receipt::{Receipt, ReceiptUnsigned},
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventBody,
        RelationshipEventIdBody, RelationshipEventUnsigned, RelationshipLaneEvents,
        RelationshipLaneProof, SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    wire::{
        CapabilitySecret, ContentType, DescriptorCarrierKind, DeviceOperationKind, DocumentKind,
        Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, GovernanceActionKind,
        HpkeEncapsulation, KeyWrapSuite, MailboxCommandCarrierKind, PacketKind, PacketNonce,
        PairingCarrierKind, PayloadClass, ReceiptStatus, RelationshipEventKind, WireVersion,
        WrappedKeyCiphertext, X25519PublicKey, derive_encryption_key_id,
    },
};

pub(super) struct FixtureGraph {
    pub(super) capability_secret: CapabilitySecret,
    pub(super) encryption_public_key: X25519PublicKey,
    pub(super) device_route_unsigned: DeviceRouteUnsigned,
    pub(super) device_route: DeviceRouteEnvelope,
    pub(super) device_authorized: DeviceAuthorizedPayload,
    pub(super) governance_id_body: GovernanceOpIdBody,
    pub(super) root_governance_unsigned: GovernanceUnsigned,
    pub(super) root_governance: GovernanceEnvelope,
    pub(super) scope_id_body: ScopeIdBody,
    pub(super) document_id_body: DocumentIdBody,
    pub(super) operation_id_body: OperationIdBody,
    pub(super) signed_op_unsigned: SignedOpUnsigned,
    pub(super) signed_op: SignedOp,
    pub(super) manifest_id_body: ManifestIdBody,
    pub(super) manifest: DeviceManifest,
    pub(super) checkpoint_unsigned: DeviceManifestCheckpointUnsigned,
    pub(super) checkpoint: DeviceManifestCheckpoint,
    pub(super) manifest_proof: ManifestGovernanceProof,
    pub(super) hub_card_unsigned: HubCardUnsigned,
    pub(super) hub_card: HubCard,
    pub(super) packet_aad: PacketAad,
    pub(super) key_slot_aad: KeySlotAad,
    pub(super) packet_id_body: PacketIdBody,
    pub(super) packet_signable: PacketSignable,
    pub(super) packet: PacketEnvelope,
    pub(super) payload_descriptor: PayloadDescriptor,
    pub(super) receipt_unsigned: ReceiptUnsigned,
    pub(super) receipt: Receipt,
    pub(super) friend_request: FriendRequestBody,
    pub(super) friend_request_payload: FriendRequestPayload,
    pub(super) device_sync: DeviceSyncBody,
    pub(super) device_sync_record: DeviceSyncRecord,
    pub(super) sync_open: SyncOpen,
    pub(super) pairing: PairingBody,
    pub(super) mailbox_command: MailboxCommand,
}

impl FixtureGraph {
    pub(super) fn new() -> Self {
        let version = WireVersion::new();
        let account_id = AccountId::from_bytes(bytes32(1));
        let device_id = DeviceId::from_bytes(bytes32(2));
        let signing_public_key = Ed25519PublicKey::from_bytes(bytes32(3));
        let encryption_public_key = X25519PublicKey::from_bytes(bytes32(4));
        let mailbox_inbox_id = MailboxInboxId::from_bytes(bytes32(5));
        let capability_secret = CapabilitySecret::from_bytes(bytes32(6));
        let recipient_account_id = AccountId::from_bytes(bytes32(22));
        let recipient_device_id = DeviceId::from_bytes(bytes32(23));
        let recipient_manifest_id = ManifestId::from_bytes(bytes32(24));
        let recipient_encryption_public_key = X25519PublicKey::from_bytes(bytes32(25));

        let device_route_unsigned = DeviceRouteUnsigned {
            ext: Default::default(),
            version,
            account_id,
            device_id,
            device_generation: 1,
            route_generation: 1,
            issued_at_ms: 1,
            expires_at_ms: 2,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new())
                .expect("empty fixture route addresses must fit"),
            relay_urls: RelayUrls::new(Vec::new()).expect("empty fixture relay URLs must fit"),
        };
        let device_route = DeviceRouteEnvelope {
            version,
            unsigned: device_route_unsigned.clone(),
            device_signature: signature_bytes(8),
        };

        let device_authorized = DeviceAuthorizedPayload {
            ext: Default::default(),
            version,
            device_id,
            device_generation: 1,
            signing_public_key,
            encryption_public_key,
            iroh_endpoint_id: IrohEndpointId::from_bytes(bytes32(7)),
        };
        let governance_id_body = GovernanceOpIdBody {
            ext: Default::default(),
            version,
            account_id,
            parents: BoundedVec::new(Vec::new()).expect("empty parents must fit"),
            logical_height: 0,
            action_kind: GovernanceActionKind::AUTHORIZE,
            action_schema_version: 1,
            action_payload: BoundedBytes::new(
                encode_canonical_body(&device_authorized)
                    .expect("fixture authorization must encode"),
            )
            .expect("fixture authorization payload must fit"),
        };
        let root_governance_unsigned = GovernanceUnsigned {
            version,
            governance_op_id: derive_governance_op_id(&governance_id_body)
                .expect("fixture governance id must derive"),
            id_body: governance_id_body.clone(),
        };
        let root_governance = GovernanceEnvelope {
            signer: hub_core::governance::GovernanceSigner::Root,
            unsigned: root_governance_unsigned.clone(),
            signature: signature_bytes(9),
        };

        let manifest_id_body = ManifestIdBody {
            ext: Default::default(),
            version,
            account_id,
            generation: 1,
            governance_heads: BoundedVec::new(vec![root_governance_unsigned.governance_op_id])
                .expect("fixture governance head must fit"),
            active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
                device_id,
                device_generation: 1,
                signing_public_key,
                encryption_public_key,
                iroh_endpoint_id: IrohEndpointId::from_bytes(bytes32(7)),
            }])
            .expect("fixture active device must fit"),
        };
        let manifest = DeviceManifest {
            version,
            manifest_id: derive_manifest_id(&manifest_id_body)
                .expect("fixture manifest id must derive"),
            id_body: manifest_id_body.clone(),
        };
        let checkpoint_unsigned = DeviceManifestCheckpointUnsigned {
            ext: Default::default(),
            version,
            account_id,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            governance_heads: manifest.id_body.governance_heads.clone(),
        };
        let checkpoint = DeviceManifestCheckpoint {
            version,
            unsigned: checkpoint_unsigned.clone(),
            root_signature: signature_bytes(10),
        };
        let manifest_proof = ManifestGovernanceProof {
            ext: Default::default(),
            version,
            manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: BoundedVec::new(vec![root_governance.clone()])
                .expect("fixture governance proof must fit"),
            checkpoint: Some(checkpoint.clone()),
        };
        let proof_bytes = ManifestProofBytes::new(
            encode_canonical_body(&manifest_proof).expect("fixture manifest proof must encode"),
        )
        .expect("fixture manifest proof must fit");

        let hub_card_unsigned = HubCardUnsigned {
            ext: Default::default(),
            version,
            account_id,
            rotation_epoch: 1,
            signer_device_id: device_id,
            signer_device_generation: 1,
            signer_public_key: signing_public_key,
            iroh_endpoint_id: IrohEndpointId::from_bytes(bytes32(7)),
            route: Some(device_route.clone()),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: Some(proof_bytes.clone()),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes(bytes32(11)),
            mailbox_service_direct_addresses: BoundedVec::new(Vec::new())
                .expect("empty mailbox addresses must fit"),
            mailbox_service_relay_urls: BoundedVec::new(Vec::new())
                .expect("empty mailbox relay URLs must fit"),
            mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([12; 16]),
        };
        let hub_card = HubCard {
            version,
            unsigned: hub_card_unsigned.clone(),
            device_signature: signature_bytes(13),
        };

        let scope_id_body = ScopeIdBody::account(account_id);
        let scope_id = derive_scope_id(&scope_id_body).expect("fixture scope id must derive");
        let document_id_body = DocumentIdBody {
            version,
            scope_id,
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        };
        let operation_id_body = OperationIdBody {
            ext: Default::default(),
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
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(vec![1]).expect("fixture operation payload must fit"),
        };
        let signed_op_unsigned = SignedOpUnsigned {
            version,
            operation_id: derive_operation_id(&operation_id_body)
                .expect("fixture operation id must derive"),
            id_body: operation_id_body.clone(),
        };
        let signed_op = SignedOp {
            version,
            unsigned: signed_op_unsigned.clone(),
            device_signature: signature_bytes(14),
        };
        let recipient_slot = RecipientKeySlot {
            target_device: recipient_device_id,
            target_device_generation: 2,
            encryption_key_id: derive_encryption_key_id(&recipient_encryption_public_key),
            hpke_enc: HpkeEncapsulation::from_bytes(bytes32(26)),
            wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([27; 48]),
        };
        let historical_packet_route = PacketRoute {
            from_account: account_id,
            from_device: device_id,
            sender_manifest_id: ManifestId::from_bytes([
                0xbb, 0x7a, 0x19, 0x17, 0x42, 0x7b, 0xe1, 0xb5, 0xe9, 0x72, 0x31, 0xb2, 0xe9, 0x8c,
                0xa0, 0x71, 0x1c, 0xcb, 0x99, 0x6f, 0x9b, 0x3b, 0xec, 0xb7, 0x0d, 0x74, 0x3a, 0xa5,
                0x3e, 0x46, 0x52, 0x02,
            ]),
            to_account: recipient_account_id,
            recipient_manifest_id,
        };
        let packet = build_packet(
            PacketKind::FRIEND_REQUEST,
            FRIEND_REQUEST_CONTENT_TYPE,
            17,
            &historical_packet_route,
            &recipient_slot,
        );
        let packet_aad = packet.packet_aad();
        let key_slot_aad = KeySlotAad::from_packet_and_slot(
            packet_aad.clone(),
            packet
                .recipient_key_slots
                .as_slice()
                .first()
                .expect("fixture slot exists"),
        );
        let packet_id_body = packet.packet_id_body();
        let packet_signable = packet.packet_signable();
        let payload_descriptor = PayloadDescriptor {
            ext: Default::default(),
            version,
            descriptor_kind: DescriptorCarrierKind::OPAQUE_DESCRIPTOR,
            schema_version: 1,
            descriptor_bytes: BoundedBytes::new(vec![2])
                .expect("fixture descriptor payload must fit"),
        };
        let receipt_unsigned = ReceiptUnsigned {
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
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 2,
            ext: Default::default(),
        };
        let receipt = Receipt {
            version,
            unsigned: receipt_unsigned.clone(),
            device_signature: signature_bytes(19),
        };

        let friend_request_packet = build_packet(
            PacketKind::FRIEND_REQUEST,
            FRIEND_REQUEST_CONTENT_TYPE,
            17,
            &PacketRoute {
                from_account: account_id,
                from_device: device_id,
                sender_manifest_id: manifest.manifest_id,
                to_account: recipient_account_id,
                recipient_manifest_id,
            },
            &recipient_slot,
        );

        let request_id = FriendRequestId::from_bytes([20; 16]);
        let requested_body = RelationshipContactRequested {
            ext: Default::default(),
            version,
            request_id,
            peer_account: recipient_account_id,
            display_name: hub_core::bounded::BoundedString::new("Peer".to_owned()).unwrap(),
            avatar_included: false,
        };
        let requested_id_body = RelationshipEventIdBody {
            ext: Default::default(),
            version,
            account_id,
            peer_account: recipient_account_id,
            author_device_id: device_id,
            author_device_generation: 1,
            author_manifest_id: manifest.manifest_id,
            lane_seq: 1,
            previous_event_id: None,
            causal_parents: RelationshipCausalParents::new(Vec::new())
                .expect("fixture relationship parents fit"),
            created_at_ms: 3,
            event_kind: RelationshipEventKind::CONTACT_REQUESTED,
            event_body: RelationshipEventBody::new(
                encode_canonical_body(&requested_body).expect("fixture relationship body encodes"),
            )
            .expect("fixture relationship body fits"),
        };
        let requested_event_id = derive_relationship_event_id(&requested_id_body)
            .expect("fixture relationship event id derives");
        let requested_event = SignedRelationshipEvent {
            version,
            unsigned: RelationshipEventUnsigned {
                version,
                event_id: requested_event_id,
                id_body: requested_id_body,
            },
            device_signature: signature_bytes(20),
        };
        let friend_request = FriendRequestBody {
            ext: Default::default(),
            version,
            authority: hub_core::sender_authority::prepare_packet_authority(
                &friend_request_packet,
                hub_core::sender_authority::ArtifactAuthorityEvidenceSource::new(
                    manifest.clone(),
                    std::sync::Arc::from(vec![root_governance.clone()]),
                    Some(proof_bytes),
                )
                .expect("fixture friend authority source must build"),
                None,
            )
            .expect("fixture friend authority carrier must build")
            .into_parts()
            .0,
            packet: friend_request_packet,
        };
        let friend_request_payload = FriendRequestPayload {
            version,
            request_id,
            proof: RelationshipLaneProofCarrier::active(RelationshipLaneProof {
                version,
                target_event_id: requested_event_id,
                events: RelationshipLaneEvents::new(vec![requested_event])
                    .expect("fixture relationship lane fits"),
            }),
            return_hub_card: hub_card.clone(),
            display_name: requested_body.display_name.clone(),
            small_avatar: None,
            ext: Default::default(),
        };

        let sync_open = SyncOpen {
            ext: Default::default(),
            version,
            account_id,
            document_id: derive_document_id(&document_id_body).expect("fixture document id"),
            document: SyncDocumentDescriptor::account(document_id_body.clone()),
            manifest_id: manifest.manifest_id,
            device_id,
            device_generation: 1,
            advertised_heads: SyncHeads::new(vec![[30; 32]]).expect("fixture sync heads"),
            budget: SyncBudget::profile_maximum(),
        };
        let device_sync_record =
            DeviceSyncRecord::from_sync_open(&sync_open).expect("fixture sync record");
        let device_sync =
            DeviceSyncBody::from_record(&device_sync_record).expect("fixture sync body");
        let pairing = PairingBody {
            ext: Default::default(),
            version,
            control_kind: PairingCarrierKind::PRE_AUTHORIZATION,
            session_id: PairingSessionId::from_bytes([21; 16]),
            expires_at_ms: 3,
            schema_version: 1,
            payload: BoundedBytes::new(vec![4]).expect("fixture pairing payload must fit"),
        };
        let mailbox_command = MailboxCommand {
            ext: Default::default(),
            version,
            command_kind: MailboxCommandCarrierKind::OPAQUE_PAYLOAD,
            schema_version: 1,
            payload: BoundedBytes::new(vec![5]).expect("fixture mailbox payload must fit"),
        };

        Self {
            capability_secret,
            encryption_public_key,
            device_route_unsigned,
            device_route,
            device_authorized,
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
    kind: PacketKind,
    content_type: &str,
    marker: u8,
    route: &PacketRoute,
    recipient_slot: &RecipientKeySlot,
) -> PacketEnvelope {
    let packet_aad = PacketAad {
        ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([marker; 16]),
        delivery_revision: 1,
        from_account: route.from_account,
        from_device: route.from_device,
        from_device_generation: 1,
        to_account: route.to_account,
        packet_seq: u64::from(marker),
        nonce: PacketNonce::from_bytes([marker; 24]),
        created_at_ms: 1,
        expires_at_ms: None,
        sender_manifest_id: route.sender_manifest_id,
        recipient_manifest_id: route.recipient_manifest_id,
        kind,
        content_type: ContentType::new(content_type.to_owned())
            .expect("fixture content type must fit"),
        schema_version: 1,
        payload_class: PayloadClass::INLINE,
        key_wrap_suite: KeyWrapSuite::new(),
    };
    let recipient_key_slots =
        BoundedVec::new(vec![recipient_slot.clone()]).expect("fixture recipient slot must fit");
    let ciphertext =
        BoundedBytes::new(vec![marker; 16]).expect("fixture packet ciphertext must fit");
    let packet_id = derive_packet_id(&PacketIdBody {
        version: WireVersion::new(),
        packet_aad: packet_aad.clone(),
        recipient_key_slots: recipient_key_slots.clone(),
        ciphertext: ciphertext.clone(),
    })
    .expect("fixture packet id must derive");

    PacketEnvelope {
        aad_ext: Default::default(),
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

const fn bytes32(value: u8) -> [u8; 32] {
    [value; 32]
}

const fn signature_bytes(value: u8) -> Ed25519Signature {
    Ed25519Signature::from_bytes([value; 64])
}
