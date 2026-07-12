use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_app::{
    DeliveryRetryRoute, DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, DeliveryRetryTrigger,
    FriendIngressError, FriendPacketAuthoringError, FriendPacketIngress, FriendPacketIngressError,
    FriendRequestIngress, HubApp, RetryPolicy,
};
use hub_core::{
    bounded::BoundedBytes,
    codec::{encode_canonical_body, encode_canonical_body_v2},
    friend::{
        FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendPacketBody, FriendRequestBody,
        FriendRequestPayload, ReceiptBody,
    },
    governance::GovernanceRefsV1,
    hub_card::HubCardUnsignedV1,
    ids::{DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddressesV1, GovernanceProofOperationsV1, ManifestGovernanceProofV1,
        ManifestProofBytesV1, RelayUrlsV1, TransportBindingUnsignedV1,
    },
    message::MessageTypeV2,
    relationship::{
        RelationshipCausalParentsV1, RelationshipContactRequestedV1, RelationshipEventIdBodyV1,
        RelationshipEventUnsignedV1, RelationshipLaneEventsV1, RelationshipLaneProofV1,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrierV2,
    wire::{
        ContentTypeV1, FriendSubmissionSecretV1, PacketKindV1, PayloadClassV1,
        RelationshipEventKindV1, WireVersionV1,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadataV1,
    RootSigningKey, encrypt_packet, verify_receipt_for_manifest,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, FriendControlBody,
    FriendPacketClient, FriendPacketHandler, FriendPacketService, FriendPacketServiceError,
    FriendRequestClient, FriendRequestHandler, HubDialer, HubProtocol, HubRouterBuilder,
    ProtocolLimits, read_frame_v2, write_v2_frame,
};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::SecretKey;

const SENDER_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const RECEIVER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct AccountFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    proof: ManifestGovernanceProofV1,
    endpoint: iroh::EndpointId,
}

impl AccountFixture {
    fn new(mnemonic: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint = SecretKey::from_bytes(&[marker.wrapping_add(20); 32]).public();
        let binding = device
            .sign_transport_binding(TransportBindingUnsignedV1 {
                version: WireVersionV1::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes(*endpoint.as_bytes()),
                addressing_generation: 1,
                direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
                relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorize = root
            .authorize_device(
                &device,
                binding,
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefsV1::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            root,
            device,
            proof: ManifestGovernanceProofV1 {
                version: WireVersionV1::new(),
                manifest,
                governance_operations: GovernanceProofOperationsV1::new(vec![authorize]).unwrap(),
                checkpoint: None,
            },
            endpoint,
        }
    }

    fn proof_bytes(&self) -> ManifestProofBytesV1 {
        ManifestProofBytesV1::new(encode_canonical_body(&self.proof).unwrap()).unwrap()
    }

    fn card(&self) -> hub_core::hub_card::HubCardV1 {
        let entry = &self.proof.manifest.id_body.active_devices.as_slice()[0];
        self.device
            .sign_hub_card(HubCardUnsignedV1 {
                version: WireVersionV1::new(),
                account_id: self.root.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                transport_binding: entry.transport_binding.clone(),
                manifest_id: self.proof.manifest.manifest_id,
                manifest_generation: self.proof.manifest.id_body.generation,
                inline_manifest_proof: Some(self.proof_bytes()),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
                mailbox_service_direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.proof.manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecretV1::from_bytes([91; 16]),
            })
            .unwrap()
    }
}

fn request_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendRequestBody {
    let request_id = FriendRequestId::from_bytes([41; 16]);
    let event_body = RelationshipContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id,
        peer_account: receiver.root.account_id(),
    };
    let id_body = RelationshipEventIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: sender.root.account_id(),
        peer_account: receiver.root.account_id(),
        author_device_id: sender.device.device_id(),
        author_device_generation: sender.device.generation(),
        author_manifest_id: sender.proof.manifest.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParentsV1::new(Vec::new()).unwrap(),
        created_at_ms: 1_000,
        event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&event_body).unwrap()).unwrap(),
    };
    let event = sender
        .device
        .sign_relationship_event(RelationshipEventUnsignedV1 {
            version: WireVersionV1::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let proof = RelationshipLaneProofCarrierV2::active(RelationshipLaneProofV1 {
        version: WireVersionV1::new(),
        target_event_id: event.unsigned.event_id,
        events: RelationshipLaneEventsV1::new(vec![event]).unwrap(),
    });
    let payload = FriendRequestPayload {
        version: WireVersionV1::new(),
        request_id,
        proof,
        return_hub_card: sender.card(),
        display_name: FriendDisplayName::new("Sender".to_owned()).unwrap(),
        small_avatar: None,
    };
    let plaintext = encode_canonical_body_v2(&payload).unwrap();
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        &receiver.proof.manifest,
        PacketMetadataV1 {
            delivery_id: DeliveryId::from_bytes([42; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_000,
            expires_at_ms: None,
            kind: PacketKindV1::FRIEND_REQUEST,
            content_type: ContentTypeV1::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClassV1::INLINE,
        },
        &plaintext,
        &mut PatternEntropy(50),
    )
    .unwrap();
    FriendRequestBody {
        version: WireVersionV1::new(),
        sender_manifest_governance_proof: sender.proof_bytes(),
        packet,
    }
}

fn generic_body(sender: &AccountFixture, receiver: &AccountFixture) -> FriendPacketBody {
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        &receiver.proof.manifest,
        PacketMetadataV1 {
            delivery_id: DeliveryId::from_bytes([61; 16]),
            delivery_revision: 0,
            packet_seq: 2,
            created_at_ms: 1_100,
            expires_at_ms: None,
            kind: PacketKindV1::GENERIC,
            content_type: ContentTypeV1::new("application/octet-stream".to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClassV1::INLINE,
        },
        b"opaque generic bytes",
        &mut PatternEntropy(62),
    )
    .unwrap();
    FriendPacketBody {
        version: WireVersionV1::new(),
        sender_manifest_governance_proof: sender.proof_bytes(),
        packet,
    }
}

fn fixed_time() -> u64 {
    2_000
}

fn later_time() -> u64 {
    3_000
}

struct DropFirstPacketReceipt {
    inner: FriendPacketIngress,
    drop_next: AtomicBool,
}

impl std::fmt::Debug for DropFirstPacketReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DropFirstPacketReceipt")
            .field("drop_next", &self.drop_next.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl FriendPacketService for DropFirstPacketReceipt {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
    ) -> Result<ReceiptBody, FriendPacketServiceError> {
        let receipt = self
            .inner
            .receive(peer, body)
            .map_err(|_| FriendPacketServiceError::Rejected("invalid friend packet"))?;
        if self.drop_next.swap(false, Ordering::SeqCst) {
            Err(FriendPacketServiceError::Rejected("simulated lost receipt"))
        } else {
            Ok(receipt)
        }
    }
}

fn install_local_account(app: &HubApp, account: &AccountFixture) {
    let authorize = account.proof.governance_operations.as_slice()[0].clone();
    app.store().governance().append(&authorize, &[]).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &account.proof.manifest,
            account.proof.governance_operations.as_slice(),
        )
        .unwrap();
    app.persist_validated_manifest(&catalog, account.proof.manifest.manifest_id)
        .unwrap();
    app.rebuild_account_view_v2(account.root.account_id())
        .unwrap();
}

#[test]
fn friend_request_ingress_persists_receipt_and_replays_it() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 10);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 30);
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_manifest = receiver.proof.manifest.clone();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();
    let peer = AuthenticatedTransportPeer::from_iroh_endpoint_id(sender.endpoint);

    let first = ingress
        .receive(peer, FriendControlBody::Request(body.clone()))
        .unwrap();
    let second = ingress
        .receive(peer, FriendControlBody::Request(body))
        .unwrap();

    assert_eq!(first.receipt, second.receipt);
    assert_eq!(first.receipt.unsigned.received_at_ms, fixed_time());
    verify_receipt_for_manifest(&first.receipt, &receiver_manifest).unwrap();
    assert_eq!(
        app.store().inbox().lookup_receipt(packet_id).unwrap(),
        Some(first.receipt)
    );
}

