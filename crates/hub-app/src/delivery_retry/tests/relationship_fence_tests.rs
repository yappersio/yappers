use std::{
    future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use super::super::{
    DeliveryMailboxTarget, DeliveryRetryBatch, DeliveryRetryError, DeliveryRetryReport,
    DeliveryRetryTarget, MAILBOX_MAINTENANCE_INTERVAL_MS, MailboxTransportHook,
};
use super::{DeliveryFixture, PatternEntropy, counting_send_hook, stalled_send_hook};
use crate::{FriendRequestIngress, HubApp, RelationshipDeliveryClosed, RelationshipDeliveryKey};
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    friend::{
        FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendRequestBody, FriendRequestPayload,
    },
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls, TransportBindingUnsigned,
    },
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    wire::{
        ContentType, FriendSubmissionSecret, PacketKind, PayloadClass, RelationshipEventKind,
        WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, PacketMetadata, RootSigningKey, encrypt_packet,
    encrypt_packet_with_nonce,
};
use hub_net::{EndpointConfig, EndpointMode, FriendControlBody, IrohEndpointAddr, IrohSecretKey};
use hub_store::{OutboxMailboxCopyState, OutboxState, SenderSelector};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use tokio::sync::{Semaphore, oneshot};

const LOCAL_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct RelationshipAccountFixture {
    root: RootSigningKey,
    device: Arc<DeviceKeyBundle>,
    proof: ManifestGovernanceProof,
    endpoint_secret: IrohSecretKey,
}

impl RelationshipAccountFixture {
    fn new(mnemonic: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap());
        let endpoint_secret = IrohSecretKey::from_bytes(&[marker.wrapping_add(20); 32]);
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorize = root
            .authorize_device(
                device.as_ref(),
                binding,
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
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
            proof: ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest,
                governance_operations: GovernanceProofOperations::new(vec![authorize]).unwrap(),
                checkpoint: None,
            },
            endpoint_secret,
        }
    }

    fn proof_bytes(&self) -> ManifestProofBytes {
        ManifestProofBytes::new(encode_canonical_body(&self.proof).unwrap()).unwrap()
    }

    fn authority(
        &self,
        packet: &hub_core::packet::PacketEnvelope,
    ) -> hub_core::manifest_authority::ManifestAuthorityCarrier {
        let commitment =
            hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &self.proof.manifest,
                self.proof.governance_operations.as_slice(),
            )
            .unwrap();
        let binding = self
            .device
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
            inline_manifest_proof: Some(self.proof_bytes()),
        }
    }

    fn card(&self) -> hub_core::hub_card::HubCard {
        let entry = self.proof.manifest.id_body.active_devices.as_slice()[0].clone();
        self.device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                transport_binding: entry.transport_binding,
                manifest_id: self.proof.manifest.manifest_id,
                manifest_generation: self.proof.manifest.id_body.generation,
                inline_manifest_proof: Some(self.proof_bytes()),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                    *IrohSecretKey::from_bytes(&[90; 32]).public().as_bytes(),
                ),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.proof.manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([91; 16]),
            })
            .unwrap()
    }
}

struct AcceptedDeliveryFixture {
    app: Arc<HubApp>,
    _directory: tempfile::TempDir,
    local_account: AccountId,
    peer_account: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    local_endpoint_secret: IrohSecretKey,
}

