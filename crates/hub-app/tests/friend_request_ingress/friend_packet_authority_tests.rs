use super::*;
use std::sync::Barrier;

use hub_store::{OutboxState, OutboxStoreError};

fn queued_receipt(
    app: &HubApp,
    sender: &AccountFixture,
    receiver: &AccountFixture,
    marker: u8,
) -> (hub_store::OutboxDelivery, hub_core::receipt::Receipt) {
    let selector = SenderSelector {
        account_id: sender.root.account_id(),
        device_id: sender.device.device_id(),
        device_generation: sender.device.generation(),
    };
    let delivery = app
        .deliveries()
        .enqueue_with_payload_source(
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
                        kind: PacketKind::GENERIC,
                        content_type: ContentType::new("application/octet-stream".to_owned())
                            .unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    b"receipt frontier race",
                    entropy,
                )?;
                Ok((envelope, vec![marker; 32]))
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
    .receive(sender_live.peer(), FriendControlBody::Request(body))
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

#[test]
fn receipt_guard_rejects_revoke_committed_between_capture_and_apply() {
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
    let payload = vec![212; 32];
    assert_pending_receipt_state(&app, &delivery, &payload);

    let validated = Arc::new(Barrier::new(2));
    let revoke_committed = Arc::new(Barrier::new(2));
    let apply_app = Arc::clone(&app);
    let apply_validated = Arc::clone(&validated);
    let apply_revoke_committed = Arc::clone(&revoke_committed);
    let receiver_manifest = receiver.proof.manifest.clone();
    let apply = std::thread::spawn(move || {
        let (_, guard) = apply_app
            .store()
            .peer_governance()
            .snapshot_with_guard(sender_account, receiver_account)
            .unwrap();
        let verified = verify_receipt_for_manifest(&receipt, &receiver_manifest).unwrap();
        apply_validated.wait();
        apply_revoke_committed.wait();
        apply_app
            .store()
            .outbox()
            .apply_receipt(verified, &guard, 3_000)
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
    assert!(matches!(
        apply.join().unwrap(),
        Err(OutboxStoreError::PeerGovernanceFrontierChanged)
    ));
    assert_pending_receipt_state(&app, &delivery, &payload);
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
    assert_pending_receipt_state(&reopened, &delivery, &payload);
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
fn receipt_guard_rejects_frontier_inserted_after_absent_capture() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 28);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 58);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &sender, SENDER_MNEMONIC, 28);
    let (delivery, receipt) = queued_receipt(&app, &sender, &receiver, 213);
    let payload = vec![213; 32];
    assert_pending_receipt_state(&app, &delivery, &payload);

    let validated = Arc::new(Barrier::new(2));
    let frontier_inserted = Arc::new(Barrier::new(2));
    let apply_app = Arc::clone(&app);
    let apply_validated = Arc::clone(&validated);
    let apply_frontier_inserted = Arc::clone(&frontier_inserted);
    let receiver_manifest = receiver.proof.manifest.clone();
    let apply = std::thread::spawn(move || {
        let (snapshot, guard) = apply_app
            .store()
            .peer_governance()
            .snapshot_with_guard(sender_account, receiver_account)
            .unwrap();
        assert!(snapshot.is_none());
        let verified = verify_receipt_for_manifest(&receipt, &receiver_manifest).unwrap();
        apply_validated.wait();
        apply_frontier_inserted.wait();
        apply_app
            .store()
            .outbox()
            .apply_receipt(verified, &guard, 3_000)
    });

    validated.wait();
    app.store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    frontier_inserted.wait();
    assert!(matches!(
        apply.join().unwrap(),
        Err(OutboxStoreError::PeerGovernanceFrontierChanged)
    ));
    assert_pending_receipt_state(&app, &delivery, &payload);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_pending_receipt_state(&reopened, &delivery, &payload);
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
fn receipt_guard_allows_unchanged_frontier_after_barrier() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 29);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 59);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &sender, SENDER_MNEMONIC, 29);
    let frontier = app
        .store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    let (delivery, receipt) = queued_receipt(&app, &sender, &receiver, 214);
    let (_, replay_guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(sender_account, receiver_account)
        .unwrap();
    let replay_receipt = receipt.clone();

    let validated = Arc::new(Barrier::new(2));
    let unchanged_confirmed = Arc::new(Barrier::new(2));
    let apply_app = Arc::clone(&app);
    let apply_validated = Arc::clone(&validated);
    let apply_unchanged_confirmed = Arc::clone(&unchanged_confirmed);
    let receiver_manifest = receiver.proof.manifest.clone();
    let expected_frontier = frontier.clone();
    let apply = std::thread::spawn(move || {
        let (snapshot, guard) = apply_app
            .store()
            .peer_governance()
            .snapshot_with_guard(sender_account, receiver_account)
            .unwrap();
        assert_eq!(snapshot.unwrap().frontier, expected_frontier);
        let verified = verify_receipt_for_manifest(&receipt, &receiver_manifest).unwrap();
        apply_validated.wait();
        apply_unchanged_confirmed.wait();
        apply_app
            .store()
            .outbox()
            .apply_receipt(verified, &guard, 3_000)
    });

    validated.wait();
    assert_eq!(
        app.store()
            .peer_governance()
            .snapshot(sender_account, receiver_account)
            .unwrap()
            .unwrap()
            .frontier,
        frontier
    );
    unchanged_confirmed.wait();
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
            .apply_receipt(replay, &replay_guard, 4_000)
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
fn stale_receipt_guard_does_not_mask_packet_or_manifest_mismatch() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 30);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 60);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    install_initial_account(&app, &sender, SENDER_MNEMONIC, 30);
    app.store()
        .peer_governance()
        .merge_verified_closure(
            sender_account,
            receiver_account,
            receiver.proof.governance_operations.as_slice(),
        )
        .unwrap();
    let (_, stale_guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(sender_account, receiver_account)
        .unwrap();
    let (delivery, receipt) = queued_receipt(&app, &sender, &receiver, 215);
    let payload = vec![215; 32];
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
            .apply_receipt(wrong_packet, &stale_guard, 3_000),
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
            .apply_receipt(wrong_manifest, &stale_guard, 3_100),
        Err(OutboxStoreError::ReceiptMismatch)
    ));
    assert_pending_receipt_state(&app, &delivery, &payload);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_pending_receipt_state(&reopened, &delivery, &payload);
}