#[test]
fn mailbox_friend_request_ingress_verifies_and_persists_without_direct_peer() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 19);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 49);
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_manifest = receiver.proof.manifest.clone();
    let receiver_proof = receiver.proof_bytes();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof,
        fixed_time,
    )
    .unwrap();

    let receipt = ingress
        .receive_from_mailbox(FriendControlBody::Request(body))
        .unwrap();

    verify_receipt_for_manifest(&receipt.receipt, &receiver_manifest).unwrap();
    assert_eq!(
        app.store().inbox().lookup_receipt(packet_id).unwrap(),
        Some(receipt.receipt)
    );
}

#[tokio::test]
async fn friend_request_ingress_runs_over_two_local_iroh_nodes() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 12);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 32);
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_manifest = receiver.proof.manifest.clone();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();
    let server = EndpointConfig::new(SecretKey::from_bytes(&[52; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[32; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let limits = ProtocolLimits::for_protocol(HubProtocol::FriendRequest);

    write_v2_frame(stream.send_mut(), &body, limits.frame_write_timeout)
        .await
        .unwrap();
    stream.send_mut().finish().unwrap();
    let frame = read_frame_v2(
        stream.recv_mut(),
        &[MessageTypeV2::Receipt],
        limits.frame_read_timeout,
    )
    .await
    .unwrap();
    let receipt: ReceiptBody = frame.decode().unwrap();

    verify_receipt_for_manifest(&receipt.receipt, &receiver_manifest).unwrap();
    assert_eq!(
        app.store().inbox().lookup_receipt(packet_id).unwrap(),
        Some(receipt.receipt)
    );
    connection.close(0u8.into(), b"done");
    client.close().await;
    router.shutdown().await.unwrap();
}

#[test]
fn friend_request_ingress_rejects_wrong_transport_peer_before_store() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 11);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 31);
    let body = request_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof_bytes = receiver.proof_bytes();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();
    let wrong = SecretKey::from_bytes(&[99; 32]).public();

    let error = ingress
        .receive(
            AuthenticatedTransportPeer::from_iroh_endpoint_id(wrong),
            FriendControlBody::Request(body),
        )
        .unwrap_err();

    assert!(matches!(
        error,
        FriendIngressError::TransportBindingMismatch
    ));
    assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
}

