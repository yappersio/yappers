use super::*;
use hub_store::OutboxState;

#[tokio::test]
async fn stale_friend_request_is_rejected_before_decrypt_or_durable_effects() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 23);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 53);
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_account = receiver.root.account_id();
    let sender_account = sender.root.account_id();
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof = receiver.proof_bytes();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 53);
    app.store()
        .peer_governance()
        .merge_verified_closure(
            receiver_account,
            sender_account,
            &governance_after_sender_revoke(&sender),
        )
        .unwrap();

    let error = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof,
        fixed_time,
    )
    .unwrap()
    .receive(sender_live.peer(), FriendControlBody::Request(body))
    .unwrap_err();
    assert!(matches!(error, FriendIngressError::PeerManifestNotCurrent));
    assert_eq!(app.store().inbox().lookup_packet(packet_id).unwrap(), None);
    assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
    assert!(
        app.store()
            .hub_cards()
            .current(sender_account)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn stale_friend_decision_is_rejected_before_receipt_or_relationship_effects() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 25);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 55);
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_live = support::live_authenticated_peer(receiver.endpoint_secret.clone()).await;
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let sender_card = sender.card();
    let receiver_proof = receiver.proof_bytes();
    let receiver_card = receiver.card();
    let receiver_revoked_governance = governance_after_sender_revoke(&receiver);
    let sender_directory = tempfile::tempdir().unwrap();
    let receiver_directory = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    install_initial_account(&sender_app, &sender, SENDER_MNEMONIC, 25);
    install_initial_account(&receiver_app, &receiver, RECEIVER_MNEMONIC, 55);
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);
    let authored = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(201),
        )
        .unwrap();
    let receipt = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap()
    .receive(
        sender_live.peer(),
        FriendControlBody::Request(authored.request),
    )
    .unwrap();
    sender_app
        .deliveries()
        .apply_receipt_body(&receipt, 2_000)
        .unwrap();
    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof,
            &receiver_card,
            sender_account,
            authored.request_id,
            2_100,
            &mut PatternEntropy(202),
        )
        .unwrap();
    sender_app
        .store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            &receiver_revoked_governance,
        )
        .unwrap();

    let error = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof,
        later_time,
    )
    .unwrap()
    .receive(
        receiver_live.peer(),
        FriendControlBody::Decision(accepted.decision),
    )
    .unwrap_err();
    assert!(matches!(error, FriendIngressError::PeerManifestNotCurrent));
    assert_eq!(
        receiver_app
            .store()
            .outbox()
            .status(accepted.delivery.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
}

#[tokio::test]
async fn stale_receipt_cannot_complete_pending_outbox_delivery() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 26);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 56);
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let sender_card = sender.card();
    let receiver_proof = receiver.proof_bytes();
    let receiver_card = receiver.card();
    let receiver_revoked_governance = governance_after_sender_revoke(&receiver);
    let sender_directory = tempfile::tempdir().unwrap();
    let receiver_directory = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    install_initial_account(&sender_app, &sender, SENDER_MNEMONIC, 26);
    install_initial_account(&receiver_app, &receiver, RECEIVER_MNEMONIC, 56);
    let sender_device = Arc::new(sender.device);
    let authored = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof,
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(203),
        )
        .unwrap();
    let receipt = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::new(receiver.device),
        receiver_proof,
        fixed_time,
    )
    .unwrap()
    .receive(
        sender_live.peer(),
        FriendControlBody::Request(authored.request),
    )
    .unwrap();
    sender_app
        .store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            &receiver_revoked_governance,
        )
        .unwrap();

    let error = sender_app
        .deliveries()
        .apply_receipt_body(&receipt, 2_000)
        .unwrap_err();
    assert!(matches!(
        error,
        hub_app::ApplyReceiptError::ManifestProof(error)
            if matches!(*error, FriendIngressError::PeerManifestNotCurrent)
    ));
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .status(authored.delivery.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
}

