//! P-MULTI-DEVICE-DM D1: a delivery attempt dials every current device of the peer at once;
//! each answers with its own receipt, and a device left without one gets a mailbox copy.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use super::super::{
    DIRECT_FAILOVER_CANDIDATE_TIMEOUT, DIRECT_RECEIPT_GRACE, DeliveryMailboxTarget,
    DeliveryManifestRefreshContext, DeliveryRetryBatch, DeliveryRetryReport, DeliveryRetryTarget,
    DirectSendHook,
};
use super::PatternEntropy;
use super::relationship_fence_tests::{
    LOCAL_MNEMONIC, PEER_MNEMONIC, RelationshipAccountFixture, finalized_authority,
    install_local_account, retry_test_time,
};
use crate::{FriendRequestIngress, HubApp};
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
use hub_net::{
    EndpointConfig, EndpointMode, FriendControlBody, IrohEndpoint, IrohEndpointAddr, IrohSecretKey,
};
use hub_store::{OutboxReceiptApplyOutcome, OutboxState};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use tokio::sync::{Barrier, oneshot};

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
                    account.proof.manifest.id_body.mailbox_inbox_id,
                    GovernanceRefs::new(heads).unwrap(),
                    height,
                )
                .unwrap(),
        );
        operations.sort_unstable_by_key(|operation| operation.unsigned.governance_op_id);
        account.proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: validate_complete_governance(account_id, &operations)
                .unwrap()
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone(),
            governance_operations: GovernanceProofOperations::new(operations.clone()).unwrap(),
            checkpoint: None,
        };
        devices.push(device);
    }
    devices
}

/// Installs every governance operation of `account` as this app's own account.
fn install_complete(app: &HubApp, account: &RelationshipAccountFixture) {
    let mut operations = account.proof.governance_operations.as_slice().to_vec();
    operations.sort_unstable_by_key(|operation| operation.unsigned.id_body.logical_height);
    for operation in &operations {
        app.store()
            .governance()
            .append(operation, operation.unsigned.id_body.parents.as_slice())
            .unwrap();
    }
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&account.proof.manifest, &operations)
        .unwrap();
    app.persist_validated_manifest(&catalog, account.proof.manifest.manifest_id)
        .unwrap();
    app.rebuild_account_view(account.root.account_id()).unwrap();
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
    queued: hub_store::OutboxDelivery,
}

impl FanOutFixture {
    fn new() -> Self {
        let local = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 101);
        let mut peer = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
        let siblings = add_devices(&mut peer, &SIBLING_MARKERS);
        let directories = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let app = Arc::new(HubApp::open(Some(directories[0].path())).unwrap());
        install_local_account(&app, &local);
        let peer_app = Arc::new(HubApp::open(Some(directories[1].path())).unwrap());
        install_complete(&peer_app, &peer);
        let local_account = local.root.account_id();
        let peer_account = peer.root.account_id();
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
            Arc::clone(&local.device),
            local.proof_bytes(),
            retry_test_time,
        )
        .unwrap()
        .receive_from_mailbox_with_finalized_authority(
            FriendControlBody::Request(requested.request),
            &request_authority,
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
        app.deliveries()
            .cancel(accepted.delivery.envelope.delivery_id, 2_501)
            .unwrap();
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
        for (device, marker) in siblings.iter().zip(SIBLING_MARKERS) {
            let endpoint = *sibling_endpoint(marker).public().as_bytes();
            peer_endpoints.push(endpoint);
            receipts.insert(endpoint, receipt_from(&peer_app, device, &queued.envelope));
        }
        Self {
            app,
            _directories: directories,
            local,
            peer,
            peer_endpoints,
            receipts,
            queued,
        }
    }

    async fn endpoint(&self) -> IrohEndpoint {
        EndpointConfig::new(self.local.endpoint_secret.clone(), EndpointMode::LocalOnly)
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
        let destination = IrohEndpointAddr::new(self.peer.endpoint_secret.public());
        let mailbox = DeliveryMailboxTarget::new(
            &self.app,
            self.local.root.account_id(),
            self.peer.root.account_id(),
            IrohEndpointAddr::new(IrohSecretKey::from_bytes(&[90; 32]).public()),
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
        self.app
            .delivery_retry()
            .with_direct_send_hook(hook)
            .with_mailbox_submit_hook(Arc::new(move || {
                submits.fetch_add(1, Ordering::AcqRel);
                Box::pin(async { true })
            }))
            .flush_route_configured(
                endpoint,
                target,
                Some(&refresh),
                DeliveryRetryBatch::route(NOW_MS, 100, true),
            )
            .await
            .unwrap()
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
    let fixture = FanOutFixture::new();
    let dialed = Arc::new(Mutex::new(Vec::new()));
    // Each device answers only once all three are dialed: an attempt that dialed one
    // device at a time would time out on the first one instead.
    let barrier = Arc::new(Barrier::new(3));
    let receipts = fixture.receipts.clone();
    let observed = Arc::clone(&dialed);
    let hook: DirectSendHook = Arc::new(move |destination: IrohEndpointAddr| {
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
    let fixture = FanOutFixture::new();
    let offline = *fixture.peer_endpoints.last().unwrap();
    let (parked_tx, parked_rx) = oneshot::channel::<()>();
    let parked = Arc::new(Mutex::new(Some(parked_tx)));
    let receipts = fixture.receipts.clone();
    let hook: DirectSendHook = Arc::new(move |destination: IrohEndpointAddr| {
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
            Arc::new(move |_: IrohEndpointAddr| {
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
