#[path = "../support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
use seeded_fresh_account::SeededFreshAccountFixture as _;

use std::sync::{Arc, Mutex};

use hub_app::{AccountProtocolServer, InitialVaultProtector};

use super::*;

#[cfg(windows)]
#[tokio::test]
async fn large_account_starts_server_and_recovers_verified_friend_receipt() {
    let sender_directory = tempfile::tempdir().unwrap();
    let receiver_directory = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    sender_app
        .create_seeded_account_fixture(SENDER_MNEMONIC, InitialVaultProtector::WindowsUser)
        .unwrap();
    let sender_root = AccountMnemonic::import(SENDER_MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let sender_account = sender_root.account_id();
    grow_governance_past_inline_limit(&sender_app, &sender_root);
    let sender_server =
        AccountProtocolServer::start(Arc::clone(&sender_app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    assert_eq!(sender_server.identity().account_id(), sender_account);
    let sender_device = sender_server.shared_signing_device();
    let sender_authority = sender_app
        .current_manifest_authority(sender_account)
        .unwrap();
    assert!(sender_authority.inline_manifest_proof().is_none());

    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[76; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let sender_card = proofless_card(
        &sender_root,
        &sender_device,
        &sender_authority,
        IrohEndpointId::from_bytes(*mailbox.addr().id.as_bytes()),
    );
    assert!(sender_card.unsigned.inline_manifest_proof.is_none());

    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 37);
    let receiver_account = receiver.root.account_id();
    let receiver_card = receiver.card();
    let receiver_proof = receiver.proof_bytes();
    install_local_account(&receiver_app, &receiver);
    let (request_body, request_plan, request_id) = proofless_request_body(
        &sender_root,
        &sender_device,
        &sender_authority,
        &sender_card,
        &receiver,
    );
    let (packet_body, packet_plan) =
        proofless_generic_body(&sender_device, &sender_authority, &receiver);
    let receiver_device = Arc::new(receiver.device);

    let receiver_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        activity_receive_time,
    )
    .unwrap();
    let receiver_packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        activity_later_time,
    )
    .unwrap();
    let receiver_endpoint =
        EndpointConfig::new(receiver.endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let post_commit = Arc::new(AtomicBool::new(false));
    let inner_error = Arc::new(Mutex::new(None));
    let receiver_router = HubRouterBuilder::new(receiver_endpoint)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(receiver_ingress),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(DropFirstPacketReceipt {
                inner: receiver_packet_ingress,
                drop_next: AtomicBool::new(true),
                post_commit: Arc::clone(&post_commit),
                inner_error: Arc::clone(&inner_error),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();

    assert_eq!(artifact_page_count(&request_plan), 2);
    assert!(
        request_body.authority.evidence.as_slice()[0]
            .inline_manifest_proof
            .is_none()
    );
    let _request_receipt = FriendRequestClient::new()
        .send(
            sender_server.endpoint(),
            receiver_router.endpoint().addr(),
            &FriendControlBody::Request(request_body),
            &request_plan,
        )
        .await
        .unwrap();
    let imported_sender = receiver_app
        .store()
        .hub_cards()
        .current(sender_account)
        .unwrap()
        .unwrap();
    assert_eq!(
        imported_sender.manifest_id(),
        sender_authority.manifest().manifest_id
    );

    let _accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof,
            &receiver_card,
            sender_account,
            request_id,
            ACTIVITY_BASE_MS + 2_500,
            &mut PatternEntropy(140),
        )
        .unwrap();
    receiver_app.rebuild_account_view(receiver_account).unwrap();

    assert_eq!(artifact_page_count(&packet_plan), 2);
    assert!(
        packet_body.authority.evidence.as_slice()[0]
            .inline_manifest_proof
            .is_none()
    );
    let packet_id = packet_body.packet.packet_id;
    let first_client_error = FriendPacketClient::new()
        .send(
            sender_server.endpoint(),
            receiver_router.endpoint().addr(),
            &packet_body,
            &packet_plan,
        )
        .await
        .unwrap_err();
    assert!(
        post_commit.load(Ordering::Acquire),
        "receipt drop must follow committed ingress; client error: {first_client_error:?}; inner error: {:?}",
        *inner_error.lock().unwrap(),
    );
    let stored_receipt = receiver_app
        .store()
        .inbox()
        .lookup_receipt(packet_id)
        .unwrap()
        .unwrap();

    let recovered_receipt = FriendPacketClient::new()
        .send(
            sender_server.endpoint(),
            receiver_router.endpoint().addr(),
            &packet_body,
            &packet_plan,
        )
        .await
        .unwrap();
    assert_eq!(recovered_receipt.body.receipt, stored_receipt);
    verify_receipt_for_manifest(&recovered_receipt.body.receipt, &receiver.proof.manifest).unwrap();

    let checkpoint = receiver_app
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    assert!(
        checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == sender_account
                    && contact.state == hub_core::wire::ContactState::ACCEPTED
            })
    );

    receiver_router.shutdown().await.unwrap();
    sender_server.shutdown().await.unwrap();
    mailbox.close().await;
}

fn proofless_request_body(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    authority: &hub_app::CurrentManifestAuthority,
    return_hub_card: &hub_core::hub_card::HubCard,
    receiver: &AccountFixture,
) -> (
    FriendRequestBody,
    ArtifactAuthorityPagePlan,
    FriendRequestId,
) {
    let request_id = FriendRequestId::from_bytes([41; 16]);
    let event_body = RelationshipContactRequested {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id,
        peer_account: receiver.root.account_id(),
        display_name: FriendDisplayName::new("Large Sender".to_owned()).unwrap(),
        avatar_included: false,
    };
    let id_body = RelationshipEventIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: root.account_id(),
        peer_account: receiver.root.account_id(),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: authority.manifest().manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
        created_at_ms: ACTIVITY_BASE_MS + 1_000,
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&event_body).unwrap()).unwrap(),
    };
    let event = device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let proof = RelationshipLaneProofCarrier::active(RelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id: event.unsigned.event_id,
        events: RelationshipLaneEvents::new(vec![event]).unwrap(),
    });
    let payload = FriendRequestPayload {
        version: WireVersion::new(),
        request_id,
        proof,
        return_hub_card: return_hub_card.clone(),
        display_name: FriendDisplayName::new("Large Sender".to_owned()).unwrap(),
        small_avatar: None,
        ext: Default::default(),
    };
    let plaintext = encode_canonical_body(&payload).unwrap();
    let packet = encrypt_packet(
        device,
        authority.manifest(),
        &receiver.proof.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([142; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: ACTIVITY_BASE_MS + 1_000,
            expires_at_ms: None,
            kind: PacketKind::FRIEND_REQUEST,
            content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &plaintext,
        &mut PatternEntropy(130),
    )
    .unwrap();
    let authority = proofless_packet_authority(device, authority, &packet);
    (
        FriendRequestBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority: authority.carrier,
            packet,
        },
        authority.page_plan,
        request_id,
    )
}