impl AcceptedDeliveryFixture {
    fn new() -> Self {
        let peer = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
        let local = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 101);
        let local_account = local.root.account_id();
        let peer_account = peer.root.account_id();
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        install_local_account(&app, &local);
        let local_device = Arc::clone(&local.device);
        FriendRequestIngress::with_clock(
            Arc::clone(&app),
            Arc::clone(&local_device),
            local.proof_bytes(),
            retry_test_time,
        )
        .unwrap()
        .receive_from_mailbox(FriendControlBody::Request(friend_request_body(
            &peer, &local,
        )))
        .unwrap();
        let authority = app.current_manifest_authority(local_account).unwrap();
        let accepted = app
            .friend_authoring()
            .accept(
                Arc::clone(&local_device),
                authority,
                &local.card(),
                peer_account,
                FriendRequestId::from_bytes([41; 16]),
                2_500,
                &mut PatternEntropy(131),
            )
            .unwrap();
        app.deliveries()
            .cancel(accepted.delivery.envelope.delivery_id, 2_501)
            .unwrap();
        Self {
            app,
            _directory: directory,
            local_account,
            peer_account,
            local_device,
            local_endpoint_secret: local.endpoint_secret,
        }
    }

    fn enqueue_generic(&self, entropy: u8) -> hub_store::OutboxDelivery {
        let authority = self
            .app
            .current_manifest_authority(self.local_account)
            .unwrap();
        self.app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&self.local_device),
                authority,
                self.peer_account,
                ContentType::new("application/octet-stream".to_owned()).unwrap(),
                b"delivery retry accepted generic",
                3_000,
                &mut PatternEntropy(entropy),
            )
            .unwrap()
            .delivery
    }

    fn enqueue_control(&self, entropy: u8) -> hub_store::OutboxDelivery {
        let local_manifest = self
            .app
            .current_manifest_authority(self.local_account)
            .unwrap()
            .manifest()
            .clone();
        let peer_manifest = self
            .app
            .store()
            .hub_cards()
            .current(self.peer_account)
            .unwrap()
            .unwrap()
            .manifest()
            .clone();
        self.app
            .deliveries()
            .enqueue(
                SenderSelector {
                    account_id: self.local_account,
                    device_id: self.local_device.device_id(),
                    device_generation: self.local_device.generation(),
                },
                self.peer_account,
                &mut PatternEntropy(entropy),
                |allocation, entropy| {
                    encrypt_packet_with_nonce(
                        self.local_device.as_ref(),
                        &local_manifest,
                        &peer_manifest,
                        PacketMetadata {
                            delivery_id: allocation.delivery_id,
                            delivery_revision: allocation.delivery_revision,
                            packet_seq: allocation.packet_seq,
                            created_at_ms: 3_001,
                            expires_at_ms: None,
                            kind: PacketKind::FRIEND_REQUEST,
                            content_type: ContentType::new("application/octet-stream".to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class: PayloadClass::INLINE,
                        },
                        allocation.nonce,
                        b"delivery retry control",
                        entropy,
                    )
                },
            )
            .unwrap()
    }

    async fn endpoint(&self) -> hub_net::IrohEndpoint {
        EndpointConfig::new(self.local_endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap()
    }

    fn mailbox_target(&self) -> DeliveryMailboxTarget {
        DeliveryMailboxTarget::new(
            &self.app,
            self.local_account,
            self.peer_account,
            IrohEndpointAddr::new(IrohSecretKey::from_bytes(&[90; 32]).public()),
            Arc::clone(&self.local_device),
        )
        .unwrap()
    }

    fn record_renewable_mailbox_copy(
        &self,
        delivery: &hub_store::OutboxDelivery,
        target: &DeliveryMailboxTarget,
        now_ms: u64,
    ) {
        self.app
            .deliveries()
            .record_mailbox_acknowledgement(
                delivery.envelope.delivery_id,
                OutboxMailboxCopyState {
                    delivery_revision: delivery.envelope.delivery_revision,
                    mailbox_endpoint_id: IrohEndpointId::from_bytes(
                        *target.destination.id.as_bytes(),
                    ),
                    mailbox_inbox_id: target.inbox_id,
                    submission_capability_id:
                        hub_core::mailbox::derive_friend_submission_capability_id(
                            target.submission_secret,
                        ),
                    acknowledged_at_ms: 0,
                    requested_copy_expires_at_ms: now_ms.saturating_add(60_000),
                },
            )
            .unwrap();
    }
}

fn retry_test_time() -> u64 {
    2_000
}

fn install_local_account(app: &HubApp, account: &RelationshipAccountFixture) {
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
    app.rebuild_account_view(account.root.account_id()).unwrap();
}

fn friend_request_body(
    sender: &RelationshipAccountFixture,
    receiver: &RelationshipAccountFixture,
) -> FriendRequestBody {
    let request_id = FriendRequestId::from_bytes([41; 16]);
    let requested = RelationshipContactRequested {
        version: WireVersion::new(),
        request_id,
        peer_account: receiver.root.account_id(),
        display_name: FriendDisplayName::new("Peer".to_owned()).unwrap(),
        avatar_included: false,
    };
    let id_body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id: sender.root.account_id(),
        peer_account: receiver.root.account_id(),
        author_device_id: sender.device.device_id(),
        author_device_generation: sender.device.generation(),
        author_manifest_id: sender.proof.manifest.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
        created_at_ms: 1_000,
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&requested).unwrap()).unwrap(),
    };
    let event = sender
        .device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let payload = FriendRequestPayload {
        version: WireVersion::new(),
        request_id,
        proof: RelationshipLaneProofCarrier::active(RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(vec![event]).unwrap(),
        }),
        return_hub_card: sender.card(),
        display_name: FriendDisplayName::new("Peer".to_owned()).unwrap(),
        small_avatar: None,
    };
    let packet = encrypt_packet(
        &sender.device,
        &sender.proof.manifest,
        &receiver.proof.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([42; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_000,
            expires_at_ms: None,
            kind: PacketKind::FRIEND_REQUEST,
            content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &encode_canonical_body(&payload).unwrap(),
        &mut PatternEntropy(151),
    )
    .unwrap();
    FriendRequestBody {
        version: WireVersion::new(),
        sender_manifest_governance_proof: sender.authority(&packet),
        packet,
    }
}

fn generic_attempt_envelope(
    delivery: &hub_store::OutboxDelivery,
    peer_account: AccountId,
) -> hub_core::packet::PacketEnvelope {
    let mut envelope = delivery.envelope.clone();
    envelope.kind = PacketKind::GENERIC;
    envelope.to_account = peer_account;
    envelope
}

fn assert_relationship_closed(
    result: Result<(), DeliveryRetryError>,
    expected: RelationshipDeliveryClosed,
) {
    match result {
        Err(DeliveryRetryError::RelationshipClosed(actual)) => assert_eq!(actual, expected),
        other => panic!("expected relationship closure, got {other:?}"),
    }
}

fn assert_retry_metadata_unchanged(
    before: &hub_store::OutboxDelivery,
    after: &hub_store::OutboxDelivery,
) {
    assert_eq!(after.state, OutboxState::Pending);
    assert_eq!(after.attempt_count, before.attempt_count);
    assert_eq!(after.next_retry_at_ms, before.next_retry_at_ms);
    assert_eq!(after.mailbox_copy, before.mailbox_copy);
    assert_eq!(after.envelope, before.envelope);
}

#[tokio::test]
async fn generic_close_before_direct_start_never_polls_transport() {
    let fixture = DeliveryFixture::new();
    let queued = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 60);
    let envelope = generic_attempt_envelope(&queued, fixture.recipient_account);
    let key = RelationshipDeliveryKey::new(fixture.sender_account, fixture.recipient_account);
    let _close = fixture.app.relationship_delivery().begin_close(key);
    let polled = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&polled);
    let retry = fixture
        .app
        .delivery_retry()
        .with_contact_acceptance_hook(Arc::new(|_, _| true));

    let result = retry
        .run_packet_network_attempt(
            &envelope,
            future::poll_fn(move |_| {
                observed.store(true, Ordering::Release);
                std::task::Poll::Ready(())
            }),
        )
        .await;

    assert_relationship_closed(result, RelationshipDeliveryClosed::ClosedBeforeStart);
    assert!(!polled.load(Ordering::Acquire));
}

