use std::{sync::Arc, time::Duration};

use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, IrohEndpointId},
    peer_governance_exchange::{PeerGovernancePageUnsigned, PeerGovernanceRequestUnsigned},
    wire::{ContentType, PeerGovernanceRequestNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, verify_hub_card};
use hub_net::{EndpointConfig, EndpointMode};
use hub_store::OutboxState;
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::SecretKey;

use super::*;
use crate::{InitialVaultProtector, rebuild::load_governance};

struct TestAccount {
    app: Arc<HubApp>,
    _directory: tempfile::TempDir,
}

#[tokio::test]
async fn in_place_authority_keeps_the_receiver_when_another_owner_holds_setup() {
    let account = TestAccount::new();
    let mut runtime =
        AccountNetworkRuntime::start(Arc::clone(&account.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let snapshots = runtime.mailbox_poll.as_ref().unwrap().subscribe();
    let local = runtime.identity().account_id();
    let resources = account.app.mailbox_resources.get(local).unwrap();
    let held = resources.fetch.begin_wait().await.unwrap();
    let permits = resources.setup.clone().acquire_many_owned(2).await.unwrap();
    let sibling = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    authorize_secondary(&account, &sibling, IrohEndpointId::from_bytes([188; 32]));
    tokio::time::timeout(Duration::from_secs(1), runtime.apply_authority_change())
        .await
        .unwrap()
        .unwrap();
    assert!(
        snapshots.has_changed().is_ok(),
        "the original receiver's channel stays open"
    );
    drop(permits);
    drop(held);
    runtime.shutdown().await.unwrap();
}

impl TestAccount {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        crate::friend_test_support::install_windows(&app);
        Self {
            app,
            _directory: directory,
        }
    }
}

fn append_governance(app: &HubApp, account: AccountId, operation: GovernanceEnvelope) {
    let loaded = load_governance(app.store(), account).unwrap();
    let mut operations = loaded.operations;
    operations.push(operation.clone());
    let manifest = validate_complete_governance(account, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    app.store()
        .append_governance_with_manifest(
            &operation,
            &loaded.frontier,
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
    app.rebuild_current_account_authority(account).unwrap();
    let authority = hub_viewbase::ValidatedMailboxAuthority::validate(account, operations).unwrap();
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)
        .unwrap();
    app.store()
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    app.rebuild_account_view(account).unwrap();
}

fn next_governance(app: &HubApp, account: AccountId) -> (GovernanceRefs, u64) {
    let loaded = load_governance(app.store(), account).unwrap();
    let height = loaded
        .operations
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    (GovernanceRefs::new(loaded.frontier).unwrap(), height)
}

fn interrupt_peer_refresh(
    observer: &TestAccount,
    observer_account: AccountId,
    peer_account: AccountId,
    observer_device: &DeviceKeyBundle,
    current: &crate::CurrentManifestAuthority,
    governance: &crate::rebuild::LoadedGovernance,
) {
    let local = observer
        .app
        .current_manifest_authority(observer_account)
        .unwrap();
    let identity = observer.app.store().local_identity().unwrap().unwrap();
    let request = observer_device
        .sign_peer_governance_request(PeerGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            local_account: observer_account,
            peer_account,
            target_manifest_id: current.manifest().manifest_id,
            target_governance_op_ids: hub_core::bounded::BoundedVec::new(
                current
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            requester_device_id: observer_device.device_id(),
            requester_device_generation: observer_device.generation(),
            requester_manifest_id: local.manifest().manifest_id,
            initiator_endpoint_id: identity.iroh_endpoint_id(),
            responder_endpoint_id: IrohEndpointId::from_bytes([214; 32]),
            request_nonce: PeerGovernanceRequestNonce::from_bytes([215; 32]),
            limit: 512,
        })
        .unwrap();
    observer
        .app
        .store()
        .peer_governance_refresh()
        .begin(request.clone())
        .unwrap();
    let envelope = governance
        .operations
        .iter()
        .find(|operation| {
            operation.unsigned.id_body.action_kind
                == hub_core::wire::GovernanceActionKind::REVOKE_WITH_LANES
        })
        .unwrap()
        .clone();
    let page = observer_device
        .sign_peer_governance_page(PeerGovernancePageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            local_account: observer_account,
            peer_account,
            target_manifest_id: current.manifest().manifest_id,
            responder_device_id: observer_device.device_id(),
            responder_device_generation: observer_device.generation(),
            responder_manifest_id: local.manifest().manifest_id,
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: hub_core::ids::PeerGovernanceClosureId::from_bytes([216; 32]),
            page_index: 0,
            next_cursor: Some(envelope.unsigned.governance_op_id),
            envelopes: hub_core::bounded::BoundedVec::new(vec![envelope]).unwrap(),
            complete: false,
        })
        .unwrap();
    let staged = observer
        .app
        .store()
        .peer_governance_refresh()
        .stage_page(&page)
        .unwrap();
    assert_eq!(staged.staged_record_count, 1);
    assert!(
        observer
            .app
            .store()
            .peer_governance()
            .snapshot(observer_account, peer_account)
            .unwrap()
            .unwrap()
            .frontier
            .refresh_required
    );
}

#[tokio::test]
async fn offline_contact_device_changes_refresh_authority_and_resume_delivery() {
    recover_offline_contact_authority(false, false).await;
}

#[tokio::test]
async fn interrupted_peer_refresh_recovers_authority_and_older_queued_delivery() {
    recover_offline_contact_authority(true, false).await;
}

#[tokio::test]
async fn running_network_rearms_contact_after_interrupted_peer_refresh() {
    recover_offline_contact_authority(false, true).await;
}

#[derive(Debug)]
struct FirstPrepareRendezvous {
    barrier: Arc<tokio::sync::Barrier>,
    entered: std::sync::atomic::AtomicBool,
}

impl FirstPrepareRendezvous {
    fn new(barrier: Arc<tokio::sync::Barrier>) -> Self {
        Self {
            barrier,
            entered: std::sync::atomic::AtomicBool::new(false),
        }
    }

    async fn wait(&self) {
        // Only the initial preparations must precede either outgoing adoption.
        // Claim before awaiting: cancellation leaves the counted barrier arrival
        // in place, and a retry must not join a new unmatched generation.
        if !self.entered.swap(true, std::sync::atomic::Ordering::AcqRel) {
            self.barrier.wait().await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn first_prepare_rendezvous_preserves_initial_pair_coordination() {
    use std::{future::Future, task::Poll};
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let a = FirstPrepareRendezvous::new(Arc::clone(&barrier));
    let b = FirstPrepareRendezvous::new(barrier);
    let mut first_a = Box::pin(a.wait());
    std::future::poll_fn(|context| {
        assert!(
            first_a.as_mut().poll(context).is_pending(),
            "A cannot return before B prepares"
        );
        Poll::Ready(())
    })
    .await;
    tokio::time::timeout(Duration::from_millis(10), b.wait())
        .await
        .expect("B's initial preparation releases the initial pair");
    tokio::time::timeout(Duration::from_millis(10), first_a)
        .await
        .expect("A returns only after the initial pair is prepared");
}

#[tokio::test(start_paused = true)]
async fn a_canceled_first_prepare_does_not_strand_its_retry_in_a_new_barrier_generation() {
    use std::{future::Future, task::Poll};
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let a = FirstPrepareRendezvous::new(Arc::clone(&barrier));
    let b = FirstPrepareRendezvous::new(barrier);
    let mut first_a = Box::pin(a.wait());
    std::future::poll_fn(|context| {
        assert!(first_a.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    // Tokio's barrier does not undo an arrived waiter on cancellation. B's
    // bounded completion below positively verifies A's counted arrival.
    drop(first_a);
    tokio::time::timeout(Duration::from_millis(10), b.wait())
        .await
        .expect("B's first prepare must release A's already-counted canceled arrival");
    tokio::time::timeout(Duration::from_millis(10), a.wait())
        .await
        .expect("A's retry must not require a second preparation from B");
}

#[derive(Debug)]
struct MutualRefreshIngress {
    inner: crate::ManifestRefreshIngress,
    served: FirstPrepareRendezvous,
    side: &'static str,
    started: std::time::Instant,
    tokio_started: tokio::time::Instant,
}

struct MutualRefreshHandlerPhase<'a> {
    ingress: &'a MutualRefreshIngress,
    request: hub_core::ids::ManifestRefreshRequestId,
    phase: &'static str,
}

impl Drop for MutualRefreshHandlerPhase<'_> {
    fn drop(&mut self) {
        // A service timeout can cancel the future before the barrier returns.
        // Recording the last phase distinguishes that from a prepared error.
        eprintln!(
            "mutual refresh side={} request={:?} phase=handler_drop last_phase={} wall_elapsed={:?} tokio_elapsed={:?}",
            self.ingress.side,
            self.request,
            self.phase,
            self.ingress.started.elapsed(),
            self.ingress.tokio_started.elapsed(),
        );
    }
}

impl hub_net::ManifestRefreshService for MutualRefreshIngress {
    async fn handle(
        &self,
        peer: hub_net::AuthenticatedTransportPeer,
        request: hub_core::manifest_refresh::ManifestRefreshRequest,
    ) -> Result<hub_net::PreparedManifestRefreshResponse, hub_net::ManifestRefreshServiceError>
    {
        let request_id = request.request_id;
        let preparing = std::time::Instant::now();
        let mut phase = MutualRefreshHandlerPhase {
            ingress: self,
            request: request_id,
            phase: "preparing",
        };
        eprintln!(
            "mutual refresh protocol=manifest_refresh side={} request={request_id:?} phase=entered peer={:?} responder={:?} elapsed={:?}",
            self.side,
            peer.endpoint_id(),
            request.unsigned.responder_endpoint_id,
            self.started.elapsed(),
        );
        let result = hub_net::ManifestRefreshService::handle(&self.inner, peer, request).await;
        // Only errors are printed: successful responses contain route secrets.
        eprintln!(
            "mutual refresh side={} request={request_id:?} phase=prepared elapsed={:?} preparation={:?} error={:?}",
            self.side,
            self.started.elapsed(),
            preparing.elapsed(),
            result.as_ref().err(),
        );
        phase.phase = "barrier";
        eprintln!(
            "mutual refresh side={} request={request_id:?} phase=barrier_enter elapsed={:?}",
            self.side,
            self.started.elapsed(),
        );
        self.served.wait().await;
        phase.phase = "returned";
        eprintln!(
            "mutual refresh side={} request={request_id:?} phase=barrier_exit elapsed={:?}",
            self.side,
            self.started.elapsed(),
        );
        result
    }
}

fn init_mutual_refresh_diagnostics() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        // The ingress logs its original rejection before mapping to Rejected;
        // the router logs the precise handler error behind its generic close.
        let initialized = tracing_subscriber::fmt()
            .with_env_filter("hub_app::manifest_refresh=debug,hub_net::router=debug")
            .with_test_writer()
            .try_init();
        match initialized {
            Ok(()) => eprintln!("mutual refresh diagnostics installed the targeted subscriber"),
            Err(error) => {
                eprintln!("mutual refresh diagnostics retained an existing subscriber: {error}");
            }
        }
    });
}

fn authorize_secondary(account: &TestAccount, device: &DeviceKeyBundle, endpoint: IrohEndpointId) {
    let local = account
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let root = account.app.unlock_local_root_windows().unwrap();
    let (parents, height) = next_governance(&account.app, local);
    append_governance(
        &account.app,
        local,
        root.root()
            .authorize_device(device, endpoint, parents, height)
            .unwrap(),
    );
    root.lock();
}

fn revoke_secondary(account: &TestAccount, device: &DeviceKeyBundle) {
    let local = account
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let root = account.app.unlock_local_root_windows().unwrap();
    let (parents, height) = next_governance(&account.app, local);
    append_governance(
        &account.app,
        local,
        root.root()
            .revoke_device(
                device.device_id(),
                device.generation(),
                0,
                None,
                parents,
                height,
            )
            .unwrap(),
    );
    root.lock();
}

fn cache_card_without_peer_governance(target: &TestAccount, source: &TestAccount) {
    let account = source
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let authority = source.app.current_manifest_authority(account).unwrap();
    let governance = load_governance(source.app.store(), account).unwrap();
    let card = source
        .app
        .prepared_local_hub_card(now_ms().unwrap())
        .unwrap()
        .unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest(), &governance.operations)
        .unwrap();
    let verified = verify_hub_card(
        card.card(),
        &hub_crypto::TestValidatedManifest(authority.manifest()),
    )
    .unwrap();
    target
        .app
        .store()
        .hub_cards()
        .put(
            &catalog
                .validated_manifest(authority.manifest().manifest_id)
                .unwrap(),
            &verified,
        )
        .unwrap();
}

#[tokio::test]
async fn mutually_stale_contacts_admit_a_new_requester_and_resume_delivery() {
    use hub_net::{FriendPacketHandler, HubProtocol, HubRouterBuilder, ManifestRefreshHandler};
    init_mutual_refresh_diagnostics();
    let started = std::time::Instant::now();
    let tokio_started = tokio::time::Instant::now();
    let a = TestAccount::new();
    let b = TestAccount::new();
    let old_a = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let old_b = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    authorize_secondary(
        &a,
        &old_a,
        IrohEndpointId::from_bytes(*SecretKey::from_bytes(&[232; 32]).public().as_bytes()),
    );
    authorize_secondary(
        &b,
        &old_b,
        IrohEndpointId::from_bytes(*SecretKey::from_bytes(&[233; 32]).public().as_bytes()),
    );
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[234; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let old_a_server = AccountProtocolServer::start(Arc::clone(&a.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let old_b_server = AccountProtocolServer::start(Arc::clone(&b.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let a_id = old_a_server.identity().account_id();
    let b_id = old_b_server.identity().account_id();
    let request = super::publication_tests::authored_request(&a.app, &old_a_server, &b.app, 231);
    super::publication_tests::send_request(&a.app, &b.app, &old_a_server, &old_b_server, &request)
        .await;
    let accepted = b
        .app
        .friend_authoring()
        .accept(
            old_b_server.signing_device(),
            b.app.current_manifest_authority(b_id).unwrap(),
            b.app
                .prepared_local_hub_card(now_ms().unwrap())
                .unwrap()
                .unwrap()
                .card(),
            a_id,
            request.request_id,
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    let receipt = super::publication_tests::send_decision(
        &old_b_server,
        old_a_server.endpoint_addr(),
        &accepted,
    )
    .await;
    b.app
        .deliveries()
        .apply_receipt_exchange(&receipt, now_ms().unwrap())
        .unwrap();
    a.app.rebuild_account_view(a_id).unwrap();
    let queued = a
        .app
        .friend_packet_authoring()
        .enqueue(
            old_a_server.signing_device(),
            a.app.current_manifest_proof(a_id).unwrap(),
            b_id,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "mutual stale authority",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    old_a_server.shutdown().await.unwrap();
    old_b_server.shutdown().await.unwrap();
    revoke_secondary(&a, &old_a);
    revoke_secondary(&b, &old_b);
    let new_a = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
    let new_b = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let requester = EndpointConfig::new(SecretKey::from_bytes(&[235; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    authorize_secondary(
        &a,
        &new_a,
        IrohEndpointId::from_bytes(*requester.id().as_bytes()),
    );
    authorize_secondary(
        &b,
        &new_b,
        IrohEndpointId::from_bytes(*SecretKey::from_bytes(&[236; 32]).public().as_bytes()),
    );
    let a_node = a
        .app
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let b_node = b
        .app
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let a_card = a_node
        .prepare_local_hub_card(&a.app, now_ms().unwrap())
        .unwrap();
    let b_card = b_node
        .prepare_local_hub_card(&b.app, now_ms().unwrap())
        .unwrap();
    cache_card_without_peer_governance(&a, &b);
    cache_card_without_peer_governance(&b, &a);
    for (local, peer) in [(&a, b_id), (&b, a_id)] {
        let own = local
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        assert!(matches!(
            local
                .app
                .store()
                .peer_destinations()
                .prepare_current(own, peer, None),
            Err(hub_store::PeerDestinationStoreError::AuthorityMismatch)
        ));
    }
    let old_peer = b
        .app
        .store()
        .peer_governance()
        .snapshot(b_id, a_id)
        .unwrap()
        .unwrap();
    let old_authority = validate_complete_governance(a_id, &old_peer.operations)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    assert!(
        !old_authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == new_a.device_id())
    );
    let served = Arc::new(tokio::sync::Barrier::new(2));
    let route = |card: &hub_core::hub_card::HubCard| {
        crate::ManifestRefreshRoute::new(card.unsigned.rotation_epoch)
    };
    let a_router = HubRouterBuilder::new(a_node.endpoint().clone())
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(MutualRefreshIngress {
                inner: crate::ManifestRefreshIngress::new(
                    Arc::clone(&a.app),
                    a_node.shared_signing_device(),
                    route(a_card.card()),
                ),
                served: FirstPrepareRendezvous::new(Arc::clone(&served)),
                side: "a",
                started,
                tokio_started,
            }),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(
                crate::FriendPacketIngress::new_with_authority(
                    Arc::clone(&a.app),
                    a_node.shared_signing_device(),
                    a.app.current_manifest_authority(a_id).unwrap(),
                )
                .unwrap(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let b_router = HubRouterBuilder::new(b_node.endpoint().clone())
        .accept_handler(
            HubProtocol::ManifestRefresh,
            ManifestRefreshHandler::new(MutualRefreshIngress {
                inner: crate::ManifestRefreshIngress::new(
                    Arc::clone(&b.app),
                    b_node.shared_signing_device(),
                    route(b_card.card()),
                ),
                served: FirstPrepareRendezvous::new(Arc::clone(&served)),
                side: "b",
                started,
                tokio_started,
            }),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::FriendPacket,
            FriendPacketHandler::new(
                crate::FriendPacketIngress::new_with_authority(
                    Arc::clone(&b.app),
                    b_node.shared_signing_device(),
                    b.app.current_manifest_authority(b_id).unwrap(),
                )
                .unwrap(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let a_refresh = a.app.manifest_refresh();
    let b_refresh = b.app.manifest_refresh();
    let b_device = b_node.shared_signing_device();
    let mut a_entropy = OsEntropy;
    let mut b_entropy = OsEntropy;
    for attempt in 0..8 {
        let attempt_started = std::time::Instant::now();
        let (a_result, b_result) = tokio::join!(
            a_refresh.refresh_accepted_contact(
                &requester,
                b_router.endpoint().addr(),
                a_id,
                &new_a,
                b_id,
                b_device.device_id(),
                b_device.generation(),
                &mut a_entropy
            ),
            b_refresh.refresh_accepted_contact(
                b_node.endpoint(),
                a_router.endpoint().addr(),
                b_id,
                &b_device,
                a_id,
                a_node.identity().device_id(),
                a_node.identity().device_generation(),
                &mut b_entropy
            ),
        );
        eprintln!(
            "mutual refresh attempt={attempt} elapsed={:?} duration={:?} a_ok={} a_error={:?} b_ok={} b_error={:?}",
            started.elapsed(),
            attempt_started.elapsed(),
            a_result.is_ok(),
            a_result.as_ref().err(),
            b_result.is_ok(),
            b_result.as_ref().err(),
        );
        if a_result.is_ok() && b_result.is_ok() {
            break;
        }
        assert!(
            attempt < 7,
            "mutual refresh did not recover: {a_result:?}, {b_result:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let route = DeliveryRetryRoute::new(
        &a.app,
        a_node.shared_signing_device(),
        a_id,
        b_id,
        now_ms().unwrap(),
    )
    .unwrap()
    .with_manifest_refresh(
        Arc::clone(&a.app),
        a_node.shared_signing_device(),
        b_device.device_id(),
        b_device.generation(),
    )
    .unwrap();
    let mut delivery = DeliveryRetryRuntime::spawn(
        Arc::clone(&a.app),
        a_node.endpoint().clone(),
        a_node.shared_signing_device(),
        vec![route],
        DeliveryRetryRuntimeConfig::default(),
    )
    .unwrap();
    assert_eq!(delivery.wait_startup().await.unwrap().delivered, 1);
    assert_eq!(
        a.app
            .store()
            .outbox()
            .status(queued.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    assert!(
        a.app
            .store()
            .outbox()
            .archived_received_receipt_identity(queued.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .delivery_revision
            > queued.envelope.delivery_revision
    );
    assert_eq!(
        b.app
            .store()
            .peer_destinations()
            .prepare_current(b_id, a_id, None)
            .unwrap()
            .manifest(),
        a.app.current_manifest_authority(a_id).unwrap().manifest()
    );
    delivery.shutdown().await.unwrap();
    a_router.shutdown().await.unwrap();
    b_router.shutdown().await.unwrap();
    requester.close().await;
    a_node.shutdown().await;
    b_node.shutdown().await;
    mailbox.close().await;
}

async fn recover_offline_contact_authority(interrupted_refresh: bool, late_refresh: bool) {
    let observer = TestAccount::new();
    let peer = TestAccount::new();
    let peer_account = peer
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let root = peer.app.unlock_local_root_windows().unwrap();
    let revoked = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let (parents, height) = next_governance(&peer.app, peer_account);
    append_governance(
        &peer.app,
        peer_account,
        root.root()
            .authorize_device(
                &revoked,
                IrohEndpointId::from_bytes([210; 32]),
                parents,
                height,
            )
            .unwrap(),
    );
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[211; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let observer_server =
        AccountProtocolServer::start(Arc::clone(&observer.app), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let peer_server = AccountProtocolServer::start(Arc::clone(&peer.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let observer_account = observer_server.identity().account_id();
    let observer_device = observer_server.signing_device();
    let observed_now_ms = now_ms().unwrap();
    let request =
        super::publication_tests::authored_request(&observer.app, &observer_server, &peer.app, 213);
    super::publication_tests::send_request(
        &observer.app,
        &peer.app,
        &observer_server,
        &peer_server,
        &request,
    )
    .await;
    let accepted = peer
        .app
        .friend_authoring()
        .accept(
            peer_server.signing_device(),
            peer.app.current_manifest_authority(peer_account).unwrap(),
            peer.app
                .prepared_local_hub_card(observed_now_ms)
                .unwrap()
                .unwrap()
                .card(),
            observer_account,
            request.request_id,
            observed_now_ms + 1,
            &mut OsEntropy,
        )
        .unwrap();
    let receipt = super::publication_tests::send_decision(
        &peer_server,
        observer_server.endpoint_addr(),
        &accepted,
    )
    .await;
    peer.app
        .deliveries()
        .apply_receipt_exchange(&receipt, observed_now_ms + 1)
        .unwrap();
    observer.app.rebuild_account_view(observer_account).unwrap();
    let old_peer_governance = observer
        .app
        .store()
        .peer_governance()
        .snapshot(observer_account, peer_account)
        .unwrap()
        .unwrap();
    let delivery = observer
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&observer_device),
            observer
                .app
                .current_manifest_proof(observer_account)
                .unwrap(),
            peer_account,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "delivery resumes after peer governance catches up",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            now_ms().unwrap(),
            &mut OsEntropy,
        )
        .unwrap();
    observer_server.shutdown().await.unwrap();
    peer_server.shutdown().await.unwrap();

    let (parents, height) = next_governance(&peer.app, peer_account);
    append_governance(
        &peer.app,
        peer_account,
        root.root()
            .revoke_device(
                revoked.device_id(),
                revoked.generation(),
                0,
                None,
                parents,
                height,
            )
            .unwrap(),
    );
    let paired = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let (parents, height) = next_governance(&peer.app, peer_account);
    append_governance(
        &peer.app,
        peer_account,
        root.root()
            .authorize_device(
                &paired,
                IrohEndpointId::from_bytes([212; 32]),
                parents,
                height,
            )
            .unwrap(),
    );
    root.lock();
    let peer_server = AccountProtocolServer::start(Arc::clone(&peer.app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    let newer = peer
        .app
        .prepared_local_hub_card(now_ms().unwrap())
        .unwrap()
        .unwrap();
    let governance = load_governance(peer.app.store(), peer_account).unwrap();
    let current = peer.app.current_manifest_authority(peer_account).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(current.manifest(), &governance.operations)
        .unwrap();
    let verified = verify_hub_card(
        newer.card(),
        &hub_crypto::TestValidatedManifest(current.manifest()),
    )
    .unwrap();
    // Reproduce stores written by the old card-only importer while the observer was offline.
    observer
        .app
        .store()
        .hub_cards()
        .put(
            &catalog
                .validated_manifest(current.manifest().manifest_id)
                .unwrap(),
            &verified,
        )
        .unwrap();
    assert_eq!(
        observer
            .app
            .store()
            .peer_governance()
            .snapshot(observer_account, peer_account)
            .unwrap()
            .unwrap(),
        old_peer_governance
    );
    assert!(matches!(
        observer.app.store().peer_destinations().prepare_current(
            observer_account,
            peer_account,
            None
        ),
        Err(hub_store::PeerDestinationStoreError::AuthorityMismatch)
    ));
    if interrupted_refresh {
        interrupt_peer_refresh(
            &observer,
            observer_account,
            peer_account,
            &observer_device,
            &current,
            &governance,
        );
    }
    let mut config = AccountNetworkRuntimeConfig::default();
    config.manifest_refresh.interval = Duration::from_millis(200);
    let mut runtime = AccountNetworkRuntime::start_with_config(
        Arc::clone(&observer.app),
        EndpointMode::LocalOnly,
        config,
    )
    .await
    .unwrap();
    assert!(
        runtime.route_report().delivery_routes <= 1,
        "an unresolved peer has at most one optional mailbox-only route"
    );
    assert_eq!(runtime.route_report().direct_only_peers, 0);
    assert_eq!(runtime.route_report().unresolved_delivery_peers, 1);
    assert_eq!(runtime.route_report().manifest_refresh_routes, 1);
    let mut refresh = runtime.manifest_refresh.subscribe();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if refresh
                .borrow()
                .is_some_and(|snapshot| snapshot.report.succeeded == 1)
            {
                break;
            }
            refresh.changed().await.unwrap();
        }
    })
    .await
    .expect("skipped contact refreshes without a delivery route");
    let recovered = observer
        .app
        .store()
        .peer_destinations()
        .prepare_current(observer_account, peer_account, None)
        .unwrap();
    assert_eq!(recovered.manifest(), current.manifest());
    assert!(
        !recovered
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == revoked.device_id())
    );
    assert!(
        recovered
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == paired.device_id())
    );
    if late_refresh {
        refresh.borrow_and_update();
        interrupt_peer_refresh(
            &observer,
            observer_account,
            peer_account,
            &observer_device,
            &current,
            &governance,
        );
        assert!(
            observer
                .app
                .store()
                .account_views()
                .materialize_current_checkpoint(observer_account)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            observer.app.store().peer_destinations().prepare_current(
                observer_account,
                peer_account,
                None,
            ),
            Err(hub_store::PeerDestinationStoreError::RefreshRequired)
        ));
        let rearmed = runtime.reconcile_routes().await.unwrap();
        assert!(
            rearmed.routes.delivery_routes <= 1,
            "a rearmed unresolved peer has at most one optional mailbox-only route"
        );
        assert_eq!(rearmed.routes.direct_only_peers, 0);
        assert_eq!(rearmed.routes.unresolved_delivery_peers, 1);
        assert_eq!(rearmed.routes.manifest_refresh_routes, 1);
        assert_eq!(rearmed.manifest_routes_applied, 1);
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                refresh.changed().await.unwrap();
                if refresh
                    .borrow()
                    .is_some_and(|snapshot| snapshot.report.succeeded == 1)
                {
                    break;
                }
            }
        })
        .await
        .expect("running network repairs an interrupted contact refresh");
        assert!(
            observer
                .app
                .store()
                .peer_governance_refresh()
                .marker(observer_account, peer_account)
                .unwrap()
                .is_none()
        );
    }
    let reconciled = runtime.reconcile_routes().await.unwrap();
    assert_eq!(reconciled.routes.delivery_routes, 1);
    assert_eq!(reconciled.routes.unresolved_delivery_peers, 0);
    let ticket_pending = observer
        .app
        .store()
        .mailbox()
        .needs_ticket_refresh(observer_account, peer_account)
        .unwrap();
    assert_eq!(
        reconciled.routes.manifest_refresh_routes,
        u16::from(ticket_pending)
    );
    assert!(
        runtime
            .manifest_routes
            .values()
            .all(|route| route.require_ticket)
    );
    runtime
        .retry_delivery(
            peer_account,
            delivery.envelope.delivery_id,
            now_ms().unwrap(),
        )
        .await
        .unwrap();
    let settled = observer
        .app
        .store()
        .outbox()
        .status(delivery.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(settled.state, OutboxState::Delivered);
    let receipt = observer
        .app
        .store()
        .outbox()
        .archived_received_receipt_identity(delivery.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert!(receipt.delivery_revision > delivery.envelope.delivery_revision);
    let received = peer
        .app
        .store()
        .inbox()
        .lookup_packet(receipt.packet_id)
        .unwrap()
        .unwrap();
    assert_eq!(received.delivery_id, delivery.envelope.delivery_id);
    assert_eq!(received.delivery_revision, receipt.delivery_revision);
    assert_eq!(
        received.recipient_manifest_id,
        current.manifest().manifest_id
    );
    assert!(
        observer
            .app
            .store()
            .peer_governance_refresh()
            .marker(observer_account, peer_account)
            .unwrap()
            .is_none()
    );
    runtime.shutdown().await.unwrap();
    peer_server.shutdown().await.unwrap();
    mailbox.close().await;
    let data_dir = observer._directory.path().to_path_buf();
    drop(observer.app);
    // A zero strong count precedes Store::drop's flush and lock release.
    // Wait for the actual resource, not the reference-count transition.
    let reopened = tokio::time::timeout(crate::MAILBOX_FETCH_SHUTDOWN, async {
        loop {
            match HubApp::open(Some(&data_dir)) {
                Ok(app) => break app,
                Err(hub_store::StoreError::DataDirLocked(_)) => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("store reopen after shutdown failed: {error}"),
            }
        }
    })
    .await
    .expect("store close releases its directory lock before reopening");
    assert_eq!(
        reopened
            .store()
            .peer_destinations()
            .prepare_current(observer_account, peer_account, None)
            .unwrap()
            .manifest(),
        current.manifest()
    );
}
