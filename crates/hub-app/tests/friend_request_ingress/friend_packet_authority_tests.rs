use super::*;
use std::sync::Barrier;

use hub_store::{OutboxState, OutboxStoreError};

fn queued_receipt(
    app: &HubApp,
    sender: &AccountFixture,
    receiver: &AccountFixture,
    marker: u8,
) -> (hub_store::OutboxDelivery, hub_core::receipt::Receipt) {
    let payload = encode_canonical_body(&request_payload_with_preview(
        sender, receiver, "Sender", "Sender",
    ))
    .unwrap();
    let selector = SenderSelector {
        account_id: sender.root.account_id(),
        device_id: sender.device.device_id(),
        device_generation: sender.device.generation(),
    };
    let delivery = app
        .store()
        .outbox()
        .enqueue_new_with_payload_source(
            selector,
            receiver.root.account_id(),
            &mut PatternEntropy(marker),
            |allocation, entropy| {
                let envelope = encrypt_packet_with_nonce(
                    &sender.device,
                    &sender.proof.manifest,
                    &receiver.proof.manifest,
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 1_000,
                        expires_at_ms: None,
                        kind: PacketKind::FRIEND_REQUEST,
                        content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned())
                            .unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    &payload,
                    entropy,
                )?;
                Ok((envelope, payload.clone()))
            },
        )
        .unwrap();
    let receipt = receiver
        .device
        .sign_receipt(hub_core::receipt::ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: delivery.envelope.delivery_id,
            delivery_revision: delivery.envelope.delivery_revision,
            packet_id: delivery.envelope.packet_id,
            sender_account: sender.root.account_id(),
            receiver_account: receiver.root.account_id(),
            receiving_device: receiver.device.device_id(),
            receiving_device_generation: receiver.device.generation(),
            recipient_manifest_id: receiver.proof.manifest.manifest_id,
            receipt_seq: 1,
            status: hub_core::wire::ReceiptStatus::RECEIVED,
            received_at_ms: 2_000,
            ext: Default::default(),
        })
        .unwrap();
    (delivery, receipt)
}

fn assert_pending_receipt_state(
    app: &HubApp,
    expected: &hub_store::OutboxDelivery,
    expected_payload: &[u8],
) {
    let delivery_id = expected.envelope.delivery_id;
    assert_eq!(
        app.store().outbox().get(delivery_id).unwrap(),
        Some(expected.clone())
    );
    assert_eq!(
        app.store().outbox().payload_source(delivery_id).unwrap(),
        Some(expected_payload.to_vec())
    );
    assert_eq!(
        app.store()
            .outbox()
            .archived_received_receipt_identity(delivery_id)
            .unwrap(),
        None
    );
    assert_eq!(
        app.store()
            .outbox()
            .status(delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
}

struct CapturingFriendRequestIngress {
    inner: FriendRequestIngress,
    inner_error: Arc<Mutex<Option<String>>>,
}

impl std::fmt::Debug for CapturingFriendRequestIngress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CapturingFriendRequestIngress")
            .finish()
    }
}

impl hub_net::FriendRequestService for CapturingFriendRequestIngress {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, hub_net::FriendRequestServiceError> {
        self.inner
            .receive_with_finalized_authority(peer, body, &authority)
            .map_err(|error| {
                *self.inner_error.lock().unwrap() = Some(format!("{error:?}"));
                hub_net::FriendRequestServiceError::Rejected("invalid friend control")
            })
    }
}

