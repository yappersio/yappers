mod mailbox_authority_tests;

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
    audio::AUDIO_STOP_CONTENT_TYPE,
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls,
    },
    wire::{ContentType, FriendSubmissionSecret, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, PacketMetadata, RootSigningKey, encrypt_packet_with_nonce,
};
use hub_net::{EndpointConfig, EndpointMode, FriendControlBody, IrohEndpointAddr, IrohSecretKey};
use hub_store::{OutboxMailboxCopyState, OutboxState, SenderSelector};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use tokio::sync::{Semaphore, oneshot};

pub(super) const LOCAL_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
pub(super) const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

pub(super) struct RelationshipAccountFixture {
    pub(super) root: RootSigningKey,
    pub(super) device: Arc<DeviceKeyBundle>,
    pub(super) proof: ManifestGovernanceProof,
    pub(super) endpoint_secret: IrohSecretKey,
}

impl RelationshipAccountFixture {
    pub(super) fn new(mnemonic: &str, marker: u8) -> Self {
        Self::with_endpoint(
            mnemonic,
            marker,
            IrohSecretKey::from_bytes(&[marker.wrapping_add(20); 32]),
        )
    }
    pub(super) fn with_endpoint(
        mnemonic: &str,
        marker: u8,
        endpoint_secret: IrohSecretKey,
    ) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap());
        let authorize = root
            .authorize_device(
                device.as_ref(),
                IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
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
                ext: Default::default(),
                version: WireVersion::new(),
                manifest,
                governance_operations: GovernanceProofOperations::new(vec![authorize]).unwrap(),
                checkpoint: None,
            },
            endpoint_secret,
        }
    }

    pub(super) fn proof_bytes(&self) -> ManifestProofBytes {
        ManifestProofBytes::new(encode_canonical_body(&self.proof).unwrap()).unwrap()
    }

    /// This account's HubCard, signed by its device, proving its current
    /// manifest inline.
    pub(super) fn card(&self) -> hub_core::hub_card::HubCard {
        let entry = self
            .proof
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.device.device_id())
            .unwrap()
            .clone();
        self.device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.root.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: entry.iroh_endpoint_id,
                route: None,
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

pub(super) fn finalized_authority(
    carrier: &hub_core::sender_authority::ArtifactAuthorityCarrier,
    plan: &hub_core::sender_authority::ArtifactAuthorityPagePlan,
) -> hub_core::sender_authority::FinalizedArtifactAuthorityEvidence {
    let mut sequence =
        hub_core::sender_authority::ArtifactAuthorityPageSequence::new(carrier).unwrap();
    plan.for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}

pub(super) struct AcceptedDeliveryFixture {
    pub(super) app: Arc<HubApp>,
    _directory: tempfile::TempDir,
    pub(super) local_account: AccountId,
    pub(super) peer_account: AccountId,
    pub(super) local_device: Arc<DeviceKeyBundle>,
    local_endpoint_secret: IrohSecretKey,
}

impl AcceptedDeliveryFixture {
    pub(super) fn new() -> Self {
        let peer = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
        let local = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 101);
        let local_account = local.root.account_id();
        let peer_account = peer.root.account_id();
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        install_local_account(&app, &local);
        let peer_directory = tempfile::tempdir().unwrap();
        let peer_app = Arc::new(HubApp::open(Some(peer_directory.path())).unwrap());
        install_local_account(&peer_app, &peer);
        let local_device = Arc::clone(&local.device);
        let requested = peer_app
            .friend_authoring()
            .request(
                Arc::clone(&peer.device),
                peer_app.current_manifest_authority(peer_account).unwrap(),
                &peer.card(),
                &local.card(),
                FriendDisplayName::new("Peer".to_owned()).unwrap(),
                None,
                1_000,
                &mut PatternEntropy(151),
            )
            .unwrap();
        let request_id = requested.request_id;
        let request_authority =
            finalized_authority(&requested.request.authority, &requested.authority_plan);
        FriendRequestIngress::with_clock(
            Arc::clone(&app),
            Arc::clone(&local_device),
            local.proof_bytes(),
            retry_test_time,
        )
        .unwrap()
        .receive_from_mailbox_with_finalized_authority(
            FriendControlBody::Request(requested.request),
            &request_authority,
        )
        .unwrap();
        let authority = app.current_manifest_authority(local_account).unwrap();
        let accepted = app
            .friend_authoring()
            .accept(
                Arc::clone(&local_device),
                authority,
                &local.card(),
                peer_account,
                request_id,
                2_500,
                &mut PatternEntropy(131),
            )
            .unwrap();
        app.store()
            .outbox()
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

    pub(super) fn enqueue_generic(&self, entropy: u8) -> hub_store::OutboxDelivery {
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
    }