#[tokio::test]
async fn generic_close_after_direct_failure_prevents_mailbox_poll() {
    let fixture = DeliveryFixture::new();
    let queued = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 61);
    let envelope = generic_attempt_envelope(&queued, fixture.recipient_account);
    let key = RelationshipDeliveryKey::new(fixture.sender_account, fixture.recipient_account);
    let retry = fixture
        .app
        .delivery_retry()
        .with_contact_acceptance_hook(Arc::new(|_, _| true));

    let direct = retry
        .run_packet_network_attempt(&envelope, async { None::<()> })
        .await
        .unwrap();
    assert!(direct.is_none());

    let _close = fixture.app.relationship_delivery().begin_close(key);
    let mailbox_polled = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&mailbox_polled);
    let result = retry
        .run_packet_network_attempt(
            &envelope,
            future::poll_fn(move |_| {
                observed.store(true, Ordering::Release);
                std::task::Poll::Ready(())
            }),
        )
        .await;

    assert_relationship_closed(result, RelationshipDeliveryClosed::ClosedBeforeStart);
    assert!(!mailbox_polled.load(Ordering::Acquire));
}

#[tokio::test]
async fn generic_close_during_started_direct_keeps_pending_retry_unchanged() {
    let fixture = DeliveryFixture::new();
    let queued = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 62);
    let envelope = generic_attempt_envelope(&queued, fixture.recipient_account);
    let key = RelationshipDeliveryKey::new(fixture.sender_account, fixture.recipient_account);
    let retry = fixture
        .app
        .delivery_retry()
        .with_contact_acceptance_hook(Arc::new(|_, _| true));
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let (started_tx, started_rx) = oneshot::channel();

    let attempt = retry.run_packet_network_attempt(&envelope, async move {
        let _ = started_tx.send(());
        future::pending::<()>().await;
    });
    let close = async {
        started_rx.await.unwrap();
        fixture.app.relationship_delivery().begin_close(key)
    };
    let (result, _close) = tokio::join!(attempt, close);

    assert_relationship_closed(result, RelationshipDeliveryClosed::StartedThenCancelled);
    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(after.state, OutboxState::Pending);
    assert_eq!(after.attempt_count, before.attempt_count);
    assert_eq!(after.next_retry_at_ms, before.next_retry_at_ms);
    assert_eq!(after.mailbox_copy, before.mailbox_copy);
    assert_eq!(after.envelope, before.envelope);
}