#[tokio::test]
async fn revoked_sender_is_rejected_before_decrypt_or_payload_effects() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 24);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 54);
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_account = receiver.root.account_id();
    let sender_account = sender.root.account_id();
    let receiver_proof = receiver.proof_bytes();
    let receiver_card = receiver.card();
    let friend_request = request_body(&sender, &receiver);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 54);
    let receiver_device = Arc::new(receiver.device);

    FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap()
    .receive(
        sender_live.peer(),
        FriendControlBody::Request(friend_request),
    )
    .unwrap();
    app.friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof.clone(),
            &receiver_card,
            sender_account,
            FriendRequestId::from_bytes([41; 16]),
            2_500,
            &mut PatternEntropy(200),
        )
        .unwrap();

    let current_governance = governance_after_sender_revoke(&sender);
    app.store()
        .peer_governance()
        .merge_verified_closure(receiver_account, sender_account, &current_governance)
        .unwrap();
    let ingress = FriendPacketIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof,
        later_time,
    )
    .unwrap();
    let invalid_payload = packet_body(
        &sender.device,
        &sender.proof,
        &receiver.proof.manifest,
        80,
        2,
        &[0xff],
    );
    let invalid_payload_id = invalid_payload.packet.packet_id;
    let error = ingress
        .receive(sender_live.peer(), invalid_payload)
        .unwrap_err();
    assert!(matches!(
        error,
        FriendPacketIngressError::SenderManifestNotCurrent
    ));

    let alternate_receiver = AccountFixture::new(RECEIVER_MNEMONIC, 55);
    let undecryptable = packet_body(
        &sender.device,
        &sender.proof,
        &alternate_receiver.proof.manifest,
        81,
        3,
        b"would fail recipient-manifest validation",
    );
    let undecryptable_id = undecryptable.packet.packet_id;
    let error = ingress.receive_from_mailbox(undecryptable).unwrap_err();
    assert!(matches!(
        error,
        FriendPacketIngressError::SenderManifestNotCurrent
    ));

    for packet_id in [invalid_payload_id, undecryptable_id] {
        assert_eq!(app.store().inbox().lookup_packet(packet_id).unwrap(), None);
        assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
    }
    assert!(
        app.store()
            .message_archive()
            .page(receiver_account, sender_account, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
}

fn governance_after_sender_revoke(
    sender: &AccountFixture,
) -> Vec<hub_core::governance::RootGovernanceEnvelope> {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(210)).unwrap();
    let endpoint_secret = SecretKey::from_bytes(&[211; 32]);
    let binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: sender.root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let initial = sender.proof.governance_operations.as_slice()[0].clone();
    let authorize = sender
        .root
        .authorize_device(
            &device,
            binding,
            sender.proof.manifest.id_body.mailbox_inbox_id,
            GovernanceRefs::new(vec![initial.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let revoke = sender
        .root
        .revoke_device(
            sender.device.device_id(),
            sender.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![authorize.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut governance = vec![initial, authorize, revoke];
    governance.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    governance
}

fn packet_body(
    sender: &DeviceKeyBundle,
    sender_proof: &ManifestGovernanceProof,
    recipient_manifest: &hub_core::manifest::DeviceManifest,
    marker: u8,
    packet_seq: u64,
    plaintext: &[u8],
) -> FriendPacketBody {
    let packet = encrypt_packet(
        sender,
        &sender_proof.manifest,
        recipient_manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([marker; 16]),
            delivery_revision: 0,
            packet_seq,
            created_at_ms: 1_500 + packet_seq,
            expires_at_ms: None,
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        plaintext,
        &mut PatternEntropy(marker),
    )
    .unwrap();
    FriendPacketBody {
        version: WireVersion::new(),
        sender_manifest_governance_proof: {
            let commitment = hub_core::manifest_authority::ManifestAuthorityCommitment::
                from_manifest_and_envelopes(
                    &sender_proof.manifest,
                    sender_proof.governance_operations.as_slice(),
                )
                .unwrap();
            let binding = sender
                .sign_manifest_authority_binding(
                    hub_core::manifest_authority::ManifestAuthorityBindingUnsigned {
                        version: WireVersion::new(),
                        subject: hub_core::manifest_authority::ManifestAuthoritySubject::Packet(
                            packet.packet_id,
                        ),
                        signer_device_id: packet.from_device,
                        signer_device_generation: packet.from_device_generation,
                        commitment,
                    },
                )
                .unwrap();
            hub_core::manifest_authority::ManifestAuthorityCarrier {
                version: WireVersion::new(),
                binding,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(sender_proof).unwrap()).unwrap(),
                ),
            }
        },
        packet,
    }
}