fn proofless_generic_body(
    device: &DeviceKeyBundle,
    authority: &hub_app::CurrentManifestAuthority,
    receiver: &AccountFixture,
) -> (FriendPacketBody, ArtifactAuthorityPagePlan) {
    let packet = encrypt_packet(
        device,
        authority.manifest(),
        &receiver.proof.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([161; 16]),
            delivery_revision: 0,
            packet_seq: 2,
            created_at_ms: ACTIVITY_BASE_MS + 3_200,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        b"proofless friend payload",
        &mut PatternEntropy(150),
    )
    .unwrap();
    let authority = proofless_packet_authority(device, authority, &packet);
    (
        FriendPacketBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority: authority.carrier,
            packet,
        },
        authority.page_plan,
    )
}

struct ProoflessPacketAuthority {
    carrier: ArtifactAuthorityCarrier,
    page_plan: ArtifactAuthorityPagePlan,
    _finalized: FinalizedArtifactAuthorityEvidence,
}

fn proofless_packet_authority(
    device: &DeviceKeyBundle,
    authority: &hub_app::CurrentManifestAuthority,
    packet: &hub_core::packet::PacketEnvelope,
) -> ProoflessPacketAuthority {
    let source = ArtifactAuthorityEvidenceSource::new(
        authority.manifest().clone(),
        Arc::from(authority.operations().to_vec()),
        None,
    )
    .unwrap();
    let proof = device
        .sign_current_carriage_proof(CurrentCarriageProofUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ArtifactSubject::packet(packet.packet_id),
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            current_authority: source.commitment().clone(),
        })
        .unwrap();
    let (carrier, page_plan) =
        prepare_packet_authority(packet, source.clone(), Some((proof, source)))
            .unwrap()
            .into_parts();
    let finalized = finalized_authority(&carrier, &page_plan).unwrap();
    ProoflessPacketAuthority {
        carrier,
        page_plan,
        _finalized: finalized,
    }
}

fn proofless_card(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    authority: &hub_app::CurrentManifestAuthority,
    mailbox_endpoint_id: IrohEndpointId,
) -> hub_core::hub_card::HubCard {
    let entry = authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .unwrap();
    device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            rotation_epoch: 1,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: entry.iroh_endpoint_id,
            route: None,
            manifest_id: authority.manifest().manifest_id,
            manifest_generation: authority.manifest().id_body.generation,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: mailbox_endpoint_id,
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: authority.manifest().id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([171; 16]),
        })
        .unwrap()
}

fn grow_governance_past_inline_limit(app: &HubApp, root: &RootSigningKey) {
    let account_id = root.account_id();
    let authority = app.current_manifest_authority(account_id).unwrap();
    let manifest = authority.manifest();
    let mut operations = authority.operations().to_vec();
    let mut frontier = manifest.id_body.governance_heads.as_slice().to_vec();
    let mut logical_height = 1_u64;
    let dummy_device_id = DeviceId::from_bytes([0xd7; 32]);
    for _ in 0..512 {
        let revoke = root
            .revoke_device(
                dummy_device_id,
                1,
                0,
                None,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                logical_height,
            )
            .unwrap();
        frontier = vec![revoke.unsigned.governance_op_id];
        logical_height += 1;
        operations.push(revoke);
    }
    app.store()
        .governance()
        .merge_closure(&operations, &frontier)
        .unwrap();
    app.rebuild_current_account_authority(account_id).unwrap();
    let authority = app.current_manifest_authority(account_id).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest(), authority.operations())
        .unwrap();
    app.store()
        .manifests()
        .put_trusted(
            &catalog
                .validated_manifest(authority.manifest().manifest_id)
                .unwrap(),
        )
        .unwrap();
}
