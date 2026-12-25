//! P-MULTI-DEVICE-DM D1: a delivery attempt dials every current device of the peer at once;
//! each answers with its own receipt, and a device left without one gets a mailbox copy.
//! Decision, 2026-10-14: that copy starts alongside the dials once no receipt came in time.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use super::super::{
    DIRECT_FAILOVER_CANDIDATE_TIMEOUT, DIRECT_RECEIPT_GRACE, DeliveryMailboxTarget,
    DeliveryManifestRefreshContext, DeliveryRetryBatch, DeliveryRetryReport, DeliveryRetryTarget,
    DirectSendFailure, DirectSendHook, MAILBOX_HEDGE_DELAY, MailboxTransportHook,
};
use super::PatternEntropy;
use super::relationship_fence_tests::{
    LOCAL_MNEMONIC, PEER_MNEMONIC, RelationshipAccountFixture, finalized_authority,
    install_local_account,
};
use crate::HubApp;
use hub_core::{
    friend::{FriendDisplayName, ReceiptBody},
    governance::GovernanceRefs,
    ids::IrohEndpointId,
    manifest::{GovernanceProofOperations, ManifestGovernanceProof},
    packet::PacketEnvelope,
    receipt::ReceiptUnsigned,
    wire::{ContentType, ReceiptStatus, WireVersion},
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{EndpointConfig, EndpointMode, IrohEndpoint, IrohEndpointAddr, IrohSecretKey};
use hub_store::{OutboxReceiptApplyOutcome, OutboxState};
use hub_viewbase::validate_complete_governance;
use tokio::{
    sync::{Barrier, oneshot},
    time::Instant,
};

const NOW_MS: u64 = 3_100;
const SIBLING_MARKERS: [u8; 2] = [191, 201];

fn sibling_endpoint(marker: u8) -> IrohSecretKey {
    IrohSecretKey::from_bytes(&[marker.wrapping_add(1); 32])
}

/// Authorizes one more device per marker for `account`; `account.proof` then proves the
/// manifest with every device.
fn add_devices(account: &mut RelationshipAccountFixture, markers: &[u8]) -> Vec<DeviceKeyBundle> {
    let account_id = account.root.account_id();
    let mut operations = account.proof.governance_operations.as_slice().to_vec();
    let mut devices = Vec::with_capacity(markers.len());
    for (height, marker) in (1_u64..).zip(markers) {
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(*marker)).unwrap();
        let heads = account
            .proof
            .manifest
            .decode()
            .unwrap()
            .id_body
            .governance_heads
            .as_slice()
            .to_vec();
        operations.push(
            account
                .root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes(*sibling_endpoint(*marker).public().as_bytes()),
                    GovernanceRefs::new(heads).unwrap(),
                    height,
                )
                .unwrap(),
        );
        operations.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
        account.proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(
                &(validate_complete_governance(account_id, &operations)
                    .unwrap()
                    .authority_snapshot()
                    .unwrap()
                    .manifest()
                    .clone()),
            )
            .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(operations.clone()).unwrap(),
            checkpoint: None,
        };
        devices.push(device);
    }
    devices
}

/// The receipt `device` signs for `envelope`, with the authority its own app carries.
fn receipt_from(
    app: &HubApp,
    device: &DeviceKeyBundle,
    envelope: &PacketEnvelope,
) -> hub_net::FriendReceipt {
    let receipt = device
        .sign_receipt(ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: envelope.delivery_id,
            delivery_revision: envelope.delivery_revision,
            packet_id: envelope.packet_id,
            sender_account: envelope.from_account,
            receiver_account: envelope.to_account,
            receiving_device: device.device_id(),
            receiving_device_generation: device.generation(),
            recipient_manifest_id: envelope.recipient_manifest_id,
            receipt_seq: 1,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 3_050,
            ext: Default::default(),
        })
        .unwrap();
    let authority = app.prepare_receipt_authority(&receipt, device).unwrap();
    let evidence = finalized_authority(&authority.carrier, &authority.page_plan);
    hub_net::FriendReceipt {
        body: ReceiptBody {
            version: WireVersion::new(),
            authority: authority.carrier,
            receipt,
        },
        authority: evidence,
    }
}

/// A sender with an accepted contact whose account runs three devices, and one queued
/// direct message sealed for all of them.
struct FanOutFixture {
    app: Arc<HubApp>,
    _directories: [tempfile::TempDir; 2],
    local: RelationshipAccountFixture,
    peer: RelationshipAccountFixture,
    /// The endpoint id of every peer device; the first device signs the peer card.
    peer_endpoints: Vec<[u8; 32]>,
    /// One receipt per peer device, keyed by its endpoint id.
    receipts: BTreeMap<[u8; 32], hub_net::FriendReceipt>,
    /// The peer's app and every device of it by endpoint id, which sign receipts for later
    /// deliveries.
    peer_app: Arc<HubApp>,
    peer_devices: BTreeMap<[u8; 32], Arc<DeviceKeyBundle>>,
    queued: hub_store::OutboxDelivery,
}

