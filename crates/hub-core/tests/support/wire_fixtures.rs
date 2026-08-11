use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBody, WireBody, encode_canonical_body, encode_wire_frame},
    domain::{
        AccountContactBlocked, AccountContactUnblocked, AccountOperationPayload,
        AccountRequestExpired, AccountRequestIgnored, ActivityRetentionCheckpoint, ContactAccepted,
        ContactRemoved, ContactRequested, PacketActivity, ProfileSet, RequestWithdrawn,
        RoomMembershipCreated, RoomMembershipJoined, RoomMembershipReplaced,
    },
    domains::{AadDomain, SignatureDomain, aad_transcript, signature_preimage},
    governance::{
        derive_document_id, derive_governance_op_id, derive_operation_id, derive_scope_id,
    },
    ids::{
        AccountId, DeliveryId, FriendRequestId, OperationId, PacketId,
        RoomApprovalJoinRequestDigest, RoomId, RoomOperationId,
    },
    manifest::derive_manifest_id,
    packet::derive_packet_id,
    room_join::{
        RoomAdminGrantOrigin, RoomBootstrapMembership, RoomJoinGranted, RoomMembershipWitness,
    },
    view::{CreatedRoomView, RoomMembershipView},
    wire::{
        AccountOperationKind, ActivityDirection, ContentType, PacketKind, WireVersion,
        derive_capability_id, derive_encryption_key_id,
    },
};