#[tokio::test]
async fn initial_friend_request_recaptures_guard_after_hub_card_authority_import() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 22);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 52);
    let sender_live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
    let receiver_account = receiver.root.account_id();
    let sender_account = sender.root.account_id();
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof = receiver.proof_bytes();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &receiver, RECEIVER_MNEMONIC, 52);
    assert!(
        app.store()
            .peer_governance()
            .snapshot(receiver_account, sender_account)
            .unwrap()
            .is_none()
    );

    let receipt = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof,
        fixed_time,
    )
    .unwrap()
    .receive_test(sender_live.peer(), FriendControlBody::Request(body))
    .unwrap();

    let current = app
        .store()
        .peer_governance()
        .snapshot(receiver_account, sender_account)
        .unwrap()
        .unwrap();
    assert!(!current.frontier.refresh_required);
    assert_eq!(
        current.operations,
        sender.proof.governance_operations.as_slice()
    );
    let current = validate_complete_governance(sender_account, &current.operations).unwrap();
    assert_eq!(
        current.reduction().manifest.as_ref().unwrap().manifest_id,
        sender.proof.manifest.manifest_id
    );
    assert_eq!(
        app.store().inbox().lookup_receipt(packet_id).unwrap(),
        Some(receipt.receipt)
    );
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&sender_account, |contact| contact.peer_account)
        .map(|index| &checkpoint.snapshot.id_body.contacts.as_slice()[index])
        .unwrap();
    assert_eq!(contact.state, hub_core::wire::ContactState::PENDING);
}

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
    .receive_test(sender_live.peer(), FriendControlBody::Request(body))
    .unwrap_err();
    assert!(
        matches!(
            &error,
            FriendIngressError::ArtifactAuthority(
                hub_store::ArtifactAuthorityIngressPrepareError::Evaluation(
                    hub_viewbase::ArtifactAuthorityEvaluationError::AuthorityRefreshRequired
                )
            )
        ),
        "unexpected stale-request error: {error:?}"
    );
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
    .receive_test(
        sender_live.peer(),
        FriendControlBody::Request(authored.request),
    )
    .unwrap();
    sender_app
        .deliveries()
        .apply_test_receipt_exchange(&receipt, 2_000)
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
    .receive_test(
        receiver_live.peer(),
        FriendControlBody::decision(accepted.decision),
    )
    .unwrap_err();
    assert!(
        matches!(
            &error,
            FriendIngressError::ArtifactAuthority(
                hub_store::ArtifactAuthorityIngressPrepareError::Evaluation(
                    hub_viewbase::ArtifactAuthorityEvaluationError::AuthorityRefreshRequired
                )
            )
        ),
        "unexpected stale-decision error: {error:?}"
    );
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
async fn historical_receipt_completes_pending_outbox_delivery_after_receiver_revoke() {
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
    .receive_test(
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

    assert_eq!(
        sender_app
            .deliveries()
            .apply_test_receipt_exchange(&receipt, 2_000)
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    let delivery_id = authored.delivery.envelope.delivery_id;
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .status(delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .archived_received_receipt_identity(delivery_id)
            .unwrap(),
        Some(hub_store::OutboxReceivedReceiptIdentity {
            delivery_revision: authored.delivery.envelope.delivery_revision,
            packet_id: authored.delivery.envelope.packet_id,
        })
    );
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .payload_source(delivery_id)
            .unwrap(),
        None
    );
    assert_eq!(
        sender_app
            .deliveries()
            .apply_test_receipt_exchange(&receipt, 2_100)
            .unwrap()
            .state,
        OutboxState::Delivered
    );
}

#[test]
fn historical_receipt_settles_after_revoke_committed_between_validation_and_apply() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 27);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 57);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &sender, SENDER_MNEMONIC, 27);
    app.store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    let (delivery, receipt) = queued_receipt(&app, &sender, &receiver, 212);
    let payload = encode_canonical_body(&request_payload_with_preview(
        &sender, &receiver, "Sender", "Sender",
    ))
    .unwrap();
    assert_pending_receipt_state(&app, &delivery, &payload);

    let validated = Arc::new(Barrier::new(2));
    let revoke_committed = Arc::new(Barrier::new(2));
    let apply_app = Arc::clone(&app);
    let apply_validated = Arc::clone(&validated);
    let apply_revoke_committed = Arc::clone(&revoke_committed);
    let receiver_manifest = receiver.proof.manifest.clone();
    let receipt_for_apply = receipt.clone();
    let apply = std::thread::spawn(move || {
        let verified = verify_receipt_for_manifest(&receipt_for_apply, &receiver_manifest).unwrap();
        apply_validated.wait();
        apply_revoke_committed.wait();
        apply_app
            .store()
            .outbox()
            .apply_receipt_with_historical_authority(verified, &receiver_manifest, 3_000)
    });

    validated.wait();
    app.store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            &governance_after_sender_revoke(&receiver),
        )
        .unwrap();
    revoke_committed.wait();
    assert_eq!(apply.join().unwrap().unwrap().state, OutboxState::Delivered);
    assert_eq!(
        app.store()
            .outbox()
            .archived_received_receipt_identity(delivery.envelope.delivery_id)
            .unwrap(),
        Some(hub_store::OutboxReceivedReceiptIdentity {
            delivery_revision: delivery.envelope.delivery_revision,
            packet_id: delivery.envelope.packet_id,
        })
    );
    assert_eq!(
        app.store()
            .outbox()
            .payload_source(delivery.envelope.delivery_id)
            .unwrap(),
        None
    );
    let replay = verify_receipt_for_manifest(&receipt, &receiver.proof.manifest).unwrap();
    assert_eq!(
        app.store()
            .outbox()
            .apply_receipt_with_historical_authority(replay, &receiver.proof.manifest, 4_000)
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    app.store()
        .outbox()
        .audit(SenderSelector {
            account_id: sender_account,
            device_id: sender.device.device_id(),
            device_generation: sender.device.generation(),
        })
        .unwrap();
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .outbox()
            .status(delivery.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    reopened
        .store()
        .outbox()
        .audit(SenderSelector {
            account_id: sender_account,
            device_id: sender.device.device_id(),
            device_generation: sender.device.generation(),
        })
        .unwrap();
}

#[test]
fn historical_receipt_settles_after_benign_frontier_advance() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 29);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 59);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &sender, SENDER_MNEMONIC, 29);
    app.store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    let (delivery, receipt) = queued_receipt(&app, &sender, &receiver, 214);
    let replay_receipt = receipt.clone();

    let validated = Arc::new(Barrier::new(2));
    let advance_committed = Arc::new(Barrier::new(2));
    let apply_app = Arc::clone(&app);
    let apply_validated = Arc::clone(&validated);
    let apply_advance_committed = Arc::clone(&advance_committed);
    let receiver_manifest = receiver.proof.manifest.clone();
    let apply = std::thread::spawn(move || {
        let verified = verify_receipt_for_manifest(&receipt, &receiver_manifest).unwrap();
        apply_validated.wait();
        apply_advance_committed.wait();
        apply_app
            .store()
            .outbox()
            .apply_receipt_with_historical_authority(verified, &receiver_manifest, 3_000)
    });

    validated.wait();
    let (new_governance, _) = governance_after_additional_device(&receiver);
    app.store()
        .peer_governance()
        .merge_verified_closure(sender_account, receiver_account, &new_governance)
        .unwrap();
    advance_committed.wait();
    assert_eq!(apply.join().unwrap().unwrap().state, OutboxState::Delivered);
    assert_eq!(
        app.store()
            .outbox()
            .archived_received_receipt_identity(delivery.envelope.delivery_id)
            .unwrap(),
        Some(hub_store::OutboxReceivedReceiptIdentity {
            delivery_revision: delivery.envelope.delivery_revision,
            packet_id: delivery.envelope.packet_id,
        })
    );
    assert_eq!(
        app.store()
            .outbox()
            .payload_source(delivery.envelope.delivery_id)
            .unwrap(),
        None
    );
    app.store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            &governance_after_sender_revoke(&receiver),
        )
        .unwrap();
    let replay = verify_receipt_for_manifest(&replay_receipt, &receiver.proof.manifest).unwrap();
    assert_eq!(
        app.store()
            .outbox()
            .apply_receipt_with_historical_authority(replay, &receiver.proof.manifest, 4_000)
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .outbox()
            .status(delivery.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
}

#[test]
fn historical_receipt_authority_does_not_mask_packet_or_manifest_mismatch() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 30);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 60);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &sender, SENDER_MNEMONIC, 30);
    app.store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    let (delivery, receipt) = queued_receipt(&app, &sender, &receiver, 215);
    let payload = encode_canonical_body(&request_payload_with_preview(
        &sender, &receiver, "Sender", "Sender",
    ))
    .unwrap();
    let (new_governance, new_manifest) = governance_after_additional_device(&receiver);
    app.store()
        .peer_governance()
        .merge_verified_closure(sender_account, receiver_account, &new_governance)
        .unwrap();

    let wrong_packet = receiver
        .device
        .sign_receipt(hub_core::receipt::ReceiptUnsigned {
            packet_id: hub_core::ids::PacketId::from_bytes([251; 32]),
            ..receipt.unsigned.clone()
        })
        .unwrap();
    let wrong_packet =
        verify_receipt_for_manifest(&wrong_packet, &receiver.proof.manifest).unwrap();
    assert!(matches!(
        app.store()
            .outbox()
            .apply_receipt_with_historical_authority(
                wrong_packet,
                &receiver.proof.manifest,
                3_000,
            ),
        Err(OutboxStoreError::ReceiptMismatch)
    ));
    assert_pending_receipt_state(&app, &delivery, &payload);

    let wrong_manifest = receiver
        .device
        .sign_receipt(hub_core::receipt::ReceiptUnsigned {
            recipient_manifest_id: new_manifest.manifest_id,
            ..receipt.unsigned
        })
        .unwrap();
    let wrong_manifest = verify_receipt_for_manifest(&wrong_manifest, &new_manifest).unwrap();
    assert!(matches!(
        app.store()
            .outbox()
            .apply_receipt_with_historical_authority(wrong_manifest, &new_manifest, 3_100),
        Err(OutboxStoreError::ReceiptMismatch)
    ));
    assert_pending_receipt_state(&app, &delivery, &payload);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_pending_receipt_state(&reopened, &delivery, &payload);
}