    /// Enqueues a `GENERIC` packet with caller-chosen payload class and
    /// expiry, mirroring `DeliveryFixture::enqueue` but against an account
    /// pair that already has a real accepted-contact relationship. Used by
    /// tests that need to control `PayloadClass`/`expires_at_ms` directly
    /// (e.g. session-control expiry) which the higher-level
    /// `friend_packet_authoring` API does not expose.
    ///
    /// Only `PayloadClass::SESSION_CONTROL` is currently exercised, so the
    /// content type is fixed to `AUDIO_STOP_CONTENT_TYPE`: the delivery-retry
    /// flush path validates every `GENERIC` packet's `(content_type,
    /// schema_version, payload_class)` triple against the closed registry in
    /// `crate::supported_friend_content::SupportedFriendPacketContent`
    /// (`delivery_retry.rs`'s `validate_final_friend_packet_content`) before
    /// it ever reaches the session-control expiry check, and plain
    /// `application/octet-stream` (`Opaque`) only maps to
    /// `PayloadClass::INLINE`, not `SESSION_CONTROL` — using it here would
    /// make the flush classify the packet as unsupported and skip it,
    /// leaving it `Pending` forever instead of expiring it.
    pub(super) fn enqueue_generic_expiring(
        &self,
        payload_class: PayloadClass,
        expires_at_ms: Option<u64>,
        entropy: u8,
    ) -> hub_store::OutboxDelivery {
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
            .store()
            .outbox()
            .enqueue_new(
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
                            // `created_at_ms` must not exceed a caller-supplied
                            // `expires_at_ms` (see `PacketAad::validate_shape`'s
                            // `ExpirationBeforeCreation` check), so this stays
                            // at the same low, fixed value the plain
                            // `DeliveryFixture::enqueue` uses rather than the
                            // `3_001` used by `enqueue_control` (which never
                            // sets an expiry).
                            created_at_ms: 1,
                            expires_at_ms,
                            kind: PacketKind::GENERIC,
                            content_type: ContentType::new(AUDIO_STOP_CONTENT_TYPE.to_owned())
                                .unwrap(),
                            schema_version: 1,
                            payload_class,
                        },
                        allocation.nonce,
                        b"delivery retry expiring generic",
                        entropy,
                    )
                },
            )
            .unwrap()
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
            .store()
            .outbox()
            .enqueue_new(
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
            .store()
            .outbox()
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
                            target.submission_secret.clone(),
                        ),
                    acknowledged_at_ms: 0,
                    requested_copy_expires_at_ms: now_ms.saturating_add(60_000),
                },
            )
            .unwrap();
    }
}

pub(super) fn retry_test_time() -> u64 {
    2_000
}

pub(super) fn install_local_account(app: &HubApp, account: &RelationshipAccountFixture) {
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

/// R-SYNC-5: the fence reads the account view rebuilt on read. One that cannot be built -- this
/// fixture's account has no mailbox -- fails the attempt before any poll as an error, retried
/// later, rather than reading as a closed relationship that drops the attempt.
#[tokio::test]
async fn generic_attempt_with_unbuildable_view_fails_before_poll() {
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

    assert!(matches!(
        result,
        Err(DeliveryRetryError::RebuildAccountView(_))
    ));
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

/// R-SYNC-5: a Space member's closure, persisted beside a friendship by a session handshake,
/// is no account-view evidence: the stored view stays current and the friend stays accepted.
#[test]
fn space_member_closure_keeps_friend_accepted() {
    let fixture = AcceptedDeliveryFixture::new();
    assert!(
        super::super::contact_is_accepted(
            &fixture.app,
            fixture.local_account,
            fixture.peer_account
        )
        .unwrap()
    );
    let member =
        RelationshipAccountFixture::new("zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong", 61);
    fixture
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            fixture.local_account,
            member.root.account_id(),
            member.proof.governance_operations.as_slice(),
        )
        .unwrap();

    assert!(
        fixture
            .app
            .store()
            .account_views()
            .load_current_checkpoint(fixture.local_account)
            .unwrap()
            .is_some()
    );
    assert!(
        super::super::contact_is_accepted(
            &fixture.app,
            fixture.local_account,
            fixture.peer_account
        )
        .unwrap()
    );
}

/// Code review P1 #4: a delivery whose attempt fails (here: mailbox-only with no mailbox
/// route) is deferred by its own backoff, and the sweep goes on to the next one.
#[tokio::test]
async fn one_failing_delivery_is_deferred_and_the_route_sweep_goes_on() {
    let fixture = AcceptedDeliveryFixture::new();
    let first = fixture.enqueue_generic(72);
    let second = fixture.enqueue_generic(73);
    let endpoint = fixture.endpoint().await;
    let destination = endpoint.addr();
    let report = fixture
        .app
        .delivery_retry()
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
            DeliveryRetryBatch::route(10, 100, true).with_mailbox_only(true),
        )
        .await
        .expect("one failing delivery never fails the sweep");
    assert_eq!(report.deferred, 2);
    for delivery in [first, second] {
        let after = fixture
            .app
            .store()
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap()
            .unwrap();
        assert_eq!(after.state, OutboxState::Pending);
        assert_eq!(after.attempt_count, delivery.attempt_count + 1);
        assert!(after.next_retry_at_ms > 10, "its own backoff advanced");
    }
    endpoint.close().await;
}