#[test]
fn generic_friend_packet_fails_closed_without_current_accepted_contact() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 13);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 33);
    let body = generic_body(&sender, &receiver);
    let packet_id = body.packet.packet_id;
    let receiver_proof_bytes = receiver.proof_bytes();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    let ingress = FriendPacketIngress::with_clock(
        Arc::clone(&app),
        Arc::new(receiver.device),
        receiver_proof_bytes,
        fixed_time,
    )
    .unwrap();

    let error = ingress
        .receive(
            AuthenticatedTransportPeer::from_iroh_endpoint_id(sender.endpoint),
            body,
        )
        .unwrap_err();

    assert!(matches!(
        error,
        FriendPacketIngressError::Inbox(hub_store::InboxStoreError::AccountViewUnavailable)
    ));
    assert_eq!(app.store().inbox().lookup_receipt(packet_id).unwrap(), None);
}

#[test]
fn generic_friend_packet_authoring_requires_accepted_contact() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 18);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 39);
    let sender_proof = sender.proof_bytes();
    let sender_dir = tempfile::tempdir().unwrap();
    let sender_app = HubApp::open(Some(sender_dir.path())).unwrap();
    install_local_account(&sender_app, &sender);

    let error = sender_app
        .friend_packet_authoring()
        .enqueue(
            Arc::new(sender.device),
            sender_proof.clone(),
            receiver.root.account_id(),
            ContentTypeV1::new("application/octet-stream".to_owned()).unwrap(),
            b"must not enqueue",
            1_500,
            &mut PatternEntropy(130),
        )
        .unwrap_err();

    assert!(matches!(
        error,
        FriendPacketAuthoringError::ContactNotAccepted
    ));
    assert!(
        sender_app
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn marker_free_account_view_rebuild_survives_restart() {
    let account = AccountFixture::new(RECEIVER_MNEMONIC, 34);
    let account_id = account.root.account_id();
    let authorize = account.proof.governance_operations.as_slice()[0].clone();
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    app.store().governance().append(&authorize, &[]).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &account.proof.manifest,
            account.proof.governance_operations.as_slice(),
        )
        .unwrap();
    app.persist_validated_manifest(&catalog, account.proof.manifest.manifest_id)
        .unwrap();

    let checkpoint = app.rebuild_account_view_v2(account_id).unwrap();
    assert_eq!(checkpoint.account_id, account_id);
    assert!(checkpoint.snapshot.id_body.contacts.is_empty());
    drop(app);

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .account_views_v2()
            .load_current_checkpoint(account_id)
            .unwrap(),
        Some(checkpoint)
    );
}