impl FanOutFixture {
    fn new(local_marker: u8) -> Self {
        let local = RelationshipAccountFixture::new(LOCAL_MNEMONIC, local_marker);
        let mut peer = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
        let siblings = add_devices(&mut peer, &SIBLING_MARKERS);
        let directories = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let app = Arc::new(HubApp::open(Some(directories[0].path())).unwrap());
        install_local_account(&app, &local);
        let peer_app = Arc::new(HubApp::open(Some(directories[1].path())).unwrap());
        install_local_account(&peer_app, &peer);
        let local_account = local.root.account_id();
        let peer_account = peer.root.account_id();
        crate::friend_test_support::know_peer(&peer_app, &app);
        crate::friend_test_support::know_peer(&app, &peer_app);
        crate::friend_test_support::publish_own_discovery(
            peer_app.store(),
            &peer.device,
            &peer.card(),
            900,
        );
        let requested = peer_app
            .friend_authoring()
            .request(
                Arc::clone(&peer.device),
                peer_app.current_manifest_authority(peer_account).unwrap(),
                &peer.card(),
                &local.card(),
                FriendDisplayName::new("Peer".to_owned()).unwrap(),
                1_000,
                &mut PatternEntropy(151),
            )
            .unwrap();
        let request_id = requested.request_id;
        crate::friend_test_support::admit_request(
            &app,
            &local.device,
            &requested.request,
            peer_app
                .current_manifest_authority(requested.request.request.decode().unwrap().sender)
                .unwrap()
                .operations(),
            requested
                .request
                .request
                .decode()
                .unwrap()
                .created_at
                .saturating_add(1),
        )
        .unwrap();
        let accepted = app
            .friend_authoring()
            .accept(
                Arc::clone(&local.device),
                app.current_manifest_authority(local_account).unwrap(),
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
        app.install_local_hub_card(&local.card(), 2_502).unwrap();
        crate::friend_test_support::publish_own_authority(
            app.store(),
            &local.device,
            &local.card(),
            2_503,
        );
        let queued = app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&local.device),
                app.current_manifest_authority(local_account).unwrap(),
                peer_account,
                ContentType::new("application/octet-stream".to_owned()).unwrap(),
                b"fan-out direct message",
                3_000,
                &mut PatternEntropy(169),
            )
            .unwrap();
        assert_eq!(queued.envelope.recipient_key_slots.len(), 3);
        let mut peer_endpoints = vec![*peer.endpoint_secret.public().as_bytes()];
        let mut receipts = BTreeMap::new();
        receipts.insert(
            peer_endpoints[0],
            receipt_from(&peer_app, &peer.device, &queued.envelope),
        );
        let mut peer_devices = BTreeMap::from([(peer_endpoints[0], Arc::clone(&peer.device))]);
        for (device, marker) in siblings.into_iter().zip(SIBLING_MARKERS) {
            let endpoint = *sibling_endpoint(marker).public().as_bytes();
            peer_endpoints.push(endpoint);
            receipts.insert(endpoint, receipt_from(&peer_app, &device, &queued.envelope));
            peer_devices.insert(endpoint, Arc::new(device));
        }
        Self {
            app,
            _directories: directories,
            local,
            peer,
            peer_endpoints,
            receipts,
            peer_app,
            peer_devices,
            queued,
        }
    }

    async fn endpoint(&self) -> IrohEndpoint {
        EndpointConfig::new(self.local.endpoint_secret.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap()
    }

    /// This device in privacy mode on `choice`, with no pkarr lookup, so it reaches no
    /// service off this machine.
    async fn privacy_endpoint(&self, choice: &hub_net::RelayChoice) -> IrohEndpoint {
        EndpointConfig::new(self.local.endpoint_secret.clone(), EndpointMode::RelayOnly)
            .relays(choice.clone())
            .test_pkarr_relays(Vec::new())
            .bind()
            .await
            .unwrap()
    }

    /// Runs one attempt with every current peer device as a candidate.
    async fn flush(
        &self,
        endpoint: &IrohEndpoint,
        hook: DirectSendHook,
        submits: Arc<AtomicUsize>,
    ) -> DeliveryRetryReport {
        self.flush_batch(
            endpoint,
            hook,
            submits,
            DeliveryRetryBatch::route(NOW_MS, 100, true),
        )
        .await
    }

    /// Runs `batch` with every current peer device as a candidate.
    async fn flush_batch(
        &self,
        endpoint: &IrohEndpoint,
        hook: DirectSendHook,
        submits: Arc<AtomicUsize>,
        batch: DeliveryRetryBatch,
    ) -> DeliveryRetryReport {
        self.flush_with(
            endpoint,
            hook,
            Arc::new(move || {
                submits.fetch_add(1, Ordering::AcqRel);
                Box::pin(async { true })
            }),
            batch,
            Some(true),
        )
        .await
    }

    /// Runs `batch` with every current peer device as a candidate, `mailbox` taking the
    /// submits and `live_link` saying whether the peer has a live link (`None` asks the
    /// endpoint, as outside tests).
    async fn flush_with(
        &self,
        endpoint: &IrohEndpoint,
        hook: DirectSendHook,
        mailbox_submit: MailboxTransportHook,
        batch: DeliveryRetryBatch,
        live_link: Option<bool>,
    ) -> DeliveryRetryReport {
        let destination = IrohEndpointAddr::new(self.peer.endpoint_secret.public());
        let mailbox = DeliveryMailboxTarget::new(
            &self.app,
            self.local.root.account_id(),
            self.peer.root.account_id(),
            Arc::clone(&self.local.device),
        )
        .unwrap();
        let target = DeliveryRetryTarget {
            destination: &destination,
            mailbox: Some(&mailbox),
            local_device: self.local.device.as_ref(),
            local_account: self.local.root.account_id(),
            peer_account: self.peer.root.account_id(),
        };
        let refresh = DeliveryManifestRefreshContext::new(
            Arc::clone(&self.app),
            target,
            Arc::clone(&self.local.device),
            self.peer.device.device_id(),
            self.peer.device.generation(),
        )
        .unwrap();
        let retry = self
            .app
            .delivery_retry()
            .with_direct_send_hook(hook)
            .with_mailbox_submit_hook(mailbox_submit)
            .with_live_link_hook(live_link);
        let flush = retry.flush_route_configured(endpoint, target, Some(&refresh), batch);
        // The restart case nests several flushes and runs on a normal
        // test-thread stack. Keep the route future small in its callers.
        let bytes = std::mem::size_of_val(&flush);
        assert!(
            bytes < 16 * 1024,
            "route flush future occupies {bytes} bytes"
        );
        flush.await.unwrap()
    }

    fn delivery(&self) -> hub_store::OutboxDelivery {
        self.app
            .store()
            .outbox()
            .get(self.queued.envelope.delivery_id)
            .unwrap()
            .unwrap()
    }

    /// Queues `count` more direct messages to the peer.
    fn enqueue_more(&self, count: u8) -> Vec<hub_core::ids::DeliveryId> {
        (0..count)
            .map(|index| {
                self.app
                    .friend_packet_authoring()
                    .enqueue(
                        Arc::clone(&self.local.device),
                        self.app
                            .current_manifest_authority(self.local.root.account_id())
                            .unwrap(),
                        self.peer.root.account_id(),
                        ContentType::new("application/octet-stream".to_owned()).unwrap(),
                        &[index; 8],
                        3_000 + u64::from(index),
                        &mut PatternEntropy(index.wrapping_mul(7).wrapping_add(17)),
                    )
                    .unwrap()
                    .envelope
                    .delivery_id
            })
            .collect()
    }

    fn state(&self) -> OutboxState {
        self.app
            .store()
            .outbox()
            .status(self.queued.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state
    }
}

#[tokio::test(start_paused = true)]
async fn fan_out_reaches_every_online_device() {
    let fixture = FanOutFixture::new(101);
    let dialed = Arc::new(Mutex::new(Vec::new()));
    // Each device answers only once all three are dialed: an attempt that dialed one
    // device at a time would time out on the first one instead.
    let barrier = Arc::new(Barrier::new(3));
    let receipts = fixture.receipts.clone();
    let observed = Arc::clone(&dialed);
    let hook: DirectSendHook =
        Arc::new(move |destination: IrohEndpointAddr, _: &PacketEnvelope| {
            let id = *destination.id.as_bytes();
            observed.lock().unwrap().push(id);
            let receipt = receipts.get(&id).cloned();
            let barrier = Arc::clone(&barrier);
            Box::pin(async move {
                barrier.wait().await;
                Ok(receipt)
            })
        });
    let submits = Arc::new(AtomicUsize::new(0));
    let endpoint = fixture.endpoint().await;
    let started = tokio::time::Instant::now();

    let report = fixture.flush(&endpoint, hook, Arc::clone(&submits)).await;

    assert!(
        started.elapsed() < DIRECT_RECEIPT_GRACE,
        "the last receipt ends the attempt"
    );
    endpoint.close().await;
    let mut dialed = dialed.lock().unwrap().clone();
    dialed.sort_unstable();
    let mut expected = fixture.peer_endpoints.clone();
    expected.sort_unstable();
    assert_eq!(dialed, expected, "every current device is dialed once");
    assert_eq!(report.attempted, 1);
    assert_eq!(report.delivered, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(report.mailbox_acknowledged, 0);
    assert_eq!(report.mailbox_failed, 0);
    assert_eq!(
        submits.load(Ordering::Acquire),
        0,
        "every slot device answered, so no mailbox copy is needed"
    );
    assert_eq!(fixture.state(), OutboxState::Delivered);
    // The later receipts settled as already delivered; one replays the same way.
    let last = fixture.peer_endpoints.last().unwrap();
    assert!(matches!(
        fixture
            .app
            .deliveries()
            .apply_receipt_exchange_with_outcome(&fixture.receipts[last], NOW_MS)
            .unwrap(),
        OutboxReceiptApplyOutcome::AlreadyDelivered { .. }
    ));
}

#[tokio::test(start_paused = true)]
async fn offline_device_gets_mailbox_copy_after_direct_delivery() {
    let fixture = FanOutFixture::new(101);
    let offline = *fixture.peer_endpoints.last().unwrap();
    let (parked_tx, parked_rx) = oneshot::channel::<()>();
    let parked = Arc::new(Mutex::new(Some(parked_tx)));
    let receipts = fixture.receipts.clone();
    let hook: DirectSendHook =
        Arc::new(move |destination: IrohEndpointAddr, _: &PacketEnvelope| {
            let id = *destination.id.as_bytes();
            if id == offline {
                // An unreachable device never answers; its dial ends with the grace.
                let parked = parked.lock().unwrap().take();
                return Box::pin(async move {
                    let _parked = parked;
                    std::future::pending().await
                });
            }
            let receipt = receipts.get(&id).cloned();
            Box::pin(async move { Ok(receipt) })
        });
    let submits = Arc::new(AtomicUsize::new(0));
    let endpoint = fixture.endpoint().await;
    let started = tokio::time::Instant::now();

    let report = fixture.flush(&endpoint, hook, Arc::clone(&submits)).await;

    let elapsed = started.elapsed();
    assert!(elapsed >= DIRECT_RECEIPT_GRACE, "{elapsed:?}");
    assert!(elapsed < DIRECT_FAILOVER_CANDIDATE_TIMEOUT, "{elapsed:?}");
    assert!(parked_rx.await.is_err(), "the silent dial is dropped");
    assert_eq!(report.attempted, 1);
    assert_eq!(report.delivered, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(submits.load(Ordering::Acquire), 1, "one mailbox copy");
    assert_eq!(report.mailbox_acknowledged, 1);
    assert_eq!(report.mailbox_failed, 0);
    assert_eq!(fixture.state(), OutboxState::Delivered);

    // Delivered ends the delivery: a later flush neither dials nor copies again.
    let dials = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&dials);
    let report = fixture
        .flush(
            &endpoint,
            Arc::new(move |_: IrohEndpointAddr, _: &PacketEnvelope| {
                counted.fetch_add(1, Ordering::AcqRel);
                Box::pin(async { Ok(None) })
            }),
            Arc::clone(&submits),
        )
        .await;
    assert_eq!(report, DeliveryRetryReport::default());
    assert_eq!(dials.load(Ordering::Acquire), 0);
    assert_eq!(submits.load(Ordering::Acquire), 1);
    endpoint.close().await;
}

/// Swarm spam run 3: a burst to a friend that went offline. The first
/// delivery's dials reach no device, so the peer is unreachable: neither a
/// manifest refresh dial nor a dial per delivery follows, and every delivery
/// of the batch goes to the peer's mailbox. A later batch for the unreachable
/// peer dials nothing and leaves the copies the mailbox holds alone.
#[tokio::test(start_paused = true)]
async fn an_unreachable_peer_gets_the_whole_batch_in_its_mailbox_with_one_dial_round() {
    let fixture = FanOutFixture::new(101);
    let more = fixture.enqueue_more(4);
    let dials = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&dials);
    let unreachable: DirectSendHook = Arc::new(move |_: IrohEndpointAddr, _: &PacketEnvelope| {
        counted.fetch_add(1, Ordering::AcqRel);
        Box::pin(async { Err(DirectSendFailure::Deadline) })
    });
    let submits = Arc::new(AtomicUsize::new(0));
    let endpoint = fixture.endpoint().await;

    let report = fixture
        .flush(&endpoint, Arc::clone(&unreachable), Arc::clone(&submits))
        .await;

    assert_eq!(report.direct_unreachable, 1);
    assert!(!report.more_due, "the batch took every due delivery");
    assert_eq!(report.attempted, 1, "only the first delivery dialed");
    assert_eq!(
        dials.load(Ordering::Acquire),
        fixture.peer_endpoints.len(),
        "one dial per device of the first delivery, no refresh or later dial"
    );
    assert_eq!(report.delivered, 0);
    assert_eq!(report.deferred, 5);
    assert_eq!(
        submits.load(Ordering::Acquire),
        10,
        "every delivery mailboxed"
    );
    assert_eq!(report.mailbox_acknowledged, 5);
    assert_eq!(report.mailbox_failed, 0);
    for delivery_id in std::iter::once(fixture.queued.envelope.delivery_id).chain(more) {
        let delivery = fixture
            .app
            .store()
            .outbox()
            .get(delivery_id)
            .unwrap()
            .unwrap();
        assert_eq!(delivery.state, OutboxState::Pending);
    }

    // While the peer stays unreachable its pending deliveries are not dialed
    // again one by one, and the copies its mailbox holds are not sent again.
    let report = fixture
        .flush_batch(
            &endpoint,
            unreachable,
            Arc::clone(&submits),
            DeliveryRetryBatch::route(NOW_MS, 100, true).with_skip_direct(true),
        )
        .await;
    assert_eq!(dials.load(Ordering::Acquire), fixture.peer_endpoints.len());
    assert_eq!(submits.load(Ordering::Acquire), 10);
    assert_eq!(report.attempted, 0);
    assert_eq!(report.direct_unreachable, 0);
    assert_eq!(report.deferred, 5);
    assert_eq!(report.mailbox_acknowledged, 0);
    endpoint.close().await;
}

/// Swarm spam run 3: a mailbox that refuses a copy (its rate limit, a full
/// inbox) ends a batch for an unreachable peer; the rest wait for their own
/// retries instead of being pushed at it.
#[tokio::test(start_paused = true)]
async fn a_refused_mailbox_copy_ends_the_batch_for_an_unreachable_peer() {
    let fixture = FanOutFixture::new(101);
    fixture.enqueue_more(4);
    let refusals = Arc::new(AtomicUsize::new(0));
    let refused = Arc::clone(&refusals);
    let endpoint = fixture.endpoint().await;
    let destination = IrohEndpointAddr::new(fixture.peer.endpoint_secret.public());
    let mailbox = DeliveryMailboxTarget::new(
        &fixture.app,
        fixture.local.root.account_id(),
        fixture.peer.root.account_id(),
        Arc::clone(&fixture.local.device),
    )
    .unwrap();
    let target = DeliveryRetryTarget {
        destination: &destination,
        mailbox: Some(&mailbox),
        local_device: fixture.local.device.as_ref(),
        local_account: fixture.local.root.account_id(),
        peer_account: fixture.peer.root.account_id(),
    };
    let report = fixture
        .app
        .delivery_retry()
        .with_direct_send_hook(Arc::new(|_: IrohEndpointAddr, _: &PacketEnvelope| {
            Box::pin(async { panic!("an unreachable peer is not dialed") })
        }))
        .with_mailbox_submit_hook(Arc::new(move || {
            refused.fetch_add(1, Ordering::AcqRel);
            Box::pin(async { false })
        }))
        .flush_route_configured(
            &endpoint,
            target,
            None,
            DeliveryRetryBatch::route(NOW_MS, 100, true).with_skip_direct(true),
        )
        .await
        .unwrap();
    assert_eq!(refusals.load(Ordering::Acquire), 2);
    assert_eq!(report.mailbox_failed, 1);
    assert_eq!(report.deferred, 1);
    assert_eq!(report.attempted, 0);
    endpoint.close().await;
}

/// A transport deadline is not authenticated backpressure. A stale optional
/// destination on an older send must not starve unrelated queued messages.
#[tokio::test(start_paused = true)]
async fn a_mailbox_transport_timeout_does_not_stop_later_queued_messages() {
    let fixture = FanOutFixture::new(102);
    fixture.enqueue_more(2);
    let calls = Arc::new(AtomicUsize::new(0));
    let attempts = Arc::clone(&calls);
    let endpoint = fixture.endpoint().await;
    let destination = IrohEndpointAddr::new(fixture.peer.endpoint_secret.public());
    let mailbox = DeliveryMailboxTarget::new(
        &fixture.app,
        fixture.local.root.account_id(),
        fixture.peer.root.account_id(),
        Arc::clone(&fixture.local.device),
    )
    .unwrap();
    let target = DeliveryRetryTarget {
        destination: &destination,
        mailbox: Some(&mailbox),
        local_device: fixture.local.device.as_ref(),
        local_account: fixture.local.root.account_id(),
        peer_account: fixture.peer.root.account_id(),
    };
    let report = fixture
        .app
        .delivery_retry()
        .with_direct_send_hook(Arc::new(|_: IrohEndpointAddr, _: &PacketEnvelope| {
            Box::pin(async { panic!("an unreachable peer is not dialed") })
        }))
        .with_mailbox_submit_hook(Arc::new(move || {
            let attempt = attempts.fetch_add(1, Ordering::AcqRel);
            Box::pin(async move {
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
                true
            })
        }))
        .flush_route_configured(
            &endpoint,
            target,
            None,
            DeliveryRetryBatch::route(NOW_MS, 100, true).with_skip_direct(true),
        )
        .await
        .unwrap();
    assert!(calls.load(Ordering::Acquire) > 2, "later sends get a turn");
    assert!(
        report.mailbox_acknowledged > 0,
        "later sends obtain real custody"
    );
    assert_eq!(report.mailbox_failed, 1);
    endpoint.close().await;
}

/// How long a dial to an offline device takes to fail: the friend packet connect timeout, the
/// 10 s between a send and its mailbox copy in the bot swarm before the hedge.
const OFFLINE_DIAL: Duration =
    hub_net::ProtocolLimits::for_protocol(hub_net::HubProtocol::FriendPacket)
        .post_alpn_accept_timeout;
/// How far past its due time the paused clock may see a step.
const SLACK: Duration = Duration::from_millis(50);

/// Every device is offline: each dial fails with the connect timeout.
fn offline_dials() -> DirectSendHook {
    Arc::new(|_: IrohEndpointAddr, _: &PacketEnvelope| {
        Box::pin(async {
            tokio::time::sleep(OFFLINE_DIAL).await;
            Err(DirectSendFailure::FriendPacket(Box::new(
                hub_net::FriendPacketClientError::Timeout,
            )))
        })
    })
}

/// Each device answers with its receipt `answer_after` its dial; one it gives no time stays
/// silent until the attempt drops its dial.
fn answering(
    receipts: BTreeMap<[u8; 32], hub_net::FriendReceipt>,
    answer_after: impl Fn(&[u8; 32]) -> Option<Duration> + Send + Sync + 'static,
) -> DirectSendHook {
    Arc::new(move |destination: IrohEndpointAddr, _: &PacketEnvelope| {
        let id = *destination.id.as_bytes();
        let receipt = receipts.get(&id).cloned();
        let answer_after = answer_after(&id);
        Box::pin(async move {
            let Some(answer_after) = answer_after else {
                return std::future::pending().await;
            };
            tokio::time::sleep(answer_after).await;
            Ok(receipt)
        })
    })
}

/// A mailbox that stores every submit after `hold`, noting when each began.
fn timed_mailbox(
    started: Instant,
    submits: Arc<Mutex<Vec<Duration>>>,
    hold: Duration,
) -> MailboxTransportHook {
    Arc::new(move || {
        submits.lock().unwrap().push(started.elapsed());
        Box::pin(async move {
            if !hold.is_zero() {
                tokio::time::sleep(hold).await;
            }
            true
        })
    })
}

fn submitted_at(submits: &Mutex<Vec<Duration>>) -> Vec<Duration> {
    submits.lock().unwrap().clone()
}

fn assert_due(at: Duration, due: Duration) {
    assert!(at >= due && at < due + SLACK, "{at:?} is not {due:?}");
}

/// Decision, 2026-10-14: a peer with a live link whose devices give no receipt (gone offline) gets
/// its mailbox copy once the hedge delay passed, while the dials still wait for their connect
/// timeout; before the hedge the copy waited for that timeout.
#[tokio::test(start_paused = true)]
async fn a_silent_peer_with_a_live_link_gets_its_mailbox_copy_at_the_hedge_delay() {
    let fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let started = Instant::now();

    let report = fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;

    let elapsed = started.elapsed();
    let submitted = submitted_at(&submits);
    assert_eq!(
        submitted.len(),
        2,
        "one copy per named store: {submitted:?}"
    );
    assert_due(submitted[0], MAILBOX_HEDGE_DELAY);
    assert_due(elapsed, OFFLINE_DIAL);
    assert_eq!(report.attempted, 1);
    assert_eq!(report.delivered, 0);
    assert_eq!(report.direct_unreachable, 1);
    assert_eq!(report.deferred, 1);
    assert_eq!(report.mailbox_acknowledged, 1);
    assert_eq!(report.mailbox_failed, 0);
    let delivery = fixture.delivery();
    assert_eq!(delivery.state, OutboxState::Pending);

    endpoint.close().await;
}

/// The hedged copy's mailbox bound runs from when the copy starts, not from when the attempt
/// armed it: a copy that takes nearly the whole bound after the hedge delay is still stored.
#[tokio::test(start_paused = true)]
async fn a_hedged_mailbox_copy_gets_its_whole_bound_from_its_start() {
    let fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let hold = crate::mailbox::fetch::MAX_FETCH_TIME / 2 - Duration::from_secs(1);
    let started = Instant::now();

    let report = fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            timed_mailbox(started, Arc::clone(&submits), hold),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;

    let submitted = submitted_at(&submits);
    assert_eq!(
        submitted.len(),
        2,
        "one copy per named store: {submitted:?}"
    );
    assert_due(submitted[0], MAILBOX_HEDGE_DELAY);
    assert_eq!(report.mailbox_acknowledged, 1);
    assert_eq!(report.mailbox_failed, 0);
    endpoint.close().await;
}

/// With no live link to any device of the peer (the endpoint itself says so here), the copy
/// starts with the dials.
#[tokio::test(start_paused = true)]
async fn a_peer_without_a_live_link_gets_its_mailbox_copy_with_the_dials() {
    let fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let started = Instant::now();

    let report = fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            None,
        )
        .await;

    let submitted = submitted_at(&submits);
    assert_eq!(
        submitted.len(),
        2,
        "one copy per named store: {submitted:?}"
    );
    assert_due(submitted[0], Duration::ZERO);
    assert_due(started.elapsed(), OFFLINE_DIAL);
    assert_eq!(report.attempted, 1);
    assert_eq!(report.deferred, 1);
    assert_eq!(report.mailbox_acknowledged, 1);
    assert_eq!(report.mailbox_failed, 0);

    endpoint.close().await;
}

