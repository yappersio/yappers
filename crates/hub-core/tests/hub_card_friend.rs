#[path = "support/mailbox_request.rs"]
mod mailbox_request;
#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    audio::AUDIO_OFFER_CONTENT_TYPE,
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, UnknownPart, decode_canonical_body,
        decode_wire_frame, encode_wire_frame,
    },
    friend::{
        FRIEND_DECISION_CONTENT_TYPE, FriendCarrierError, FriendDecisionBody,
        FriendDecisionPayload, FriendPacketBody, FriendPayloadError, FriendRequestBody,
    },
    hub_card::{HubCard, HubCardUnsigned},
    ids::{
        AccountId, DeliveryId, DeviceId, EncryptionKeyId, FriendRequestId, GovernanceOpId,
        IrohEndpointId, ManifestAuthorityEvidenceSetHash, ManifestId,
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
    relationship_proof::RelationshipLaneProofCarrier,
    sender_authority::{ArtifactAuthorityCarrier, ArtifactAuthorityEvidence, ArtifactSubject},
    wire::{
        ContentType, Ed25519PublicKey, Ed25519Signature, FriendDecisionKind, HpkeEncapsulation,
        KeyWrapSuite, PacketKind, PacketNonce, PayloadClass, RelationshipLaneProofKind,
        WireVersion, WrappedKeyCiphertext, X25519PublicKey,
    },
};

fn bytes32(value: u8) -> [u8; 32] {
    [value; 32]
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

fn proof(account_id: AccountId, device_id: DeviceId) -> ManifestGovernanceProof {
    let id_body = ManifestIdBody {
        ext: Default::default(),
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
    };
    ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(
            &(DeviceManifest {
                version: WireVersion::new(),
                manifest_id: derive_manifest_id(&id_body).unwrap(),
                id_body,
            }),
        )
        .expect("canonical manifest fixture"),
        governance_operations: BoundedVec::new(Vec::new()).unwrap(),
        checkpoint: None,
    }
}

fn hub_card() -> HubCard {
    let account_id = AccountId::from_bytes(bytes32(1));
    let device_id = DeviceId::from_bytes(bytes32(2));
    let proof = proof(account_id, device_id);
    let manifest_id = proof.manifest.decode().unwrap().manifest_id;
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
    let content_type = if kind == PacketKind::FRIEND_DECISION {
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
        Err(CanonicalShapeError::new("invalid canonical child"))
    );
}

#[test]
fn hub_card_rejects_manifest_selector_mismatch() {
    let mut card = hub_card();
    card.unsigned.manifest_generation = 2;
    assert_eq!(
        card.unsigned.validate_shape(),
        Err(CanonicalShapeError::new("card manifest selector mismatch"))
    );
}

#[test]
fn hub_card_rejects_duplicate_live_route_hints() {
    let mut card = hub_card();
    use hub_core::manifest::{
        DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned, DirectRouteAddress,
    };
    let address = DirectRouteAddress::Ipv4 {
        octets: [127, 0, 0, 1],
        port: 2000,
    };
    card.unsigned.route = Some(DeviceRouteEnvelope {
        version: WireVersion::new(),
        unsigned: DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: card.unsigned.account_id,
            device_id: card.unsigned.signer_device_id,
            device_generation: card.unsigned.signer_device_generation,
            route_generation: 1,
            issued_at_ms: 1,
            expires_at_ms: 2,
            hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
            direct_addresses: BoundedVec::new(vec![address, address]).unwrap(),
            relay_urls: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    });
    assert_eq!(
        card.unsigned.validate_shape(),
        Err(CanonicalShapeError::new("invalid card route"))
    );
}

#[test]
fn hub_card_rejects_endpoint_substitution_from_another_active_device() {
    let mut card = hub_card();
    let proof_bytes = card.unsigned.inline_manifest_proof.clone().unwrap();
    let mut proof =
        decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice()).unwrap();
    let mut manifest = proof.manifest.decode().unwrap();
    let mut devices = manifest.id_body.active_devices.into_inner();
    devices.push(ActiveDeviceEntry {
        device_id: DeviceId::from_bytes(bytes32(22)),
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes(bytes32(24)),
        encryption_public_key: X25519PublicKey::from_bytes(bytes32(25)),
        iroh_endpoint_id: IrohEndpointId::from_bytes(bytes32(23)),
    });
    manifest.id_body.active_devices = BoundedVec::new(devices).unwrap();
    manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
    card.unsigned.manifest_id = manifest.manifest_id;
    proof.manifest = hub_core::codec::CanonicalBytes::from_value(&manifest).unwrap();
    card.unsigned.iroh_endpoint_id = IrohEndpointId::from_bytes(bytes32(23));
    card.unsigned.inline_manifest_proof =
        Some(ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap());

    assert_eq!(
        card.unsigned.validate_shape(),
        Err(CanonicalShapeError::new("card signer authority mismatch"))
    );
}