#[test]
fn historical_receipt_settles_after_benign_manifest_advance() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 31);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 61);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &sender, SENDER_MNEMONIC, 31);
    app.store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    let (delivery, receipt) = queued_receipt(&app, &sender, &receiver, 216);
    let (new_governance, _) = governance_after_additional_device(&receiver);
    app.store()
        .peer_governance()
        .merge_verified_closure(sender_account, receiver_account, &new_governance)
        .unwrap();
    let stale_verified = verify_receipt_for_manifest(&receipt, &receiver.proof.manifest).unwrap();

    assert_eq!(
        app.store()
            .outbox()
            .apply_receipt_with_historical_authority(
                stale_verified,
                &receiver.proof.manifest,
                3_000,
            )
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    assert_eq!(
        app.store()
            .outbox()
            .archived_received_receipt_identity(delivery.envelope.delivery_id)
            .unwrap(),
        Some(hub_store::OutboxReceivedReceiptIdentity {
            delivery_revision: delivery.envelope.delivery_revision,
            packet_id: delivery.envelope.packet_id,
        })
    );
    assert_eq!(
        app.store()
            .outbox()
            .payload_source(delivery.envelope.delivery_id)
            .unwrap(),
        None
    );
    let replay = verify_receipt_for_manifest(&receipt, &receiver.proof.manifest).unwrap();
    assert_eq!(
        app.store()
            .outbox()
            .apply_receipt_with_historical_authority(replay, &receiver.proof.manifest, 3_100)
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .outbox()
            .status(delivery.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    assert_eq!(
        reopened
            .store()
            .outbox()
            .archived_received_receipt_identity(delivery.envelope.delivery_id)
            .unwrap(),
        Some(hub_store::OutboxReceivedReceiptIdentity {
            delivery_revision: delivery.envelope.delivery_revision,
            packet_id: delivery.envelope.packet_id,
        })
    );
    assert_eq!(
        reopened
            .store()
            .outbox()
            .payload_source(delivery.envelope.delivery_id)
            .unwrap(),
        None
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
    .receive_test(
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
        .receive_test(sender_live.peer(), invalid_payload)
        .unwrap_err();
    assert!(
        matches!(
            &error,
            FriendPacketIngressError::ArtifactAuthority(
                hub_store::ArtifactAuthorityIngressPrepareError::Evaluation(
                    hub_viewbase::ArtifactAuthorityEvaluationError::AuthorityRefreshRequired
                )
            )
        ),
        "unexpected revoked-sender error: {error:?}"
    );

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
    let error = ingress
        .receive_from_mailbox_test(undecryptable)
        .unwrap_err();
    assert!(
        matches!(
            &error,
            FriendPacketIngressError::ArtifactAuthority(
                hub_store::ArtifactAuthorityIngressPrepareError::Evaluation(
                    hub_viewbase::ArtifactAuthorityEvaluationError::AuthorityRefreshRequired
                )
            )
        ),
        "unexpected revoked-sender mailbox error: {error:?}"
    );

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

#[tokio::test]
async fn direct_historical_packet_and_delayed_receipt_survive_restart_and_revoke() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 16);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 37);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let receiver_proof = receiver.proof_bytes();
    let sender_card = sender.card();
    let receiver_card = receiver.card();
    let (sender_advanced_governance, sender_advanced_manifest) =
        governance_after_additional_device(&sender);
    let (receiver_benign_governance, receiver_final_governance) =
        governance_after_additional_device_then_revoke_original(&receiver);
    let sender_directory = tempfile::tempdir().unwrap();
    let receiver_directory = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    install_local_account(&sender_app, &sender);
    install_local_account(&receiver_app, &receiver);
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);

    let sender_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof.clone(),
        activity_later_time,
    )
    .unwrap();
    let receiver_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        activity_receive_time,
    )
    .unwrap();
    let sender_endpoint =
        EndpointConfig::new(sender.endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let receiver_endpoint =
        EndpointConfig::new(receiver.endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let sender_router = HubRouterBuilder::new(sender_endpoint)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(sender_ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let receiver_request_error = Arc::new(Mutex::new(None));
    let receiver_router = HubRouterBuilder::new(receiver_endpoint)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(CapturingFriendRequestIngress {
                inner: receiver_ingress,
                inner_error: Arc::clone(&receiver_request_error),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let control_client = FriendRequestClient::new();
    let authored = sender_app
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            &sender_card,
            &receiver_card,
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            ACTIVITY_BASE_MS + 1_000,
            &mut PatternEntropy(230),
        )
        .unwrap();
    let sender_historical_manifest = &sender.proof.manifest;
    let sender_historical_device = sender_historical_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == authored.request.packet.from_device)
        .unwrap();
    assert_eq!(
        sender_card.unsigned.account_id,
        authored.request.packet.from_account
    );
    assert_eq!(
        sender_card.unsigned.manifest_id,
        authored.request.packet.sender_manifest_id
    );
    assert_eq!(
        sender_card.unsigned.manifest_generation,
        sender_historical_manifest.id_body.generation
    );
    assert_eq!(
        sender_card.unsigned.signer_device_id,
        authored.request.packet.from_device
    );
    assert_eq!(
        sender_card.unsigned.signer_device_generation,
        authored.request.packet.from_device_generation
    );
    assert_eq!(
        sender_card.unsigned.signer_public_key,
        sender_historical_device.signing_public_key
    );
    assert_eq!(
        sender_card.unsigned.iroh_endpoint_id,
        sender_historical_device.iroh_endpoint_id
    );
    assert_eq!(
        sender_card.unsigned.mailbox_inbox_id,
        sender_historical_manifest.id_body.mailbox_inbox_id
    );
    let request_result = control_client
        .send(
            sender_router.endpoint(),
            receiver_router.endpoint().addr(),
            &FriendControlBody::Request(authored.request.clone()),
            &authored.authority_plan,
        )
        .await;
    let request_error = receiver_request_error.lock().unwrap().clone();
    let request_receipt = request_result.unwrap_or_else(|error| {
        panic!(
            "friend request transport error: {error:?}; receiver ingress error: {request_error:?}"
        )
    });
    sender_app
        .deliveries()
        .apply_receipt_exchange(&request_receipt, ACTIVITY_BASE_MS + 2_100)
        .unwrap();
    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof.clone(),
            &receiver_card,
            sender_account,
            authored.request_id,
            ACTIVITY_BASE_MS + 2_500,
            &mut PatternEntropy(231),
        )
        .unwrap();
    let decision_receipt = control_client
        .send(
            receiver_router.endpoint(),
            sender_router.endpoint().addr(),
            &FriendControlBody::decision(accepted.decision),
            &accepted.authority_plan,
        )
        .await
        .unwrap();
    receiver_app
        .deliveries()
        .apply_receipt_exchange(&decision_receipt, ACTIVITY_BASE_MS + 3_100)
        .unwrap();
    let sender_checkpoint = sender_app.rebuild_account_view(sender_account).unwrap();
    assert!(
        sender_checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == receiver_account
                    && contact.state == hub_core::wire::ContactState::ACCEPTED
            })
    );
    let receiver_checkpoint = receiver_app.rebuild_account_view(receiver_account).unwrap();
    assert!(
        receiver_checkpoint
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

    let authored_packet = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sender_device),
            sender_proof.clone(),
            receiver_account,
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
            b"immutable direct archived message",
            ACTIVITY_BASE_MS + 3_200,
            &mut PatternEntropy(232),
        )
        .unwrap()
        .prepare_for_test(&sender_app, &sender_device);
    let envelope = authored_packet.packet.packet.clone();
    let packet_id = envelope.packet_id;
    let delivery_id = envelope.delivery_id;
    let delivery_revision = envelope.delivery_revision;
    let ciphertext = envelope.ciphertext.clone();
    let canonical_envelope = encode_canonical_body(&envelope).unwrap();
    let original_sender_manifest = envelope.sender_manifest_id;
    assert_eq!(original_sender_manifest, sender.proof.manifest.manifest_id);
    assert_eq!(envelope.from_device, sender_device.device_id());

    let sender_advanced =
        validate_complete_governance(sender_account, &sender_advanced_governance).unwrap();
    sender_app
        .store()
        .governance()
        .merge_closure(
            &sender_advanced_governance,
            sender_advanced.reduction().governance_heads.as_slice(),
        )
        .unwrap();
    sender_app
        .rebuild_current_account_authority(sender_account)
        .unwrap();
    let sender_current_m2 = sender_app
        .current_manifest_authority(sender_account)
        .unwrap();
    assert_ne!(
        sender_advanced_manifest.manifest_id,
        original_sender_manifest
    );
    assert_eq!(sender_current_m2.manifest(), &sender_advanced_manifest);
    assert_eq!(
        sender_current_m2.operations(),
        sender_advanced_governance.as_slice()
    );
    assert_eq!(
        sender_current_m2
            .manifest()
            .id_body
            .governance_heads
            .as_slice(),
        sender_advanced.reduction().governance_heads.as_slice()
    );

    sender_router.shutdown().await.unwrap();
    receiver_router.shutdown().await.unwrap();
    drop(sender_router);
    drop(receiver_router);
    drop(sender_app);
    drop(receiver_app);

    let sender_app = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    sender_app
        .rebuild_current_account_authority(sender_account)
        .unwrap();
    let sender_current_m2 = sender_app
        .current_manifest_authority(sender_account)
        .unwrap();
    assert_eq!(sender_current_m2.manifest(), &sender_advanced_manifest);
    assert_eq!(
        sender_current_m2.operations(),
        sender_advanced_governance.as_slice()
    );
    assert_eq!(
        sender_current_m2
            .manifest()
            .id_body
            .governance_heads
            .as_slice(),
        sender_advanced.reduction().governance_heads.as_slice()
    );
    let sender_checkpoint = sender_app.rebuild_account_view(sender_account).unwrap();
    assert!(
        sender_checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == receiver_account
                    && contact.state == hub_core::wire::ContactState::ACCEPTED
            })
    );
    receiver_app
        .rebuild_current_account_authority(receiver_account)
        .unwrap();
    let receiver_checkpoint = receiver_app.rebuild_account_view(receiver_account).unwrap();
    assert!(
        receiver_checkpoint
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
    let sender_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof,
        activity_later_time,
    )
    .unwrap();
    let receiver_packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof,
        activity_later_time,
    )
    .unwrap();
    let sender_endpoint =
        EndpointConfig::new(sender.endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let receiver_endpoint =
        EndpointConfig::new(receiver.endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let sender_router = HubRouterBuilder::new(sender_endpoint)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(sender_ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let post_commit = Arc::new(AtomicBool::new(false));
    let packet_inner_error = Arc::new(Mutex::new(None));
    let receiver_router = HubRouterBuilder::new(receiver_endpoint)
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(DropFirstPacketReceipt {
                inner: receiver_packet_ingress,
                drop_next: AtomicBool::new(true),
                post_commit: Arc::clone(&post_commit),
                inner_error: Arc::clone(&packet_inner_error),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let refreshed_receiver_card = card_for_endpoint_route(
        &receiver.root,
        receiver_device.as_ref(),
        &receiver.proof,
        &receiver_router.endpoint().addr(),
        2,
        1,
        ACTIVITY_BASE_MS + 3_200,
    );
    sender_app
        .import_hub_card(&refreshed_receiver_card)
        .unwrap();
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .len(),
        1
    );
    let route_due = sender_app
        .store()
        .outbox()
        .pending_due_for_route(u64::MAX, sender_account, receiver_account, 10)
        .unwrap();
    assert_eq!(
        route_due.len(),
        1,
        "expected one owner for sender-to-receiver route; got {}",
        route_due.len()
    );
    assert_eq!(
        route_due[0].envelope.delivery_id, delivery_id,
        "route query selected a different delivery"
    );
    let scheduled_retry = sender_app
        .store()
        .outbox()
        .get(delivery_id)
        .unwrap()
        .unwrap();
    let retry_now = scheduled_retry.next_retry_at_ms;
    if let Some(expires_at_ms) = scheduled_retry.envelope.expires_at_ms {
        assert!(retry_now <= expires_at_ms);
    }
    let retry_route = DeliveryRetryRoute::new(
        &sender_app,
        Arc::clone(&sender_device),
        sender_account,
        receiver_account,
        retry_now,
    )
    .unwrap();
    let mut retry_runtime = DeliveryRetryRuntime::spawn(
        Arc::clone(&sender_app),
        sender_router.endpoint().clone(),
        Arc::clone(&sender_device),
        Vec::new(),
        DeliveryRetryRuntimeConfig::new(
            Duration::from_secs(3_600),
            10,
            RetryPolicy::new(60_000, 60_000).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let startup = retry_runtime.wait_startup().await.unwrap();
    assert_eq!(startup.routes_considered, 0);
    assert_eq!(startup.attempted, 0);
    retry_runtime.upsert_route(retry_route).await.unwrap();
    let first_retry = retry_runtime.flush_now(retry_now).await.unwrap();
    retry_runtime.shutdown().await.unwrap();
    let post_retry_status = sender_app.store().outbox().status(delivery_id).unwrap();
    let sender_contact_state = sender_app
        .store()
        .account_views()
        .load_current_checkpoint(sender_account)
        .ok()
        .flatten()
        .and_then(|checkpoint| {
            checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .find(|contact| contact.peer_account == receiver_account)
                .map(|contact| format!("{:?}", contact.state))
        });
    assert_eq!(
        first_retry.attempted, 1,
        "retry report: {first_retry:?}; post-flush outbox status: {post_retry_status:?}; sender contact state: {sender_contact_state:?}"
    );
    assert_eq!(first_retry.deferred, 1);
    let receiver_packet_after_retry = receiver_app
        .store()
        .inbox()
        .lookup_packet(packet_id)
        .unwrap();
    let receiver_receipt_after_retry = receiver_app
        .store()
        .inbox()
        .lookup_receipt(packet_id)
        .unwrap();
    let packet_inner_error = packet_inner_error.lock().unwrap().clone();
    assert!(
        post_commit.load(Ordering::Acquire),
        "retry report: {first_retry:?}; receiver packet: {receiver_packet_after_retry:?}; receiver receipt: {receiver_receipt_after_retry:?}; packet ingress error: {packet_inner_error:?}"
    );
    let receiver_peer_m2 = receiver_app
        .store()
        .peer_governance()
        .snapshot(receiver_account, sender_account)
        .unwrap()
        .unwrap();
    assert!(!receiver_peer_m2.frontier.refresh_required);
    assert_eq!(receiver_peer_m2.frontier.local_account, receiver_account);
    assert_eq!(receiver_peer_m2.frontier.peer_account, sender_account);
    assert_eq!(receiver_peer_m2.frontier.record_count, 2);
    assert_eq!(
        receiver_peer_m2.operations,
        sender_advanced_governance.as_slice()
    );
    let receiver_checkpoint_after_ingress = receiver_app
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    assert_eq!(
        receiver_checkpoint_after_ingress
            .frontier
            .peer_governance
            .as_slice(),
        std::slice::from_ref(&receiver_peer_m2.frontier)
    );

    let pending = sender_app
        .store()
        .outbox()
        .get(delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(pending.envelope.packet_id, packet_id);
    assert_eq!(pending.envelope.delivery_revision, delivery_revision);
    assert_eq!(
        pending.envelope.sender_manifest_id,
        original_sender_manifest
    );
    assert_eq!(pending.envelope.ciphertext, ciphertext);
    assert_eq!(
        encode_canonical_body(&pending.envelope).unwrap(),
        canonical_envelope
    );
    let stored_receipt = receiver_app
        .store()
        .inbox()
        .lookup_receipt(packet_id)
        .unwrap()
        .unwrap();
    let receiver_packet_before_replay = receiver_app
        .store()
        .inbox()
        .lookup_packet(packet_id)
        .unwrap();
    assert_eq!(receiver_packet_before_replay, Some(envelope.clone()));
    let receiver_receipt_before_replay = receiver_app
        .store()
        .inbox()
        .lookup_receipt(packet_id)
        .unwrap();
    assert_eq!(receiver_receipt_before_replay, Some(stored_receipt.clone()));
    let receiver_archive_before_replay = receiver_app
        .store()
        .message_archive()
        .page(receiver_account, sender_account, None, 10)
        .unwrap();
    assert_eq!(receiver_archive_before_replay.messages.len(), 1);
    assert_eq!(
        receiver_archive_before_replay.messages[0].packet_id(),
        packet_id
    );
    let receiver_checkpoint_before_replay = receiver_app
        .store()
        .account_views()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    let receiver_peer_before_replay = receiver_app
        .store()
        .peer_governance()
        .snapshot(receiver_account, sender_account)
        .unwrap();

    let retry_authority = sender_app
        .prepare_packet_authority(&pending.envelope, sender_device.as_ref())
        .unwrap();
    let retried_body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: retry_authority.carrier,
        packet: pending.envelope.clone(),
    };
    assert_eq!(retried_body.packet.packet_id, packet_id);
    assert_eq!(retried_body.packet.ciphertext, ciphertext);
    assert_eq!(
        encode_canonical_body(&retried_body.packet).unwrap(),
        canonical_envelope
    );
    let held_receipt = FriendPacketClient::new()
        .send(
            sender_router.endpoint(),
            receiver_router.endpoint().addr(),
            &retried_body,
            &retry_authority.page_plan,
        )
        .await
        .unwrap();
    assert_eq!(held_receipt.body.receipt, stored_receipt);
    assert_eq!(
        receiver_app
            .store()
            .inbox()
            .lookup_packet(packet_id)
            .unwrap(),
        receiver_packet_before_replay
    );
    assert_eq!(
        receiver_app
            .store()
            .inbox()
            .lookup_receipt(packet_id)
            .unwrap(),
        receiver_receipt_before_replay
    );
    assert_eq!(
        receiver_app
            .store()
            .message_archive()
            .page(receiver_account, sender_account, None, 10)
            .unwrap(),
        receiver_archive_before_replay
    );
    assert_eq!(
        receiver_app
            .store()
            .account_views()
            .load_current_checkpoint(receiver_account)
            .unwrap()
            .unwrap(),
        receiver_checkpoint_before_replay
    );
    assert_eq!(
        receiver_app
            .store()
            .peer_governance()
            .snapshot(receiver_account, sender_account)
            .unwrap(),
        receiver_peer_before_replay
    );

    sender_router.shutdown().await.unwrap();
    receiver_router.shutdown().await.unwrap();
    drop(sender_router);
    drop(receiver_router);

    let receiver_benign =
        validate_complete_governance(receiver_account, &receiver_benign_governance).unwrap();
    receiver_app
        .store()
        .governance()
        .merge_closure(
            &receiver_benign_governance,
            receiver_benign.reduction().governance_heads.as_slice(),
        )
        .unwrap();
    receiver_app
        .rebuild_current_account_authority(receiver_account)
        .unwrap();
    let receiver_current_m2 = receiver_app
        .current_manifest_authority(receiver_account)
        .unwrap();
    let receiver_m2_manifest = receiver_benign
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    assert_eq!(receiver_current_m2.manifest(), &receiver_m2_manifest);
    assert_eq!(
        receiver_current_m2.operations(),
        receiver_benign_governance.as_slice()
    );
    assert_eq!(
        receiver_current_m2
            .manifest()
            .id_body
            .governance_heads
            .as_slice(),
        receiver_benign.reduction().governance_heads.as_slice()
    );
    assert!(
        receiver_current_m2
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == receiver_device.device_id()
                    && entry.device_generation == receiver_device.generation()
            })
    );
    let receiver_survivor = receiver_current_m2
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id != receiver_device.device_id()
                || entry.device_generation != receiver_device.generation()
        })
        .unwrap();
    let receiver_survivor_id = receiver_survivor.device_id;
    let receiver_survivor_generation = receiver_survivor.device_generation;
    let receiver_final =
        validate_complete_governance(receiver_account, &receiver_final_governance).unwrap();
    receiver_app
        .store()
        .governance()
        .merge_closure(
            &receiver_final_governance,
            receiver_final.reduction().governance_heads.as_slice(),
        )
        .unwrap();
    receiver_app
        .rebuild_current_account_authority(receiver_account)
        .unwrap();
    let receiver_current_m3 = receiver_app
        .current_manifest_authority(receiver_account)
        .unwrap();
    let receiver_m3_manifest = receiver_final
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    assert_eq!(receiver_current_m3.manifest(), &receiver_m3_manifest);
    assert_eq!(
        receiver_current_m3.operations(),
        receiver_final_governance.as_slice()
    );
    assert_eq!(
        receiver_current_m3
            .manifest()
            .id_body
            .governance_heads
            .as_slice(),
        receiver_final.reduction().governance_heads.as_slice()
    );
    assert!(
        receiver_current_m3
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .all(|entry| {
                entry.device_id != receiver_device.device_id()
                    || entry.device_generation != receiver_device.generation()
            })
    );
    assert!(
        receiver_current_m3
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == receiver_survivor_id
                    && entry.device_generation == receiver_survivor_generation
            })
    );
    sender_app
        .store()
        .peer_governance()
        .merge_verified_closure(sender_account, receiver_account, &receiver_final_governance)
        .unwrap();
    let sender_peer_m3 = sender_app
        .store()
        .peer_governance()
        .snapshot(sender_account, receiver_account)
        .unwrap()
        .unwrap();
    assert!(!sender_peer_m3.frontier.refresh_required);
    assert_eq!(sender_peer_m3.frontier.local_account, sender_account);
    assert_eq!(sender_peer_m3.frontier.peer_account, receiver_account);
    assert_eq!(sender_peer_m3.frontier.record_count, 3);
    assert_eq!(
        sender_peer_m3.operations,
        receiver_final_governance.as_slice()
    );
    drop(sender_app);
    drop(receiver_app);

    let sender_app = HubApp::open(Some(sender_directory.path())).unwrap();
    let receiver_app = HubApp::open(Some(receiver_directory.path())).unwrap();
    sender_app
        .rebuild_current_account_authority(sender_account)
        .unwrap();
    let sender_current_m2 = sender_app
        .current_manifest_authority(sender_account)
        .unwrap();
    assert_eq!(sender_current_m2.manifest(), &sender_advanced_manifest);
    assert_eq!(
        sender_current_m2.operations(),
        sender_advanced_governance.as_slice()
    );
    assert_eq!(
        sender_current_m2
            .manifest()
            .id_body
            .governance_heads
            .as_slice(),
        sender_advanced.reduction().governance_heads.as_slice()
    );
    receiver_app
        .rebuild_current_account_authority(receiver_account)
        .unwrap();
    let receiver_current_m3 = receiver_app
        .current_manifest_authority(receiver_account)
        .unwrap();
    assert_eq!(receiver_current_m3.manifest(), &receiver_m3_manifest);
    assert_eq!(
        receiver_current_m3.operations(),
        receiver_final_governance.as_slice()
    );
    assert_eq!(
        receiver_current_m3
            .manifest()
            .id_body
            .governance_heads
            .as_slice(),
        receiver_final.reduction().governance_heads.as_slice()
    );
    assert!(
        receiver_current_m3
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .all(|entry| {
                entry.device_id != receiver_device.device_id()
                    || entry.device_generation != receiver_device.generation()
            })
    );
    assert!(
        receiver_current_m3
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == receiver_survivor_id
                    && entry.device_generation == receiver_survivor_generation
            })
    );
    assert_eq!(
        sender_app
            .store()
            .peer_governance()
            .snapshot(sender_account, receiver_account)
            .unwrap(),
        Some(sender_peer_m3)
    );
    assert_eq!(
        receiver_app
            .store()
            .peer_governance()
            .snapshot(receiver_account, sender_account)
            .unwrap(),
        Some(receiver_peer_m2.clone())
    );
    let receiver_checkpoint_after_reopen =
        receiver_app.rebuild_account_view(receiver_account).unwrap();
    assert_eq!(
        receiver_checkpoint_after_reopen
            .frontier
            .peer_governance
            .as_slice(),
        std::slice::from_ref(&receiver_peer_m2.frontier)
    );
    assert_eq!(
        sender_app
            .deliveries()
            .apply_receipt_exchange(&held_receipt, ACTIVITY_BASE_MS + 4_000)
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    let settled_delivery = sender_app.store().outbox().get(delivery_id).unwrap();
    let settled_status = sender_app.store().outbox().status(delivery_id).unwrap();
    let settled_payload = sender_app
        .store()
        .outbox()
        .payload_source(delivery_id)
        .unwrap();
    let settled_receipt_identity = sender_app
        .store()
        .outbox()
        .archived_received_receipt_identity(delivery_id)
        .unwrap();
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .payload_source(delivery_id)
            .unwrap(),
        None
    );
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .archived_received_receipt_identity(delivery_id)
            .unwrap(),
        Some(hub_store::OutboxReceivedReceiptIdentity {
            delivery_revision,
            packet_id,
        })
    );
    assert_eq!(
        sender_app
            .deliveries()
            .apply_receipt_exchange(&held_receipt, ACTIVITY_BASE_MS + 4_100)
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    assert_eq!(
        sender_app.store().outbox().get(delivery_id).unwrap(),
        settled_delivery
    );
    assert_eq!(
        sender_app.store().outbox().status(delivery_id).unwrap(),
        settled_status
    );
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .payload_source(delivery_id)
            .unwrap(),
        settled_payload
    );
    assert_eq!(
        sender_app
            .store()
            .outbox()
            .archived_received_receipt_identity(delivery_id)
            .unwrap(),
        settled_receipt_identity
    );
    assert_eq!(
        receiver_app
            .store()
            .inbox()
            .lookup_packet(packet_id)
            .unwrap(),
        Some(envelope)
    );
    assert_eq!(
        receiver_app
            .store()
            .message_archive()
            .page(receiver_account, sender_account, None, 10)
            .unwrap()
            .messages
            .len(),
        1
    );
}