#[tokio::test]
async fn generic_relationship_fence_is_peer_scoped() {
    let fixture = DeliveryFixture::new();
    let queued = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 63);
    let blocked_peer = fixture.recipient_account;
    let open_peer = AccountId::from_bytes([3; 32]);
    let blocked = generic_attempt_envelope(&queued, blocked_peer);
    let open = generic_attempt_envelope(&queued, open_peer);
    let _close = fixture
        .app
        .relationship_delivery()
        .begin_close(RelationshipDeliveryKey::new(
            fixture.sender_account,
            blocked_peer,
        ));
    let retry = fixture
        .app
        .delivery_retry()
        .with_contact_acceptance_hook(Arc::new(|_, _| true));
    let blocked_polled = Arc::new(AtomicBool::new(false));
    let blocked_observed = Arc::clone(&blocked_polled);

    let blocked_result = retry
        .run_packet_network_attempt(
            &blocked,
            future::poll_fn(move |_| {
                blocked_observed.store(true, Ordering::Release);
                std::task::Poll::Ready(())
            }),
        )
        .await;
    let open_result = retry
        .run_packet_network_attempt(&open, async { 7_u8 })
        .await;

    assert_relationship_closed(
        blocked_result,
        RelationshipDeliveryClosed::ClosedBeforeStart,
    );
    assert!(!blocked_polled.load(Ordering::Acquire));
    assert_eq!(open_result.unwrap(), 7);
}

#[tokio::test]
async fn generic_attempt_rechecks_contact_before_every_network_poll() {
    let fixture = DeliveryFixture::new();
    let queued = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 64);
    let envelope = generic_attempt_envelope(&queued, fixture.recipient_account);
    let checks = Arc::new(AtomicUsize::new(0));
    let observed_checks = Arc::clone(&checks);
    let retry = fixture
        .app
        .delivery_retry()
        .with_contact_acceptance_hook(Arc::new(move |_, _| {
            observed_checks.fetch_add(1, Ordering::AcqRel) == 0
        }));

    assert_eq!(
        retry
            .run_packet_network_attempt(&envelope, async { 1_u8 })
            .await
            .unwrap(),
        1
    );
    let second_polled = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&second_polled);
    let result = retry
        .run_packet_network_attempt(
            &envelope,
            future::poll_fn(move |_| {
                observed.store(true, Ordering::Release);
                std::task::Poll::Ready(())
            }),
        )
        .await;

    assert_relationship_closed(result, RelationshipDeliveryClosed::ClosedBeforeStart);
    assert_eq!(checks.load(Ordering::Acquire), 2);
    assert!(!second_polled.load(Ordering::Acquire));
}

