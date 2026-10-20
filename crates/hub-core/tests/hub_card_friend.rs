#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    audio::AUDIO_OFFER_CONTENT_TYPE,
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalWireError, decode_canonical_body, decode_wire_frame,
        encode_wire_frame,
    },
    content::CONTENT_OFFER_CONTENT_TYPE,
    friend::{
        FRIEND_DECISION_CONTENT_TYPE, FRIEND_REQUEST_CONTENT_TYPE, FriendCarrierError,
        FriendDecisionBody, FriendPacketBody, FriendRequestBody,
    },
    hub_card::{HubCard, HubCardShapeError, HubCardUnsigned},
    ids::{
        AccountId, DeliveryId, DeviceId, EncryptionKeyId, GovernanceOpId, IrohEndpointId,
        MailboxInboxId, ManifestAuthorityEvidenceSetHash, ManifestId,
    },
    limits::{ABSOLUTE_FRAME_BODY_BYTES, FRIEND_DECISION_BODY_BYTES, FRIEND_REQUEST_BODY_BYTES},
    manifest::{
        ActiveDeviceEntry, DeviceManifest, ManifestGovernanceProof, ManifestIdBody,
        ManifestProofBytes, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
        ManifestAuthorityCommitment, ManifestAuthoritySubject,
        derive_manifest_authority_binding_id,
    },
    message::MessageType,
    packet::{PacketAad, PacketEnvelope, PacketIdBody, RecipientKeySlot, derive_packet_id},
    sender_authority::{ArtifactAuthorityCarrier, ArtifactAuthorityEvidence, ArtifactSubject},
    wire::{
        ContentType, Ed25519PublicKey, Ed25519Signature, FriendSubmissionSecret, HpkeEncapsulation,
        KeyWrapSuite, PacketKind, PacketNonce, PayloadClass, WireVersion, WrappedKeyCiphertext,
        X25519PublicKey,
    },
};

fn bytes32(value: u8) -> [u8; 32] {
    [value; 32]
}

fn string<const N: usize>(value: &str) -> BoundedString<N> {
    BoundedString::new(value.to_owned()).unwrap()
}

fn authority(packet: &PacketEnvelope) -> ArtifactAuthorityCarrier {
    let unsigned = ManifestAuthorityBindingUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        subject: ManifestAuthoritySubject::Packet(packet.packet_id),
        signer_device_id: packet.from_device,
        signer_device_generation: packet.from_device_generation,
        commitment: ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: packet.from_account,
            target_manifest_id: packet.sender_manifest_id,
            target_manifest_generation: 1,
            target_governance_heads: BoundedVec::new(vec![GovernanceOpId::from_bytes([29; 32])])
                .unwrap(),
            evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([30; 32]),
            operation_count: 1,
            aggregate_closure_byte_count: 1,
        },
    };
    let legacy = ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding: ManifestAuthorityBinding {
            version: WireVersion::new(),
            binding_id: derive_manifest_authority_binding_id(&unsigned).unwrap(),
            unsigned,
            device_signature: Ed25519Signature::from_bytes([31; 64]),
        },
        inline_manifest_proof: None,
    };
    ArtifactAuthorityCarrier {
        version: WireVersion::new(),
        subject: ArtifactSubject::packet(packet.packet_id),
        historical_evidence_ref: 0,
        current: None,
        evidence: BoundedVec::new(vec![ArtifactAuthorityEvidence {
            version: WireVersion::new(),
            commitment: legacy.binding.unsigned.commitment,
            inline_manifest_proof: legacy.inline_manifest_proof,
        }])
        .unwrap(),
    }
}

fn endpoint() -> IrohEndpointId {
    IrohEndpointId::from_bytes(bytes32(3))
}

fn proof(
    account_id: AccountId,
    device_id: DeviceId,
    mailbox_inbox_id: MailboxInboxId,
) -> ManifestGovernanceProof {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: BoundedVec::<GovernanceOpId, 32>::new(Vec::new()).unwrap(),
        active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
            device_id,
            device_generation: 1,
            signing_public_key: Ed25519PublicKey::from_bytes(bytes32(5)),
            encryption_public_key: X25519PublicKey::from_bytes(bytes32(6)),
            iroh_endpoint_id: endpoint(),
        }])
        .unwrap(),
        mailbox_inbox_id,
    };
    ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        },
        governance_operations: BoundedVec::new(Vec::new()).unwrap(),
        checkpoint: None,
    }
}