fn governance_after_sender_revoke(
    sender: &AccountFixture,
) -> Vec<hub_core::governance::GovernanceEnvelope> {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(210)).unwrap();
    let endpoint_secret = SecretKey::from_bytes(&[211; 32]);
    let endpoint_id = IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes());
    let initial = sender.proof.governance_operations.as_slice()[0].clone();
    let authorize = sender
        .root
        .authorize_device(
            &device,
            endpoint_id,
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

fn governance_after_additional_device(
    account: &AccountFixture,
) -> (
    Vec<hub_core::governance::GovernanceEnvelope>,
    hub_core::manifest::DeviceManifest,
) {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(220)).unwrap();
    let endpoint_secret = SecretKey::from_bytes(&[221; 32]);
    let endpoint_id = IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes());
    let initial = account.proof.governance_operations.as_slice()[0].clone();
    let authorize = account
        .root
        .authorize_device(
            &device,
            endpoint_id,
            account.proof.manifest.id_body.mailbox_inbox_id,
            GovernanceRefs::new(vec![initial.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let mut governance = vec![initial, authorize];
    governance.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    let manifest = validate_complete_governance(account.root.account_id(), &governance)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    (governance, manifest)
}

fn governance_after_additional_device_then_revoke_original(
    account: &AccountFixture,
) -> (
    Vec<hub_core::governance::GovernanceEnvelope>,
    Vec<hub_core::governance::GovernanceEnvelope>,
) {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(222)).unwrap();
    let endpoint_secret = SecretKey::from_bytes(&[223; 32]);
    let endpoint_id = IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes());
    let initial = account.proof.governance_operations.as_slice()[0].clone();
    let authorize = account
        .root
        .authorize_device(
            &device,
            endpoint_id,
            account.proof.manifest.id_body.mailbox_inbox_id,
            GovernanceRefs::new(vec![initial.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let mut benign = vec![initial.clone(), authorize.clone()];
    benign.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    let revoke = account
        .root
        .revoke_device(
            account.device.device_id(),
            account.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![authorize.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let mut final_closure = vec![initial, authorize, revoke];
    final_closure.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
    (benign, final_closure)
}

fn card_for_endpoint_route(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    proof: &ManifestGovernanceProof,
    endpoint: &iroh::EndpointAddr,
    rotation_epoch: u32,
    route_generation: u64,
    issued_at_ms: u64,
) -> hub_core::hub_card::HubCard {
    let direct_addresses = endpoint
        .ip_addrs()
        .map(|address| match address {
            std::net::SocketAddr::V4(address) => hub_core::manifest::DirectRouteAddress::Ipv4 {
                octets: address.ip().octets(),
                port: address.port(),
            },
            std::net::SocketAddr::V6(address) => hub_core::manifest::DirectRouteAddress::Ipv6 {
                octets: address.ip().octets(),
                port: address.port(),
            },
        })
        .collect();
    let route = device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation,
            issued_at_ms,
            expires_at_ms: issued_at_ms + 600_000,
            hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(direct_addresses).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let entry = proof
        .manifest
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
            rotation_epoch,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: entry.iroh_endpoint_id,
            route: Some(route),
            manifest_id: proof.manifest.manifest_id,
            manifest_generation: proof.manifest.id_body.generation,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
            ),
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: proof.manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: FriendSubmissionSecret::from_bytes([91; 16]),
        })
        .unwrap()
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
    let source = ArtifactAuthorityEvidenceSource::new(
        sender_proof.manifest.clone(),
        Arc::from(sender_proof.governance_operations.as_slice().to_vec()),
        Some(ManifestProofBytes::new(encode_canonical_body(sender_proof).unwrap()).unwrap()),
    )
    .unwrap();
    let current = sender
        .sign_current_carriage_proof(CurrentCarriageProofUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            subject: ArtifactSubject::packet(packet.packet_id),
            signer_device_id: sender.device_id(),
            signer_device_generation: sender.generation(),
            current_authority: source.commitment().clone(),
        })
        .unwrap();
    FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: prepare_packet_authority(&packet, source.clone(), Some((current, source)))
            .unwrap()
            .into_parts()
            .0,
        packet,
    }
}
