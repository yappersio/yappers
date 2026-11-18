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

    let sender_card = proofless_card(&sender_root, &sender_device, &sender_authority);
    assert!(sender_card.unsigned.inline_manifest_proof.is_none());

    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 37);
    let receiver_account = receiver.root.account_id();
    let receiver_card = receiver.card();
    let receiver_proof = receiver.proof_bytes();
    install_local_account(&receiver_app, &receiver);
    current_account::setup::install_local(
        &sender_app,
        &AccountMnemonic::import(SENDER_MNEMONIC).unwrap(),
        &sender_device,
        sender_authority.operations(),
    );
    know_peer(&sender_app, &receiver);
    let authored = sender_app
        .friend_authoring()
        .request(
            sender_device.as_ref(),
            sender_authority.clone(),
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Large sender".into()).unwrap(),
            ACTIVITY_BASE_MS + 1_000,
            &mut PatternEntropy(130),
        )
        .unwrap();
    let request_id = authored.request_id;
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

    FriendRequestClient::new()
        .send_request(
            sender_server.endpoint(),
            receiver_router.endpoint().addr(),
            &authored.request,
        )
        .await
        .unwrap();
    current_admission::admit(
        Arc::clone(&receiver_app),
        &receiver_device,
        &authored.request,
        sender_authority.operations(),
        ACTIVITY_BASE_MS + 2_100,
    )
    .await
    .unwrap();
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
    verify_receipt_for_manifest(
        &recovered_receipt.body.receipt,
        &receiver.proof.manifest.decode().unwrap(),
    )
    .unwrap();

    let checkpoint = receiver_app
        .store()
        .account_views()
        .materialize_current_checkpoint(receiver_account)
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
}

fn proofless_generic_body(
    device: &DeviceKeyBundle,
    authority: &hub_app::CurrentManifestAuthority,
    receiver: &AccountFixture,
) -> (FriendPacketBody, ArtifactAuthorityPagePlan) {
    let packet = encrypt_packet(
        device,
        authority.manifest(),
        &receiver.proof.manifest.decode().unwrap(),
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