#[tokio::test]
async fn generic_attempt_without_current_checkpoint_fails_closed_before_poll() {
    let fixture = DeliveryFixture::new();
    let queued = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 66);
    let envelope = generic_attempt_envelope(&queued, fixture.recipient_account);
    let polled = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&polled);

    let result = fixture
        .app
        .delivery_retry()
        .run_packet_network_attempt(
            &envelope,
            future::poll_fn(move |_| {
                observed.store(true, Ordering::Release);
                std::task::Poll::Ready(())
            }),
        )
        .await;

    assert_relationship_closed(result, RelationshipDeliveryClosed::ClosedBeforeStart);
    assert!(!polled.load(Ordering::Acquire));
}

#[tokio::test]
async fn non_generic_attempt_keeps_existing_unfenced_semantics() {
    let fixture = DeliveryFixture::new();
    let queued = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 65);
    let key = RelationshipDeliveryKey::new(fixture.sender_account, fixture.recipient_account);
    let _close = fixture.app.relationship_delivery().begin_close(key);
    let acceptance_checks = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&acceptance_checks);
    let retry = fixture
        .app
        .delivery_retry()
        .with_contact_acceptance_hook(Arc::new(move |_, _| {
            observed.fetch_add(1, Ordering::AcqRel);
            false
        }));

    let result = retry
        .run_packet_network_attempt(&queued.envelope, async { 9_u8 })
        .await;

    assert_eq!(result.unwrap(), 9);
    assert_eq!(acceptance_checks.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn flush_close_before_direct_poll_keeps_generic_row_unchanged() {
    let fixture = AcceptedDeliveryFixture::new();
    let queued = fixture.enqueue_generic(67);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let endpoint = fixture.endpoint().await;
    let destination = endpoint.addr();
    let key = RelationshipDeliveryKey::new(fixture.local_account, fixture.peer_account);
    let _close = fixture.app.relationship_delivery().begin_close(key);
    let direct_polls = Arc::new(AtomicUsize::new(0));

    let report = fixture
        .app
        .delivery_retry()
        .with_direct_send_hook(counting_send_hook(Arc::clone(&direct_polls)))
        .flush_route_configured(
            &endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: None,
                local_device: fixture.local_device.as_ref(),
                local_account: fixture.local_account,
                peer_account: fixture.peer_account,
            },
            None,
            DeliveryRetryBatch::route(10, 100, true),
        )
        .await
        .unwrap();

    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(report, DeliveryRetryReport::default());
    assert_eq!(direct_polls.load(Ordering::Acquire), 0);
    assert_retry_metadata_unchanged(&before, &after);
    endpoint.close().await;
}

#[tokio::test]
async fn flush_close_after_direct_failure_suppresses_mailbox_poll() {
    let fixture = AcceptedDeliveryFixture::new();
    let queued = fixture.enqueue_generic(68);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let endpoint = fixture.endpoint().await;
    let destination = endpoint.addr();
    let mailbox = fixture.mailbox_target();
    let direct_polls = Arc::new(AtomicUsize::new(0));
    let mailbox_polls = Arc::new(AtomicUsize::new(0));
    let close_slot = Arc::new(Mutex::new(None::<crate::RelationshipCloseIntent>));
    let close_app = Arc::clone(&fixture.app);
    let close_slot_hook = Arc::clone(&close_slot);
    let key = RelationshipDeliveryKey::new(fixture.local_account, fixture.peer_account);
    let mailbox_observed = Arc::clone(&mailbox_polls);
    let mailbox_hook: MailboxTransportHook = Arc::new(move || {
        let mailbox_observed = Arc::clone(&mailbox_observed);
        Box::pin(async move {
            mailbox_observed.fetch_add(1, Ordering::AcqRel);
            false
        })
    });

    let report = fixture
        .app
        .delivery_retry()
        .with_direct_send_hook(counting_send_hook(Arc::clone(&direct_polls)))
        .with_after_direct_hook(Arc::new(move |_| {
            *close_slot_hook.lock().unwrap() =
                Some(close_app.relationship_delivery().begin_close(key));
        }))
        .with_mailbox_submit_hook(mailbox_hook)
        .flush_route_configured(
            &endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: Some(&mailbox),
                local_device: fixture.local_device.as_ref(),
                local_account: fixture.local_account,
                peer_account: fixture.peer_account,
            },
            None,
            DeliveryRetryBatch::route(10, 100, true),
        )
        .await
        .unwrap();

    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(report.attempted, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(report.mailbox_failed, 0);
    assert_eq!(direct_polls.load(Ordering::Acquire), 1);
    assert_eq!(mailbox_polls.load(Ordering::Acquire), 0);
    assert_retry_metadata_unchanged(&before, &after);
    drop(close_slot.lock().unwrap().take());
    endpoint.close().await;
}