fn hub_card() -> HubCard {
    let account_id = AccountId::from_bytes(bytes32(1));
    let device_id = DeviceId::from_bytes(bytes32(2));
    let mailbox_inbox_id = MailboxInboxId::from_bytes(bytes32(7));
    let proof = proof(account_id, device_id, mailbox_inbox_id);
    let manifest_id = proof.manifest.manifest_id;
    let proof_bytes = ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();

    HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            rotation_epoch: 0,
            signer_device_id: device_id,
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes(bytes32(5)),
            iroh_endpoint_id: endpoint(),
            route: None,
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
            friend_submission_secret: FriendSubmissionSecret::from_bytes([9; 16]),
        },
        device_signature: Ed25519Signature::from_bytes([10; 64]),
    }
}

fn packet(
    card: &HubCard,
    kind: PacketKind,
    payload_class: PayloadClass,
    schema_version: u16,
) -> PacketEnvelope {
    let content_type = if kind == PacketKind::FRIEND_REQUEST {
        FRIEND_REQUEST_CONTENT_TYPE
    } else if kind == PacketKind::FRIEND_DECISION {
        FRIEND_DECISION_CONTENT_TYPE
    } else {
        "application/octet-stream"
    };
    let packet_aad = PacketAad {
        ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([11; 16]),
        delivery_revision: 0,
        from_account: card.unsigned.account_id,
        from_device: card.unsigned.signer_device_id,
        from_device_generation: card.unsigned.signer_device_generation,
        to_account: AccountId::from_bytes(bytes32(12)),
        packet_seq: 1,
        nonce: PacketNonce::from_bytes([13; 24]),
        created_at_ms: 1_000,
        expires_at_ms: None,
        sender_manifest_id: card.unsigned.manifest_id,
        recipient_manifest_id: ManifestId::from_bytes(bytes32(14)),
        kind,
        content_type: ContentType::new(content_type.to_owned()).unwrap(),
        schema_version,
        payload_class,
        key_wrap_suite: KeyWrapSuite::new(),
    };
    let slots = BoundedVec::new(vec![RecipientKeySlot {
        target_device: DeviceId::from_bytes(bytes32(15)),
        target_device_generation: 1,
        encryption_key_id: EncryptionKeyId::from_bytes(bytes32(16)),
        hpke_enc: HpkeEncapsulation::from_bytes(bytes32(17)),
        wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([18; 48]),
    }])
    .unwrap();
    let ciphertext = BoundedBytes::new(vec![19; 32]).unwrap();
    let packet_id = derive_packet_id(&PacketIdBody {
        version: WireVersion::new(),
        packet_aad: packet_aad.clone(),
        recipient_key_slots: slots.clone(),
        ciphertext: ciphertext.clone(),
    })
    .unwrap();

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
        recipient_key_slots: slots,
        ciphertext,
        packet_id,
        device_signature: Ed25519Signature::from_bytes([20; 64]),
    }
}

fn refresh_packet_id(packet: &mut PacketEnvelope) {
    packet.packet_id = derive_packet_id(&packet.packet_id_body()).unwrap();
}

fn friend_packet(card: &HubCard, kind: PacketKind) -> PacketEnvelope {
    let mut packet = packet(card, kind, PayloadClass::INLINE, 1);
    if kind == PacketKind::FRIEND_REQUEST {
        packet.content_type = ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap();
    }
    refresh_packet_id(&mut packet);
    packet
}

#[test]
fn hub_card_round_trips_as_wire_body() {
    let card = hub_card();
    let frame = encode_wire_frame(&card).unwrap();
    assert_eq!(decode_wire_frame::<HubCard>(&frame).unwrap(), card);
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
fn hub_card_rejects_endpoint_substitution_from_another_active_device() {
    let mut card = hub_card();
    let proof_bytes = card.unsigned.inline_manifest_proof.clone().unwrap();
    let mut proof =
        decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice()).unwrap();
    let mut devices = proof.manifest.id_body.active_devices.into_inner();
    devices.push(ActiveDeviceEntry {
        device_id: DeviceId::from_bytes(bytes32(22)),
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes(bytes32(24)),
        encryption_public_key: X25519PublicKey::from_bytes(bytes32(25)),
        iroh_endpoint_id: IrohEndpointId::from_bytes(bytes32(23)),
    });
    proof.manifest.id_body.active_devices = BoundedVec::new(devices).unwrap();
    proof.manifest.manifest_id = derive_manifest_id(&proof.manifest.id_body).unwrap();
    card.unsigned.manifest_id = proof.manifest.manifest_id;
    card.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes(bytes32(23));
    card.unsigned.inline_manifest_proof =
        Some(ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap());

    assert_eq!(
        card.unsigned.validate_shape(),
        Err(HubCardShapeError::SignerManifestMismatch)
    );
}