use super::wire_fixture_graph::FixtureGraph;
pub fn golden_vectors() -> Vec<(&'static str, Vec<u8>)> {
    let graph = FixtureGraph::new();
    let mut vectors = Vec::with_capacity(96);

    account_domain_vectors(&mut vectors);

    body(
        &mut vectors,
        "BODY_DEVICE_AUTHORIZED_PAYLOAD",
        &graph.device_authorized,
    );
    body(&mut vectors, "BODY_DEVICE_MANIFEST", &graph.manifest);
    body(
        &mut vectors,
        "BODY_DEVICE_MANIFEST_CHECKPOINT",
        &graph.checkpoint,
    );
    body(
        &mut vectors,
        "BODY_DEVICE_MANIFEST_CHECKPOINT_UNSIGNED",
        &graph.checkpoint_unsigned,
    );
    body(
        &mut vectors,
        "BODY_DEVICE_REVOKED_PAYLOAD",
        &graph.device_revoked,
    );
    body(&mut vectors, "BODY_DEVICE_SYNC", &graph.device_sync);
    body(&mut vectors, "BODY_FRIEND_REQUEST", &graph.friend_request);
    body(
        &mut vectors,
        "BODY_ROOM_JOIN_GRANTED",
        &RoomJoinGranted {
            version: WireVersion::new(),
            bootstrap_membership: RoomBootstrapMembership {
                version: WireVersion::new(),
                room_id: RoomId::from_bytes([0x91; 32]),
                member_account_id: AccountId::from_bytes([0x92; 32]),
                membership_witness: RoomMembershipWitness::admin_grant(
                    RoomOperationId::from_bytes([0x93; 32]),
                ),
                provider_account_id: AccountId::from_bytes([0x94; 32]),
                bootstrap_nonce: [0x95; 32],
            },
            origin: RoomAdminGrantOrigin::targeted_invite(RoomOperationId::from_bytes([0x96; 32])),
        },
    );
    body(
        &mut vectors,
        "BODY_ROOM_JOIN_GRANTED_APPROVAL_REQUEST",
        &RoomJoinGranted {
            version: WireVersion::new(),
            bootstrap_membership: RoomBootstrapMembership {
                version: WireVersion::new(),
                room_id: RoomId::from_bytes([0xa1; 32]),
                member_account_id: AccountId::from_bytes([0xa2; 32]),
                membership_witness: RoomMembershipWitness::admin_grant(
                    RoomOperationId::from_bytes([0xa3; 32]),
                ),
                provider_account_id: AccountId::from_bytes([0xa4; 32]),
                bootstrap_nonce: [0xa5; 32],
            },
            origin: RoomAdminGrantOrigin::approval_request(
                RoomApprovalJoinRequestDigest::from_bytes([0xa6; 32]),
                7,
                RoomOperationId::from_bytes([0xa7; 32]),
            ),
        },
    );
    body(
        &mut vectors,
        "BODY_FRIEND_REQUEST_PAYLOAD",
        &graph.friend_request_payload,
    );
    body(
        &mut vectors,
        "BODY_DEVICE_SYNC_RECORD",
        &graph.device_sync_record,
    );
    body(&mut vectors, "BODY_DOCUMENT_ID", &graph.document_id_body);
    body(
        &mut vectors,
        "BODY_GOVERNANCE_OP_ID",
        &graph.governance_id_body,
    );
    body(&mut vectors, "BODY_HUB_CARD", &graph.hub_card);
    body(
        &mut vectors,
        "BODY_HUB_CARD_UNSIGNED",
        &graph.hub_card_unsigned,
    );
    body(&mut vectors, "BODY_KEY_SLOT_AAD", &graph.key_slot_aad);
    body(&mut vectors, "BODY_MAILBOX_COMMAND", &graph.mailbox_command);
    body(
        &mut vectors,
        "BODY_MANIFEST_GOVERNANCE_PROOF",
        &graph.manifest_proof,
    );
    body(&mut vectors, "BODY_MANIFEST_ID", &graph.manifest_id_body);
    body(&mut vectors, "BODY_OPERATION_ID", &graph.operation_id_body);
    body(&mut vectors, "BODY_PACKET_AAD", &graph.packet_aad);
    body(&mut vectors, "BODY_PACKET_ENVELOPE", &graph.packet);
    body(&mut vectors, "BODY_PACKET_ID", &graph.packet_id_body);
    body(&mut vectors, "BODY_PACKET_SIGNABLE", &graph.packet_signable);
    body(&mut vectors, "BODY_PAIRING", &graph.pairing);
    body(
        &mut vectors,
        "BODY_PAYLOAD_DESCRIPTOR",
        &graph.payload_descriptor,
    );
    body(&mut vectors, "BODY_RECEIPT", &graph.receipt);
    body(
        &mut vectors,
        "BODY_RECEIPT_UNSIGNED",
        &graph.receipt_unsigned,
    );
    body(&mut vectors, "BODY_ROOT_GOVERNANCE", &graph.root_governance);
    body(
        &mut vectors,
        "BODY_ROOT_GOVERNANCE_UNSIGNED",
        &graph.root_governance_unsigned,
    );
    body(&mut vectors, "BODY_SCOPE_ID", &graph.scope_id_body);
    body(&mut vectors, "BODY_SIGNED_OP", &graph.signed_op);
    body(&mut vectors, "BODY_SYNC_OPEN", &graph.sync_open);
    body(
        &mut vectors,
        "BODY_SIGNED_OP_UNSIGNED",
        &graph.signed_op_unsigned,
    );
    body(
        &mut vectors,
        "BODY_TRANSPORT_BINDING",
        &graph.transport_binding,
    );
    body(
        &mut vectors,
        "BODY_TRANSPORT_BINDING_UNSIGNED",
        &graph.transport_binding_unsigned,
    );

    frame(&mut vectors, "FRAME_DEVICE_MANIFEST", &graph.manifest);
    frame(&mut vectors, "FRAME_DEVICE_SYNC", &graph.device_sync);
    frame(&mut vectors, "FRAME_FRIEND_REQUEST", &graph.friend_request);
    frame(&mut vectors, "FRAME_HUB_CARD", &graph.hub_card);
    frame(
        &mut vectors,
        "FRAME_MAILBOX_COMMAND",
        &graph.mailbox_command,
    );
    frame(&mut vectors, "FRAME_PACKET_ENVELOPE", &graph.packet);
    frame(&mut vectors, "FRAME_PAIRING", &graph.pairing);
    frame(&mut vectors, "FRAME_RECEIPT", &graph.receipt);
    frame(
        &mut vectors,
        "FRAME_ROOT_GOVERNANCE",
        &graph.root_governance,
    );
    frame(&mut vectors, "FRAME_SIGNED_OP", &graph.signed_op);
    frame(
        &mut vectors,
        "FRAME_TRANSPORT_BINDING",
        &graph.transport_binding,
    );

    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_DEVICE_MANIFEST",
        SignatureDomain::DeviceManifest,
        &graph.checkpoint_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_DEVICE_OPERATION",
        SignatureDomain::DeviceOperation,
        &graph.signed_op_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_HUB_CARD",
        SignatureDomain::HubCard,
        &graph.hub_card_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_MAILBOX_COMMAND",
        SignatureDomain::MailboxCommand,
        &graph.mailbox_command,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_PACKET",
        SignatureDomain::Packet,
        &graph.packet_signable,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_PAIRING_CONTROL",
        SignatureDomain::PairingControl,
        &graph.pairing,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_RECEIPT",
        SignatureDomain::Receipt,
        &graph.receipt_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_ROOT_GOVERNANCE",
        SignatureDomain::RootGovernance,
        &graph.root_governance_unsigned,
    );
    signature(
        &mut vectors,
        "SIGNATURE_PREIMAGE_TRANSPORT_BINDING",
        SignatureDomain::TransportBinding,
        &graph.transport_binding_unsigned,
    );

    aad(
        &mut vectors,
        "AAD_TRANSCRIPT_HPKE_KEY_SLOT",
        AadDomain::HpkeKeySlot,
        &graph.key_slot_aad,
    );
    aad(
        &mut vectors,
        "AAD_TRANSCRIPT_PACKET_PAYLOAD",
        AadDomain::PacketPayload,
        &graph.packet_aad,
    );

    vectors.extend([
        (
            "IDENTIFIER_CAPABILITY",
            derive_capability_id(&graph.capability_secret)
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_DOCUMENT",
            derive_document_id(&graph.document_id_body)
                .expect("fixture document id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_ENCRYPTION_KEY",
            derive_encryption_key_id(&graph.encryption_public_key)
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_GOVERNANCE_OPERATION",
            derive_governance_op_id(&graph.governance_id_body)
                .expect("fixture governance id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_MANIFEST",
            derive_manifest_id(&graph.manifest_id_body)
                .expect("fixture manifest id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_OPERATION",
            derive_operation_id(&graph.operation_id_body)
                .expect("fixture operation id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_PACKET",
            derive_packet_id(&graph.packet_id_body)
                .expect("fixture packet id must derive")
                .into_bytes()
                .to_vec(),
        ),
        (
            "IDENTIFIER_SCOPE",
            derive_scope_id(&graph.scope_id_body)
                .expect("fixture scope id must derive")
                .into_bytes()
                .to_vec(),
        ),
    ]);

    vectors.sort_unstable_by_key(|(name, _)| *name);
    assert_eq!(vectors.len(), 96, "golden fixture vector count changed");
    assert!(
        vectors.windows(2).all(|pair| pair[0].0 != pair[1].0),
        "golden fixture names must be unique"
    );
    vectors
}

fn account_domain_vectors(vectors: &mut Vec<(&'static str, Vec<u8>)>) {
    let version = WireVersion::new();
    let peer_account = AccountId::from_bytes([31; 32]);
    let request_id = FriendRequestId::from_bytes([32; 16]);
    let requested_operation_id = OperationId::from_bytes([33; 32]);
    let decision_operation_id = OperationId::from_bytes([34; 32]);

    let profile = ProfileSet {
        version,
        revision: 2,
        profile_parents: operation_parents([requested_operation_id]),
        display_name: BoundedString::new("Hub User".to_owned())
            .expect("fixture display name must fit"),
        about: Some(BoundedString::new("About Hub".to_owned()).expect("fixture about must fit")),
        status: Some(BoundedString::new("Online".to_owned()).expect("fixture status must fit")),
        small_avatar: Some(
            BoundedBytes::new(vec![35, 36, 37]).expect("fixture small avatar must fit"),
        ),
    };
    domain_body_and_payload(
        vectors,
        "BODY_PROFILE_SET",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_PROFILE_SET",
        AccountOperationKind::PROFILE_SET,
        operation_parents([requested_operation_id]),
        &profile,
    );

    let requested = ContactRequested {
        version,
        request_id,
        peer_account,
    };
    domain_body_and_payload(
        vectors,
        "BODY_CONTACT_REQUESTED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_CONTACT_REQUESTED",
        AccountOperationKind::CONTACT_REQUESTED,
        empty_operation_parents(),
        &requested,
    );

    let accepted = ContactAccepted {
        version,
        request_id,
        peer_account,
        requested_operation_id,
    };
    domain_body_and_payload(
        vectors,
        "BODY_CONTACT_ACCEPTED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_CONTACT_ACCEPTED",
        AccountOperationKind::CONTACT_ACCEPTED,
        operation_parents([requested_operation_id]),
        &accepted,
    );

    let ignored = AccountRequestIgnored {
        version,
        request_id,
        peer_account,
        requested_operation_id,
    };
    domain_body_and_payload(
        vectors,
        "BODY_REQUEST_IGNORED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_REQUEST_IGNORED",
        AccountOperationKind::REQUEST_IGNORED,
        operation_parents([requested_operation_id]),
        &ignored,
    );

    let blocked = AccountContactBlocked {
        version,
        peer_account,
        request_id: Some(request_id),
    };
    domain_body_and_payload(
        vectors,
        "BODY_CONTACT_BLOCKED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_CONTACT_BLOCKED",
        AccountOperationKind::CONTACT_BLOCKED,
        empty_operation_parents(),
        &blocked,
    );

    let unblocked = AccountContactUnblocked {
        version,
        peer_account,
        blocked_operation_id: decision_operation_id,
    };
    domain_body_and_payload(
        vectors,
        "BODY_CONTACT_UNBLOCKED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_CONTACT_UNBLOCKED",
        AccountOperationKind::CONTACT_UNBLOCKED,
        operation_parents([decision_operation_id]),
        &unblocked,
    );

    let withdrawn = RequestWithdrawn {
        version,
        request_id,
        peer_account,
        requested_operation_id,
    };
    domain_body_and_payload(
        vectors,
        "BODY_REQUEST_WITHDRAWN",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_REQUEST_WITHDRAWN",
        AccountOperationKind::REQUEST_WITHDRAWN,
        operation_parents([requested_operation_id]),
        &withdrawn,
    );

    let expired = AccountRequestExpired {
        version,
        request_id,
        peer_account,
        requested_operation_id,
        ignored_operation_id: Some(decision_operation_id),
    };
    domain_body_and_payload(
        vectors,
        "BODY_REQUEST_EXPIRED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_REQUEST_EXPIRED",
        AccountOperationKind::REQUEST_EXPIRED,
        operation_parents([requested_operation_id, decision_operation_id]),
        &expired,
    );

    let removed = ContactRemoved {
        version,
        request_id,
        peer_account,
        accepted_operation_id: decision_operation_id,
    };
    domain_body_and_payload(
        vectors,
        "BODY_CONTACT_REMOVED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_CONTACT_REMOVED",
        AccountOperationKind::CONTACT_REMOVED,
        operation_parents([decision_operation_id]),
        &removed,
    );

    let activity = PacketActivity {
        version,
        direction: ActivityDirection::RECEIVED,
        peer_account,
        delivery_id: DeliveryId::from_bytes([38; 16]),
        packet_id: PacketId::from_bytes([39; 32]),
        delivery_revision: 2,
        packet_kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        byte_count: 512,
    };
    domain_body_and_payload(
        vectors,
        "BODY_PACKET_ACTIVITY",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_PACKET_ACTIVITY",
        AccountOperationKind::ACTIVITY_PACKET,
        empty_operation_parents(),
        &activity,
    );

    let retention_checkpoint = ActivityRetentionCheckpoint {
        version,
        minimum_partition: 202607,
        minimum_generation: 2,
    };
    domain_body_and_payload(
        vectors,
        "BODY_ACTIVITY_RETENTION_CHECKPOINT",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_ACTIVITY_RETENTION_CHECKPOINT",
        AccountOperationKind::ACTIVITY_RETENTION_CHECKPOINT,
        empty_operation_parents(),
        &retention_checkpoint,
    );

    let room_membership = RoomMembershipJoined {
        version,
        room_id: RoomId::from_bytes([40; 32]),
        membership_witness: RoomMembershipWitness::admin_grant(RoomOperationId::from_bytes(
            [41; 32],
        )),
        provider_account_id: AccountId::from_bytes([42; 32]),
    };
    domain_body_and_payload(
        vectors,
        "BODY_ROOM_MEMBERSHIP_JOINED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_ROOM_MEMBERSHIP_JOINED",
        AccountOperationKind::ROOM_MEMBERSHIP_JOINED,
        empty_operation_parents(),
        &room_membership,
    );

    let created_membership = RoomMembershipCreated {
        version,
        room_id: RoomId::from_bytes([43; 32]),
        creator_genesis_operation_id: OperationId::from_bytes([44; 32]),
    };
    domain_body_and_payload(
        vectors,
        "BODY_ROOM_MEMBERSHIP_CREATED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_ROOM_MEMBERSHIP_CREATED",
        AccountOperationKind::ROOM_MEMBERSHIP_CREATED,
        empty_operation_parents(),
        &created_membership,
    );
    body(
        vectors,
        "BODY_CREATED_ROOM_VIEW",
        &CreatedRoomView {
            room_id: created_membership.room_id,
            creator_genesis_operation_id: created_membership.creator_genesis_operation_id,
            created_operation_id: OperationId::from_bytes([49; 32]),
            created_at_ms: 1_234,
        },
    );

    let membership_predecessors = [
        OperationId::from_bytes([45; 32]),
        OperationId::from_bytes([46; 32]),
    ];
    let replaced_membership = RoomMembershipReplaced {
        version,
        room_id: RoomId::from_bytes([43; 32]),
        membership_epoch: 2,
        predecessor_membership_operation_ids: BoundedVec::new(membership_predecessors.to_vec())
            .expect("fixture membership predecessors must fit"),
        membership_witness: RoomMembershipWitness::admin_grant(RoomOperationId::from_bytes(
            [47; 32],
        )),
        provider_account_id: AccountId::from_bytes([48; 32]),
    };
    domain_body_and_payload(
        vectors,
        "BODY_ROOM_MEMBERSHIP_REPLACED",
        "BODY_ACCOUNT_OPERATION_PAYLOAD_ROOM_MEMBERSHIP_REPLACED",
        AccountOperationKind::ROOM_MEMBERSHIP_REPLACED,
        operation_parents(membership_predecessors),
        &replaced_membership,
    );
    body(
        vectors,
        "BODY_ROOM_MEMBERSHIP_VIEW",
        &RoomMembershipView {
            room_id: replaced_membership.room_id,
            membership_epoch: replaced_membership.membership_epoch,
            membership_witness: replaced_membership.membership_witness,
            provider_account_id: replaced_membership.provider_account_id,
            membership_operation_id: OperationId::from_bytes([49; 32]),
            authored_at_ms: 1_234,
        },
    );
}

fn domain_body_and_payload<T: CanonicalBody>(
    vectors: &mut Vec<(&'static str, Vec<u8>)>,
    body_name: &'static str,
    payload_name: &'static str,
    operation_kind: AccountOperationKind,
    causal_parents: hub_core::domain::OperationCausalParents,
    value: &T,
) {
    body(vectors, body_name, value);
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind,
        causal_parents,
        operation_body: BoundedBytes::new(
            encode_canonical_body(value)
                .unwrap_or_else(|error| panic!("failed to encode {body_name}: {error}")),
        )
        .expect("fixture account operation body must fit"),
    };
    body(vectors, payload_name, &payload);
}

fn empty_operation_parents() -> hub_core::domain::OperationCausalParents {
    BoundedVec::new(Vec::new()).expect("empty fixture operation parents must fit")
}

fn operation_parents<const N: usize>(
    values: [OperationId; N],
) -> hub_core::domain::OperationCausalParents {
    let mut values = values.to_vec();
    values.sort_unstable();
    BoundedVec::new(values).expect("fixture operation parents must fit")
}

fn body<T: CanonicalBody>(
    vectors: &mut Vec<(&'static str, Vec<u8>)>,
    name: &'static str,
    value: &T,
) {
    let bytes = encode_canonical_body(value)
        .unwrap_or_else(|error| panic!("failed to encode {name}: {error}"));
    vectors.push((name, bytes));
}

fn frame<T: WireBody>(vectors: &mut Vec<(&'static str, Vec<u8>)>, name: &'static str, value: &T) {
    let bytes =
        encode_wire_frame(value).unwrap_or_else(|error| panic!("failed to frame {name}: {error}"));
    vectors.push((name, bytes));
}

fn signature<T: CanonicalBody>(
    vectors: &mut Vec<(&'static str, Vec<u8>)>,
    name: &'static str,
    domain: SignatureDomain,
    value: &T,
) {
    let canonical = encode_canonical_body(value)
        .unwrap_or_else(|error| panic!("failed to encode {name}: {error}"));
    let bytes = signature_preimage(domain, &canonical)
        .unwrap_or_else(|error| panic!("failed to build {name}: {error}"));
    vectors.push((name, bytes));
}

fn aad<T: CanonicalBody>(
    vectors: &mut Vec<(&'static str, Vec<u8>)>,
    name: &'static str,
    domain: AadDomain,
    value: &T,
) {
    let canonical = encode_canonical_body(value)
        .unwrap_or_else(|error| panic!("failed to encode {name}: {error}"));
    let bytes = aad_transcript(domain, &canonical)
        .unwrap_or_else(|error| panic!("failed to build {name}: {error}"));
    vectors.push((name, bytes));
}