#[test]
fn friend_request_and_generic_packet_round_trip() {
    let card = hub_card();
    let request = FriendRequestBody {
        ext: Default::default(),
        request: hub_core::codec::CanonicalBytes::from_value(&mailbox_request::request(
            card.unsigned.account_id,
            AccountId::from_bytes([22; 32]),
            card.unsigned.manifest_id,
        ))
        .unwrap(),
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
    let packet = friend_packet(&card, PacketKind::FRIEND_DECISION);
    let mut body = FriendDecisionBody {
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
fn friend_decision_keeps_independent_outer_limit_and_frame_mapping() {
    let card = hub_card();
    let packet = friend_packet(&card, PacketKind::FRIEND_DECISION);
    let decision = FriendDecisionBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority(&packet),
        packet,
    };
    encode_canonical_body(&decision).unwrap();

    assert_eq!(FRIEND_DECISION_BODY_BYTES, 524_288);
    assert_eq!(FRIEND_REQUEST_BODY_BYTES, 3738);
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
fn friend_decision_rejects_wrong_packet_role() {
    let card = hub_card();
    let packet = packet(&card, PacketKind::GENERIC, PayloadClass::INLINE, 2);
    let request = FriendDecisionBody {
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

/// The canonical bytes of a body whose empty extension region ends it, encoded without
/// validation so they can name a code this build does not know.
fn unvalidated_with_absent_region<T: serde::Serialize>(value: &T) -> Vec<u8> {
    let mut bytes = postcard::to_allocvec(value).unwrap();
    assert_eq!(
        bytes.pop(),
        Some(0),
        "an empty region encodes as one zero byte"
    );
    bytes
}

fn unknown_kind(error: Result<impl std::fmt::Debug, CanonicalWireError>) -> u16 {
    match error {
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) => code,
        other => panic!("expected an unknown kind, got {other:?}"),
    }
}

/// FC-16: a packet-level kind or payload class this build does not know decodes and is accepted
/// as opaque carrier data, so the receive path can park it and receipt it. A newer key-wrap suite
/// cannot be opened, so it stays typed unknown.
#[test]
fn a_packet_naming_a_newer_kind_or_class_decodes_but_a_newer_suite_is_unknown() {
    let card = hub_card();
    let known = friend_packet(&card, PacketKind::GENERIC);
    let decode = |packet: &PacketEnvelope| {
        decode_canonical_body::<PacketEnvelope>(&postcard::to_allocvec(packet).unwrap())
    };
    decode(&known).unwrap();

    let mut kind = known.clone();
    kind.kind = PacketKind::from_code(9).unwrap();
    kind.packet_id = derive_packet_id(&kind.packet_id_body()).unwrap();
    assert_eq!(decode(&kind).unwrap().kind.code(), 9);

    let mut class = known.clone();
    class.payload_class = PayloadClass::from_code(8).unwrap();
    class.packet_id = derive_packet_id(&class.packet_id_body()).unwrap();
    assert_eq!(decode(&class).unwrap().payload_class.code(), 8);

    let mut suite = known.clone();
    suite.key_wrap_suite = postcard::from_bytes(&[0x20, 0x02, 0x03]).unwrap();
    assert_eq!(unknown_kind(decode(&suite)), 2);

    // The retired packet kind never decodes, and a known packet with a broken shape stays
    // malformed.
    assert!(postcard::from_bytes::<PacketKind>(&[2]).is_err());
    let mut zero_sequence = known.clone();
    zero_sequence.packet_seq = 0;
    assert!(matches!(
        decode(&zero_sequence),
        Err(CanonicalWireError::InvalidShape { .. })
    ));

    // A friend carrier holding the unknown packet kind or class is well formed opaque carrier
    // data.
    for packet in [kind, class] {
        let carrier = FriendPacketBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority: authority(&packet),
            packet,
        };
        carrier.validate_shape().unwrap();
        assert_eq!(
            decode_canonical_body::<FriendPacketBody>(&unvalidated_with_absent_region(&carrier))
                .unwrap(),
            carrier
        );
    }
}

#[test]
fn a_friend_decision_naming_a_newer_kind_decodes_as_unknown() {
    let payload = FriendDecisionPayload {
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([40; 16]),
        decision_kind: FriendDecisionKind::from_code(9).unwrap(),
        proof: RelationshipLaneProofCarrier {
            version: WireVersion::new(),
            proof_kind: RelationshipLaneProofKind::ACTIVE,
            active: None,
            frozen: None,
        },
        return_hub_card: hub_card(),
        ext: Default::default(),
    };
    assert_eq!(
        unknown_kind(decode_canonical_body::<FriendDecisionPayload>(
            &unvalidated_with_absent_region(&payload)
        )),
        9
    );

    // A known kind is never read from an unknown one, and its broken proof stays malformed.
    let mut removed = payload;
    removed.decision_kind = FriendDecisionKind::REMOVED;
    assert_eq!(
        removed.validate_shape(),
        Err(FriendPayloadError::InvalidProof)
    );
    assert!(matches!(
        decode_canonical_body::<FriendDecisionPayload>(&unvalidated_with_absent_region(&removed)),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}