#[test]
fn friend_request_and_generic_packet_round_trip() {
    let card = hub_card();
    let request_packet = friend_packet(&card, PacketKind::FRIEND_REQUEST);
    let request = FriendRequestBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority(&request_packet),
        packet: request_packet,
    };
    let generic_packet = friend_packet(&card, PacketKind::GENERIC);
    let generic = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority(&generic_packet),
        packet: generic_packet,
    };
    encode_canonical_body(&request).unwrap();
    encode_canonical_body(&generic).unwrap();

    assert_eq!(
        decode_wire_frame::<FriendRequestBody>(&encode_wire_frame(&request).unwrap()).unwrap(),
        request
    );
    assert_eq!(
        decode_wire_frame::<FriendPacketBody>(&encode_wire_frame(&generic).unwrap()).unwrap(),
        generic
    );
}

#[test]
fn friend_body_rejects_historical_authority_tuple_mismatch() {
    let card = hub_card();
    let packet = friend_packet(&card, PacketKind::FRIEND_REQUEST);
    let mut body = FriendRequestBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority(&packet),
        packet,
    };
    let mut evidence = body.authority.evidence.into_inner();
    evidence[0].commitment.account_id = AccountId::from_bytes(bytes32(99));
    body.authority.evidence = BoundedVec::new(evidence).unwrap();
    assert_eq!(
        body.validate_shape(),
        Err(FriendCarrierError::ManifestMismatch)
    );
}

#[test]
fn friend_decision_outer_limit_matches_request_shape_and_frame_mapping() {
    let card = hub_card();
    let packet = friend_packet(&card, PacketKind::FRIEND_DECISION);
    let decision = FriendDecisionBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority(&packet),
        packet,
    };
    encode_canonical_body(&decision).unwrap();

    assert_eq!(FRIEND_DECISION_BODY_BYTES, FRIEND_REQUEST_BODY_BYTES);
    assert_eq!(
        FriendDecisionBody::MAX_BODY_BYTES,
        FRIEND_DECISION_BODY_BYTES
    );
    const { assert!(FRIEND_DECISION_BODY_BYTES <= ABSOLUTE_FRAME_BODY_BYTES) };
    assert_eq!(
        hub_core::limits::max_body_bytes(MessageType::FriendDecision),
        FRIEND_DECISION_BODY_BYTES
    );
    assert_eq!(
        decode_wire_frame::<FriendDecisionBody>(&encode_wire_frame(&decision).unwrap()).unwrap(),
        decision
    );
    assert!(matches!(
        decode_canonical_body::<FriendDecisionBody>(&vec![0; FRIEND_DECISION_BODY_BYTES + 1]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}

#[test]
fn content_offer_friend_packet_requires_content_reference_class() {
    let card = hub_card();
    let mut packet = friend_packet(&card, PacketKind::GENERIC);
    packet.content_type = ContentType::new(CONTENT_OFFER_CONTENT_TYPE.to_owned()).unwrap();
    packet.payload_class = PayloadClass::CONTENT_REF;
    refresh_packet_id(&mut packet);
    let mut body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority(&packet),
        packet,
    };
    assert!(body.validate_shape().is_ok());

    body.packet.payload_class = PayloadClass::INLINE;
    refresh_packet_id(&mut body.packet);
    assert_eq!(
        body.validate_shape(),
        Err(FriendCarrierError::PacketRoleMismatch)
    );
}

#[test]
fn audio_control_friend_packet_requires_session_control_class() {
    let card = hub_card();
    let mut packet = friend_packet(&card, PacketKind::GENERIC);
    packet.content_type = ContentType::new(AUDIO_OFFER_CONTENT_TYPE.to_owned()).unwrap();
    packet.payload_class = PayloadClass::SESSION_CONTROL;
    refresh_packet_id(&mut packet);
    let mut body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority(&packet),
        packet,
    };
    assert!(body.validate_shape().is_ok());

    body.packet.payload_class = PayloadClass::INLINE;
    refresh_packet_id(&mut body.packet);
    assert_eq!(
        body.validate_shape(),
        Err(FriendCarrierError::PacketRoleMismatch)
    );
}

#[test]
fn friend_request_rejects_wrong_packet_role() {
    let card = hub_card();
    let packet = packet(&card, PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, 2);
    let request = FriendRequestBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority(&packet),
        packet,
    };
    assert_eq!(
        request.validate_shape(),
        Err(FriendCarrierError::PacketRoleMismatch)
    );
}

#[test]
fn friend_profile_fields_enforce_exact_byte_limits() {
    assert!(BoundedString::<128>::new("x".repeat(128)).is_ok());
    assert!(BoundedString::<128>::new("x".repeat(129)).is_err());
    assert!(BoundedBytes::<65_536>::new(vec![0; 65_536]).is_ok());
    assert!(BoundedBytes::<65_536>::new(vec![0; 65_537]).is_err());
}