#[test]
fn accept_publishes_relationship_and_decision_outbox_atomically() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 14);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 35);
    let body = request_body(&sender, &receiver);
    let receiver_proof_bytes = receiver.proof_bytes();
    let receiver_account = receiver.root.account_id();
    let receiver_card = receiver.card();
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_local_account(&app, &receiver);
    let receiver_device = Arc::new(receiver.device);
    let ingress = FriendRequestIngress::with_clock(
        Arc::clone(&app),
        Arc::clone(&receiver_device),
        receiver_proof_bytes.clone(),
        fixed_time,
    )
    .unwrap();
    ingress
        .receive(
            AuthenticatedTransportPeer::from_iroh_endpoint_id(sender.endpoint),
            FriendControlBody::Request(body),
        )
        .unwrap();
    let pending = app
        .store()
        .account_views_v2()
        .load_current_checkpoint(receiver_account)
        .unwrap()
        .unwrap();
    assert_eq!(
        pending.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactStateV2::PENDING
    );

    let accepted = app
        .friend_authoring()
        .accept(
            receiver_device,
            receiver_proof_bytes,
            &receiver_card,
            sender.root.account_id(),
            FriendRequestId::from_bytes([41; 16]),
            2_500,
            &mut PatternEntropy(90),
        )
        .unwrap();

    assert_eq!(
        accepted.checkpoint.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactStateV2::ACCEPTED
    );
    assert_eq!(
        accepted.delivery.envelope.kind,
        PacketKindV1::FRIEND_DECISION
    );
    assert_eq!(app.deliveries().pending_due(2_500, 10).unwrap().len(), 1);
    drop(ingress);
    drop(app);

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .account_views_v2()
            .load_current_checkpoint(receiver_account)
            .unwrap()
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .as_slice()[0]
            .state,
        hub_core::wire::ContactStateV2::ACCEPTED
    );
    assert_eq!(
        reopened
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn authored_request_accept_and_receipts_converge_both_accounts() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 15);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 36);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_endpoint = sender.endpoint;
    let receiver_endpoint = receiver.endpoint;
    let sender_proof = sender.proof_bytes();
    let receiver_proof = receiver.proof_bytes();
    let sender_card = sender.card();
    let receiver_card = receiver.card();
    let sender_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_dir.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_dir.path())).unwrap());
    install_local_account(&sender_app, &sender);
    install_local_account(&receiver_app, &receiver);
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
            &mut PatternEntropy(70),
        )
        .unwrap();
    assert_eq!(
        authored.checkpoint.snapshot.id_body.contacts.as_slice()[0].state,
        hub_core::wire::ContactStateV2::PENDING
    );
    let receiver_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap();
    let request_receipt = receiver_ingress
        .receive(
            AuthenticatedTransportPeer::from_iroh_endpoint_id(sender_endpoint),
            FriendControlBody::Request(authored.request),
        )
        .unwrap();
    sender_app
        .deliveries()
        .apply_receipt_body(&request_receipt, 2_100)
        .unwrap();
    assert!(
        sender_app
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .is_empty()
    );

    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof.clone(),
            &receiver_card,
            sender_account,
            authored.request_id,
            2_500,
            &mut PatternEntropy(80),
        )
        .unwrap();
    let sender_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        sender_device,
        sender_proof,
        later_time,
    )
    .unwrap();
    let decision_receipt = sender_ingress
        .receive(
            AuthenticatedTransportPeer::from_iroh_endpoint_id(receiver_endpoint),
            FriendControlBody::Decision(accepted.decision),
        )
        .unwrap();
    receiver_app
        .deliveries()
        .apply_receipt_body(&decision_receipt, 3_100)
        .unwrap();

    for (app, account, peer) in [
        (&sender_app, sender_account, receiver_account),
        (&receiver_app, receiver_account, sender_account),
    ] {
        let checkpoint = app
            .store()
            .account_views_v2()
            .load_current_checkpoint(account)
            .unwrap()
            .unwrap();
        let contact = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == peer)
            .unwrap();
        assert_eq!(contact.state, hub_core::wire::ContactStateV2::ACCEPTED);
        assert_eq!(contact.request_id, Some(authored.request_id));
        assert!(
            app.deliveries()
                .pending_due(u64::MAX, 10)
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn authored_request_accept_runs_over_two_local_iroh_nodes() {
    let sender = AccountFixture::new(SENDER_MNEMONIC, 16);
    let receiver = AccountFixture::new(RECEIVER_MNEMONIC, 37);
    let sender_account = sender.root.account_id();
    let receiver_account = receiver.root.account_id();
    let sender_proof = sender.proof_bytes();
    let receiver_proof = receiver.proof_bytes();
    let sender_card = sender.card();
    let receiver_card = receiver.card();
    let sender_dir = tempfile::tempdir().unwrap();
    let receiver_dir = tempfile::tempdir().unwrap();
    let sender_app = Arc::new(HubApp::open(Some(sender_dir.path())).unwrap());
    let receiver_app = Arc::new(HubApp::open(Some(receiver_dir.path())).unwrap());
    install_local_account(&sender_app, &sender);
    install_local_account(&receiver_app, &receiver);
    let sender_device = Arc::new(sender.device);
    let receiver_device = Arc::new(receiver.device);
    let sender_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&sender_app),
        Arc::clone(&sender_device),
        sender_proof.clone(),
        later_time,
    )
    .unwrap();
    let receiver_ingress = FriendRequestIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        fixed_time,
    )
    .unwrap();
    let receiver_packet_ingress = FriendPacketIngress::with_clock(
        Arc::clone(&receiver_app),
        Arc::clone(&receiver_device),
        receiver_proof.clone(),
        later_time,
    )
    .unwrap();
    let sender_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[36; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let receiver_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[57; 32]), EndpointMode::LocalOnly)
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
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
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
            &mut PatternEntropy(100),
        )
        .unwrap();
    let request_body = FriendControlBody::Request(authored.request.clone());
    let client = FriendRequestClient::new();
    let request_receipt = client
        .send(
            sender_router.endpoint(),
            receiver_router.endpoint().addr(),
            &request_body,
        )
        .await
        .unwrap();
    sender_app
        .deliveries()
        .apply_receipt_body(&request_receipt, 2_100)
        .unwrap();
    let accepted = receiver_app
        .friend_authoring()
        .accept(
            Arc::clone(&receiver_device),
            receiver_proof,
            &receiver_card,
            sender_account,
            authored.request_id,
            2_500,
            &mut PatternEntropy(110),
        )
        .unwrap();
    let decision_receipt = client
        .send(
            receiver_router.endpoint(),
            sender_router.endpoint().addr(),
            &FriendControlBody::Decision(accepted.decision),
        )
        .await
        .unwrap();
    receiver_app
        .deliveries()
        .apply_receipt_body(&decision_receipt, 3_100)
        .unwrap();
    let authored_packet = sender_app
        .friend_packet_authoring()
        .enqueue(
            sender_device,
            sender_proof.clone(),
            receiver_account,
            ContentTypeV1::new("application/octet-stream".to_owned()).unwrap(),
            b"opaque generic bytes",
            3_200,
            &mut PatternEntropy(120),
        )
        .unwrap();
    let packet_id = authored_packet.packet.packet.packet_id;
    let runtime = DeliveryRetryRuntime::spawn(
        Arc::clone(&sender_app),
        sender_router.endpoint().clone(),
        Vec::new(),
        DeliveryRetryRuntimeConfig::new(
            Duration::from_secs(3_600),
            10,
            RetryPolicy::new(60_000, 60_000).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    runtime
        .upsert_route(
            DeliveryRetryRoute::new(
                &sender_app,
                sender_account,
                receiver_account,
                receiver_router.endpoint().addr(),
                sender_proof.clone(),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let mut runtime_status = runtime.subscribe();
    FriendRequestClient::with_connection_events(runtime.connection_events())
        .send(
            sender_router.endpoint(),
            receiver_router.endpoint().addr(),
            &request_body,
        )
        .await
        .unwrap();
    let connection_flush = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            runtime_status.changed().await.unwrap();
            let Some(snapshot) = *runtime_status.borrow() else {
                continue;
            };
            if snapshot.trigger == DeliveryRetryTrigger::ConnectionEstablished
                && snapshot.report.attempted == 1
            {
                break snapshot.report;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(connection_flush.deferred, 1);
    let deferred = sender_app
        .store()
        .outbox()
        .get(authored_packet.packet.packet.delivery_id)
        .unwrap()
        .unwrap();
    let attempted_at_ms = sender_app
        .store()
        .outbox()
        .attempt_history(authored_packet.packet.packet.delivery_id, 1)
        .unwrap()
        .pop()
        .unwrap()
        .attempted_at_ms;
    assert!(deferred.next_retry_at_ms >= attempted_at_ms + 48_000);
    assert_eq!(
        sender_app
            .deliveries()
            .pending_due(u64::MAX, 10)
            .unwrap()
            .len(),
        1
    );
    FriendRequestClient::with_connection_events(runtime.connection_events())
        .send(
            sender_router.endpoint(),
            receiver_router.endpoint().addr(),
            &request_body,
        )
        .await
        .unwrap();
    let recovery_flush = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            runtime_status.changed().await.unwrap();
            let Some(snapshot) = *runtime_status.borrow() else {
                continue;
            };
            if snapshot.trigger == DeliveryRetryTrigger::ConnectionEstablished
                && snapshot.report.delivered == 1
            {
                break snapshot.report;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(recovery_flush.attempted, 1);
    let stored_receipt = receiver_app
        .store()
        .inbox()
        .lookup_receipt(packet_id)
        .unwrap()
        .unwrap();
    let duplicate_packet_receipt = FriendPacketClient::new()
        .send(
            sender_router.endpoint(),
            receiver_router.endpoint().addr(),
            &authored_packet.packet,
        )
        .await
        .unwrap();
    assert_eq!(stored_receipt, duplicate_packet_receipt.receipt);

    for (app, account, peer) in [
        (&sender_app, sender_account, receiver_account),
        (&receiver_app, receiver_account, sender_account),
    ] {
        let checkpoint = app
            .store()
            .account_views_v2()
            .load_current_checkpoint(account)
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
                    contact.peer_account == peer
                        && contact.state == hub_core::wire::ContactStateV2::ACCEPTED
                })
        );
        assert!(
            app.deliveries()
                .pending_due(u64::MAX, 10)
                .unwrap()
                .is_empty()
        );
    }
    runtime.shutdown().await.unwrap();
    sender_router.shutdown().await.unwrap();
    receiver_router.shutdown().await.unwrap();
}