#[tokio::test]
async fn flush_close_before_mailbox_refresh_never_polls_refresh_boundary() {
    let fixture = AcceptedDeliveryFixture::new();
    let queued = fixture.enqueue_generic(72);
    let endpoint = fixture.endpoint().await;
    let destination = endpoint.addr();
    let mailbox = fixture.mailbox_target();
    let now_ms = MAILBOX_MAINTENANCE_INTERVAL_MS + 1;
    fixture.record_renewable_mailbox_copy(&queued, &mailbox, now_ms);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let refresh_polls = Arc::new(AtomicUsize::new(0));
    let submit_polls = Arc::new(AtomicUsize::new(0));
    let close_slot = Arc::new(Mutex::new(None::<crate::RelationshipCloseIntent>));
    let close_app = Arc::clone(&fixture.app);
    let close_slot_hook = Arc::clone(&close_slot);
    let key = RelationshipDeliveryKey::new(fixture.local_account, fixture.peer_account);
    let refresh_observed = Arc::clone(&refresh_polls);
    let submit_observed = Arc::clone(&submit_polls);

    let report = fixture
        .app
        .delivery_retry()
        .with_direct_send_hook(counting_send_hook(Arc::new(AtomicUsize::new(0))))
        .with_after_direct_hook(Arc::new(move |_| {
            *close_slot_hook.lock().unwrap() =
                Some(close_app.relationship_delivery().begin_close(key));
        }))
        .with_mailbox_refresh_hook(Arc::new(move || {
            let refresh_observed = Arc::clone(&refresh_observed);
            Box::pin(async move {
                refresh_observed.fetch_add(1, Ordering::AcqRel);
                false
            })
        }))
        .with_mailbox_submit_hook(Arc::new(move || {
            let submit_observed = Arc::clone(&submit_observed);
            Box::pin(async move {
                submit_observed.fetch_add(1, Ordering::AcqRel);
                false
            })
        }))
        .flush_route_configured(
            &endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: Some(&mailbox),
                local_device: fixture.local_device.as_ref(),
                local_account: fixture.local_account,
                peer_account: fixture.peer_account,
            },
            None,
            DeliveryRetryBatch::route(now_ms, 100, true),
        )
        .await
        .unwrap();

    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(report.attempted, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(refresh_polls.load(Ordering::Acquire), 0);
    assert_eq!(submit_polls.load(Ordering::Acquire), 0);
    assert_retry_metadata_unchanged(&before, &after);
    drop(close_slot.lock().unwrap().take());
    endpoint.close().await;
}

#[tokio::test]
async fn flush_close_after_mailbox_refresh_blocks_fallback_resubmit() {
    let fixture = AcceptedDeliveryFixture::new();
    let queued = fixture.enqueue_generic(73);
    let endpoint = fixture.endpoint().await;
    let destination = endpoint.addr();
    let mailbox = fixture.mailbox_target();
    let now_ms = MAILBOX_MAINTENANCE_INTERVAL_MS + 1;
    fixture.record_renewable_mailbox_copy(&queued, &mailbox, now_ms);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let refresh_polls = Arc::new(AtomicUsize::new(0));
    let submit_polls = Arc::new(AtomicUsize::new(0));
    let close_slot = Arc::new(Mutex::new(None::<crate::RelationshipCloseIntent>));
    let close_app = Arc::clone(&fixture.app);
    let close_slot_hook = Arc::clone(&close_slot);
    let key = RelationshipDeliveryKey::new(fixture.local_account, fixture.peer_account);
    let refresh_observed = Arc::clone(&refresh_polls);
    let submit_observed = Arc::clone(&submit_polls);

    let report = fixture
        .app
        .delivery_retry()
        .with_direct_send_hook(counting_send_hook(Arc::new(AtomicUsize::new(0))))
        .with_mailbox_refresh_hook(Arc::new(move || {
            let refresh_observed = Arc::clone(&refresh_observed);
            Box::pin(async move {
                refresh_observed.fetch_add(1, Ordering::AcqRel);
                false
            })
        }))
        .with_after_mailbox_refresh_hook(Arc::new(move |_| {
            *close_slot_hook.lock().unwrap() =
                Some(close_app.relationship_delivery().begin_close(key));
        }))
        .with_mailbox_submit_hook(Arc::new(move || {
            let submit_observed = Arc::clone(&submit_observed);
            Box::pin(async move {
                submit_observed.fetch_add(1, Ordering::AcqRel);
                false
            })
        }))
        .flush_route_configured(
            &endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: Some(&mailbox),
                local_device: fixture.local_device.as_ref(),
                local_account: fixture.local_account,
                peer_account: fixture.peer_account,
            },
            None,
            DeliveryRetryBatch::route(now_ms, 100, true),
        )
        .await
        .unwrap();

    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(report.attempted, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(refresh_polls.load(Ordering::Acquire), 1);
    assert_eq!(submit_polls.load(Ordering::Acquire), 0);
    assert_retry_metadata_unchanged(&before, &after);
    drop(close_slot.lock().unwrap().take());
    endpoint.close().await;
}