/// An online peer that answers within the hedge delay gets no mailbox copy.
#[tokio::test(start_paused = true)]
async fn a_receipt_within_the_hedge_delay_leaves_no_mailbox_copy() {
    let fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let answer_after = MAILBOX_HEDGE_DELAY / 2;
    let started = Instant::now();

    let report = fixture
        .flush_with(
            &endpoint,
            answering(fixture.receipts.clone(), move |_| Some(answer_after)),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;

    assert!(submitted_at(&submits).is_empty(), "no mailbox copy");
    assert_due(started.elapsed(), answer_after);
    assert_eq!(report.attempted, 1);
    assert_eq!(report.delivered, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(report.mailbox_acknowledged, 0);
    assert_eq!(report.mailbox_failed, 0);
    assert_eq!(fixture.state(), OutboxState::Delivered);
    endpoint.close().await;
}

/// A receipt that comes while the hedged copy is under way still delivers the packet, once. The
/// copy finishes and serves the devices that gave no receipt, so the attempt leaves no second
/// one, and neither does a later flush.
#[tokio::test(start_paused = true)]
async fn a_receipt_during_the_hedged_copy_delivers_once_with_one_mailbox_copy() {
    let fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let first = fixture.peer_endpoints[0];
    let answer_after = MAILBOX_HEDGE_DELAY + Duration::from_secs(1);
    let started = Instant::now();

    let report = fixture
        .flush_with(
            &endpoint,
            answering(fixture.receipts.clone(), move |id| {
                (*id == first).then_some(answer_after)
            }),
            timed_mailbox(started, Arc::clone(&submits), Duration::from_secs(3)),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;

    let submitted = submitted_at(&submits);
    assert_eq!(submitted.len(), 1, "one copy: {submitted:?}");
    assert_due(submitted[0], MAILBOX_HEDGE_DELAY);
    assert_due(started.elapsed(), answer_after + DIRECT_RECEIPT_GRACE);
    assert_eq!(report.attempted, 1);
    assert_eq!(report.delivered, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(report.mailbox_acknowledged, 1);
    assert_eq!(report.mailbox_failed, 0);
    assert_eq!(fixture.state(), OutboxState::Delivered);
    assert!(matches!(
        fixture
            .app
            .deliveries()
            .apply_receipt_exchange_with_outcome(&fixture.receipts[&first], NOW_MS)
            .unwrap(),
        OutboxReceiptApplyOutcome::AlreadyDelivered { .. }
    ));

    let report = fixture
        .flush_with(
            &endpoint,
            offline_dials(),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;
    assert_eq!(report, DeliveryRetryReport::default());
    assert_eq!(submitted_at(&submits).len(), 1);
    endpoint.close().await;
}

/// Receipts from every device after the hedged copy settled deliver the packet once; the copy
/// the outbox recorded while the packet was pending stays the only one.
#[tokio::test(start_paused = true)]
async fn receipts_after_a_settled_hedged_copy_deliver_once_with_one_mailbox_copy() {
    let fixture = FanOutFixture::new(101);
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let answer_after = MAILBOX_HEDGE_DELAY + Duration::from_secs(1);
    let started = Instant::now();

    let report = fixture
        .flush_with(
            &endpoint,
            answering(fixture.receipts.clone(), move |_| Some(answer_after)),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;

    let submitted = submitted_at(&submits);
    assert_eq!(
        submitted.len(),
        2,
        "one copy per named store: {submitted:?}"
    );
    assert_due(submitted[0], MAILBOX_HEDGE_DELAY);
    assert_due(started.elapsed(), answer_after);
    assert_eq!(report.attempted, 1);
    assert_eq!(report.delivered, 1);
    assert_eq!(report.deferred, 0);
    assert_eq!(report.mailbox_acknowledged, 1);
    assert_eq!(report.mailbox_failed, 0);
    assert_eq!(fixture.state(), OutboxState::Delivered);
    endpoint.close().await;
}

/// Whether a connection to `listener` waits in its queue, giving the kernel a moment to
/// finish a handshake just begun.
fn connection_queued(listener: &std::net::TcpListener) -> bool {
    for _ in 0..50 {
        match listener.accept() {
            Ok(_) => return true,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("the relay stand-in failed: {error}"),
        }
    }
    false
}

/// R7-4 (decision 2026-10-25): in privacy mode a peer whose route names only a relay
/// this device does not trust (one the peer chose) is unreachable live. Each device's dial,
/// the friend packet protocol's own, leaves that relay out and never connects to it, and
/// the message goes to the peer's mailbox with the dials, as for an offline peer: pending,
/// its copy in the mailbox, which the conversation shows as sent. The hook stands in for
/// the friend packet send only past its dial, which never connects. Once the user trusts
/// that relay (here as a Space's pin), the same dial does connect to it, so the queue
/// would have shown a connection.
#[tokio::test(start_paused = true)]
async fn a_privacy_peer_on_an_untrusted_relay_alone_gets_the_message_in_its_mailbox() {
    // A separate authorized identity isolates this endpoint's process-wide relay policy.
    let fixture = FanOutFixture::new(225);
    // The peer's relay: a port that takes connections and answers none.
    let untrusted = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    untrusted.set_nonblocking(true).unwrap();
    let theirs: iroh::RelayUrl = format!(
        "https://127.0.0.1:{}/",
        untrusted.local_addr().unwrap().port()
    )
    .parse()
    .unwrap();
    // This device's own relay: nothing serves it, so nothing is reached through it either.
    let unserved = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let own = hub_net::RelayChoice::Custom(
        hub_net::CustomRelays::parse(&[format!("https://127.0.0.1:{unserved}")]).unwrap(),
    );
    let endpoint = fixture.privacy_endpoint(&own).await;
    let untrusted_only = Arc::new(AtomicUsize::new(0));
    let dial = {
        let (endpoint, theirs, counted) = (
            endpoint.clone(),
            theirs.clone(),
            Arc::clone(&untrusted_only),
        );
        move |destination: IrohEndpointAddr| {
            let route = destination.with_relay_url(theirs.clone());
            if hub_net::names_only_untrusted_relays(endpoint.id(), &route) {
                counted.fetch_add(1, Ordering::AcqRel);
            }
            let endpoint = endpoint.clone();
            async move {
                hub_net::HubDialer::new(hub_net::HubProtocol::FriendPacket)
                    .connect(&endpoint, route)
                    .await
            }
        }
    };
    let send = dial.clone();
    let hook: DirectSendHook =
        Arc::new(move |destination: IrohEndpointAddr, _: &PacketEnvelope| {
            let dialed = send(destination);
            Box::pin(async move {
                match dialed.await {
                    Ok(_) => panic!("the peer is reached only through its own relay"),
                    Err(error) => Err(DirectSendFailure::FriendPacket(Box::new(error.into()))),
                }
            })
        });
    let submits = Arc::new(Mutex::new(Vec::new()));
    let started = Instant::now();

    let report = fixture
        .flush_with(
            &endpoint,
            hook,
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            None,
        )
        .await;

    assert_eq!(
        untrusted_only.load(Ordering::Acquire),
        fixture.peer_endpoints.len(),
        "every device's route names the untrusted relay alone"
    );
    assert!(
        !connection_queued(&untrusted),
        "no dial connected to the peer's relay"
    );
    let submitted = submitted_at(&submits);
    assert_eq!(
        submitted.len(),
        2,
        "one copy per named store: {submitted:?}"
    );
    assert_due(submitted[0], Duration::ZERO);
    assert_eq!(report.attempted, 1);
    assert_eq!(report.delivered, 0);
    assert_eq!(report.direct_unreachable, 1);
    assert_eq!(report.deferred, 1);
    assert_eq!(report.mailbox_acknowledged, 1);
    assert_eq!(report.mailbox_failed, 0);
    // Pending with this revision's copy in the mailbox: the conversation shows it sent
    // (`mailbox_stored`, as for an offline peer).
    let delivery = fixture.delivery();
    assert_eq!(delivery.state, OutboxState::Pending);

    hub_net::trust_relay_choice(endpoint.id(), &own.with_space_relays([theirs.clone()]));
    let peer = IrohEndpointAddr::new(fixture.peer.endpoint_secret.public());
    let trusted = dial(peer);
    let _ = tokio::time::timeout(Duration::from_secs(1), trusted).await;
    assert!(connection_queued(&untrusted), "a trusted relay is dialed");
    endpoint.close().await;
}

mod custody;
mod offline_sibling;
mod renewal;

/// Queues the offer of a call to the peer in place of the fixture's message, and the receipts
/// its devices give for it.
fn queue_call_offer(
    fixture: &FanOutFixture,
) -> (
    hub_core::ids::DeliveryId,
    BTreeMap<[u8; 32], hub_net::FriendReceipt>,
) {
    fixture
        .app
        .store()
        .outbox()
        .cancel(fixture.queued.envelope.delivery_id, 3_001)
        .unwrap();
    let offer = fixture
        .app
        .audio_control_authoring()
        .call_offer(
            Arc::clone(&fixture.local.device),
            fixture.local.root.account_id(),
            fixture.peer.root.account_id(),
            3_000,
            35_000,
            &mut PatternEntropy(171),
        )
        .unwrap()
        .envelope;
    let receipts = fixture
        .peer_devices
        .iter()
        .map(|(endpoint, device)| (*endpoint, receipt_from(&fixture.peer_app, device, &offer)))
        .collect();
    (offer.delivery_id, receipts)
}

/// A friend's computer takes a call's offer while the phone beside it stays silent: the copy
/// that wakes the phone goes at the hedge delay, not at the end of the grace a message gives it.
#[tokio::test(start_paused = true)]
async fn a_calls_offer_reaches_a_closed_phone_beside_an_open_device_at_the_hedge_delay() {
    let fixture = FanOutFixture::new(101);
    let (offer, receipts) = queue_call_offer(&fixture);
    let phone = *fixture.peer_endpoints.last().unwrap();
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let started = Instant::now();

    let report = fixture
        .flush_with(
            &endpoint,
            answering(receipts, move |id| (*id != phone).then_some(Duration::ZERO)),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        )
        .await;

    let submitted = submitted_at(&submits);
    assert_eq!(report.delivered, 1);
    assert_eq!(report.mailbox_acknowledged, 1, "{submitted:?}");
    assert_due(submitted[0], MAILBOX_HEDGE_DELAY);
    let sent = fixture
        .app
        .store()
        .mailbox()
        .load_send(hub_store::mailbox::send_intent::SendKey {
            account: fixture.local.root.account_id(),
            logical_id: offer,
            revision: 0,
            kind: hub_core::mailbox::copy::InnerKind::PACKET,
        })
        .unwrap()
        .expect("the offer has its mailbox work");
    for destination in sent.row.destinations.as_slice() {
        let header = destination.decode().unwrap().header.expect("a sealed copy");
        assert_eq!(
            header.decode().unwrap().wake,
            hub_core::mailbox::copy::Wake::CALL
        );
    }
    assert_eq!(
        fixture
            .app
            .store()
            .outbox()
            .status(offer)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    endpoint.close().await;
}

/// A call answered at once wakes nobody: not the friend's closed phone, whose copy was still to
/// leave when the computer took the call.
#[tokio::test(start_paused = true)]
async fn a_call_answered_at_once_sends_no_mailbox_copy() {
    let fixture = FanOutFixture::new(101);
    let (offer, receipts) = queue_call_offer(&fixture);
    let phone = *fixture.peer_endpoints.last().unwrap();
    let endpoint = fixture.endpoint().await;
    let submits = Arc::new(Mutex::new(Vec::new()));
    let started = Instant::now();

    let (report, ()) = tokio::join!(
        fixture.flush_with(
            &endpoint,
            answering(receipts, move |id| (*id != phone).then_some(Duration::ZERO)),
            timed_mailbox(started, Arc::clone(&submits), Duration::ZERO),
            DeliveryRetryBatch::route(NOW_MS, 100, true),
            Some(true),
        ),
        async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            fixture.app.dm_calls.offer_withdrawn(offer);
        }
    );

    assert_eq!(report.delivered, 1);
    assert!(submitted_at(&submits).is_empty(), "no mailbox copy");
    assert_eq!(report.mailbox_acknowledged, 0);
    assert_eq!(report.mailbox_failed, 0);
    endpoint.close().await;
}