#[test]
fn current_receipt_guard_rejects_receipt_verified_against_stale_manifest() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 31);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 61);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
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
    let payload = vec![216; 32];
    let (new_governance, _) = governance_after_additional_device(&receiver);
    app.store()
        .peer_governance()
        .merge_verified_closure(sender_account, receiver_account, &new_governance)
        .unwrap();
    let (_, current_guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(sender_account, receiver_account)
        .unwrap();
    let stale_verified = verify_receipt_for_manifest(&receipt, &receiver.proof.manifest).unwrap();

    assert!(matches!(
        app.store()
            .outbox()
            .apply_receipt(stale_verified, &current_guard, 3_000),
        Err(OutboxStoreError::ReceiptAuthorityMismatch)
    ));
    assert_pending_receipt_state(&app, &delivery, &payload);
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_pending_receipt_state(&reopened, &delivery, &payload);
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

fn governance_after_additional_device(
    account: &AccountFixture,
) -> (
    Vec<hub_core::governance::RootGovernanceEnvelope>,
    hub_core::manifest::DeviceManifest,
) {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(220)).unwrap();
    let endpoint_secret = SecretKey::from_bytes(&[221; 32]);
    let binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: account.root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let initial = account.proof.governance_operations.as_slice()[0].clone();
    let authorize = account
        .root
        .authorize_device(
            &device,
            binding,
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