#[tokio::test]
async fn flush_started_then_cancelled_keeps_generic_retry_metadata_unchanged() {
    let fixture = Arc::new(AcceptedDeliveryFixture::new());
    let queued = fixture.enqueue_generic(69);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let endpoint = fixture.endpoint().await;
    let (entered_tx, entered_rx) = oneshot::channel();
    let release = Arc::new(Semaphore::new(0));
    let flush_fixture = Arc::clone(&fixture);
    let flush_endpoint = endpoint.clone();
    let flush = tokio::spawn(async move {
        let destination = flush_endpoint.addr();
        flush_fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(stalled_send_hook(entered_tx, release))
            .flush_route_configured(
                &flush_endpoint,
                DeliveryRetryTarget {
                    destination: &destination,
                    mailbox: None,
                    local_device: flush_fixture.local_device.as_ref(),
                    local_account: flush_fixture.local_account,
                    peer_account: flush_fixture.peer_account,
                },
                None,
                DeliveryRetryBatch::route(10, 100, true),
            )
            .await
    });
    entered_rx.await.unwrap();
    let key = RelationshipDeliveryKey::new(fixture.local_account, fixture.peer_account);
    let _close = fixture.app.relationship_delivery().begin_close(key);
    let report = flush.await.unwrap().unwrap();

    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(report, DeliveryRetryReport::default());
    assert_retry_metadata_unchanged(&before, &after);
    endpoint.close().await;
}

#[tokio::test]
async fn flush_closed_generic_head_does_not_block_following_control_delivery() {
    let fixture = AcceptedDeliveryFixture::new();
    let generic = fixture.enqueue_generic(70);
    let control = fixture.enqueue_control(71);
    let generic_before = fixture
        .app
        .store()
        .outbox()
        .get(generic.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let endpoint = fixture.endpoint().await;
    let destination = endpoint.addr();
    let key = RelationshipDeliveryKey::new(fixture.local_account, fixture.peer_account);
    let _close = fixture.app.relationship_delivery().begin_close(key);
    let direct_polls = Arc::new(AtomicUsize::new(0));

    let report = fixture
        .app
        .delivery_retry()
        .with_direct_send_hook(counting_send_hook(Arc::clone(&direct_polls)))
        .flush_route_configured(
            &endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: None,
                local_device: fixture.local_device.as_ref(),
                local_account: fixture.local_account,
                peer_account: fixture.peer_account,
            },
            None,
            DeliveryRetryBatch::route(10, 100, true),
        )
        .await
        .unwrap();

    let generic_after = fixture
        .app
        .store()
        .outbox()
        .get(generic.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let control_after = fixture
        .app
        .store()
        .outbox()
        .get(control.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(report.attempted, 1);
    assert_eq!(report.deferred, 1);
    assert_eq!(direct_polls.load(Ordering::Acquire), 1);
    assert_retry_metadata_unchanged(&generic_before, &generic_after);
    assert_eq!(control_after.state, OutboxState::Pending);
    assert_eq!(control_after.attempt_count, 1);
    endpoint.close().await;
}
