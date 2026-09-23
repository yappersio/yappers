#![cfg(windows)]

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use hub_app::{
    AccountContentRuntimeConfig, AccountNetworkRefresh, AccountNetworkRouteReport,
    AccountNetworkSupervisor, AccountNetworkSupervisorError, ContentResourceSignals,
    DefaultMailboxRoute, FriendRequestIngress, HubApp, InitialVaultProtector,
};
use hub_core::{
    codec::decode_canonical_body,
    friend::FriendDisplayName,
    ids::{ContentId, IrohEndpointId},
    manifest::ManifestGovernanceProof,
    sender_authority::FinalizedArtifactAuthorityEvidence,
    wire::ContactState,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{
    AuthenticatedTransportPeer, CiphertextBlobStatus, EndpointConfig, EndpointMode,
    FilesystemBlobStore, FriendControlBody, FriendRequestHandler, FriendRequestService,
    FriendRequestServiceError, HubDialer, HubProtocol, HubRouterBuilder, PreparedFriendReceipt,
};
use hub_store::OutboxState;
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::SecretKey;
use tokio::time::timeout;

struct DropFirstFriendRequestReceipt {
    inner: FriendRequestIngress,
    drop_next: AtomicBool,
    post_commit: Arc<AtomicBool>,
}

impl std::fmt::Debug for DropFirstFriendRequestReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DropFirstFriendRequestReceipt")
            .finish_non_exhaustive()
    }
}

impl FriendRequestService for DropFirstFriendRequestReceipt {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendRequestServiceError> {
        let receipt = self.inner.handle(peer, body, authority).await?;
        if self.drop_next.swap(false, Ordering::AcqRel) {
            self.post_commit.store(true, Ordering::Release);
            return Err(FriendRequestServiceError::Rejected(
                "simulated lost receipt",
            ));
        }
        Ok(receipt)
    }
}

#[tokio::test]
async fn account_network_supervisor_restarts_all_alpns_after_authority_change() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[71; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
    let mut supervisor = AccountNetworkSupervisor::start(
        Arc::clone(&app),
        EndpointMode::LocalOnly,
        mailbox_route.clone(),
    )
    .await
    .unwrap();
    assert_eq!(
        supervisor.identity().unwrap().iroh_endpoint_id().as_bytes(),
        supervisor.endpoint_addr().unwrap().id.as_bytes()
    );
    let responder_identity = supervisor.identity().unwrap();
    assert_eq!(
        supervisor.route_report(),
        Some(AccountNetworkRouteReport::default())
    );
    let initial_audio_sessions = supervisor
        .take_incoming_audio_sessions()
        .unwrap()
        .expect("initial runtime exposes one audio receiver");
    assert!(supervisor.take_incoming_audio_sessions().unwrap().is_none());
    drop(initial_audio_sessions);

    let client = EndpointConfig::new(SecretKey::from_bytes(&[72; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    for protocol in [
        HubProtocol::Pairing,
        HubProtocol::FriendRequest,
        HubProtocol::FriendPacket,
        HubProtocol::DeviceCatalog,
        HubProtocol::DeviceSync,
        HubProtocol::PeerGovernance,
        HubProtocol::ManifestRefresh,
        HubProtocol::LiveAudio,
    ] {
        let connection = timeout(
            Duration::from_secs(5),
            HubDialer::new(protocol).connect(&client, supervisor.endpoint_addr().unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
        connection.close(0u8.into(), b"protocol registered");
    }

    let proof = app
        .current_manifest_proof(supervisor.identity().unwrap().account_id())
        .unwrap();
    let proof = decode_canonical_body::<ManifestGovernanceProof>(proof.as_slice()).unwrap();
    let mut entropy = OsEntropy;
    let added_device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let added_endpoint = SecretKey::from_bytes(&[74; 32]).public();
    let root = app.unlock_local_root_windows().unwrap();
    let authorization = root
        .root()
        .authorize_device(
            &added_device,
            IrohEndpointId::from_bytes(*added_endpoint.as_bytes()),
            proof.manifest.id_body.mailbox_inbox_id,
            proof.manifest.id_body.governance_heads.clone(),
            1,
        )
        .unwrap();
    // The restarted runtime reinstalls the local HubCard, which needs the advanced manifest to
    // be trusted, so the authorization commits together with it as the approver path does.
    let mut operations = proof.governance_operations.as_slice().to_vec();
    operations.push(authorization.clone());
    let advanced = validate_complete_governance(proof.manifest.id_body.account_id, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&advanced, &operations).unwrap();
    app.store()
        .append_governance_with_manifest(
            &authorization,
            proof.manifest.id_body.governance_heads.as_slice(),
            &catalog.validated_manifest(advanced.manifest_id).unwrap(),
        )
        .unwrap();
    let refresh = supervisor.refresh_after_mutation().await.unwrap();
    let AccountNetworkRefresh::Restarted {
        previous_manifest_id,
        current_manifest_id,
        restart_count,
        routes,
    } = refresh
    else {
        panic!("authority mutation must restart the account network runtime");
    };
    assert_eq!(previous_manifest_id, proof.manifest.manifest_id);
    assert_ne!(current_manifest_id, previous_manifest_id);
    assert_eq!(restart_count, 1);
    assert_eq!(
        routes.manifest_refresh_routes + routes.unresolved_manifest_devices,
        1
    );
    assert_eq!(supervisor.restart_count(), 1);
    assert!(supervisor.take_incoming_audio_sessions().unwrap().is_some());
    for protocol in [
        HubProtocol::Pairing,
        HubProtocol::FriendRequest,
        HubProtocol::FriendPacket,
        HubProtocol::DeviceCatalog,
        HubProtocol::DeviceSync,
        HubProtocol::PeerGovernance,
        HubProtocol::ManifestRefresh,
        HubProtocol::LiveAudio,
    ] {
        let connection = timeout(
            Duration::from_secs(5),
            HubDialer::new(protocol).connect(&client, supervisor.endpoint_addr().unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
        connection.close(0u8.into(), b"restarted protocol registered");
    }
    let added_client =
        EndpointConfig::new(SecretKey::from_bytes(&[74; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let current_proof = app
        .current_manifest_proof(responder_identity.account_id())
        .unwrap();
    let fetched = app
        .device_catalog()
        .fetch(
            &added_client,
            supervisor.endpoint_addr().unwrap(),
            &added_device,
            &current_proof,
            responder_identity.device_id(),
            responder_identity.device_generation(),
            &mut OsEntropy,
        )
        .await
        .unwrap();
    assert_eq!(fetched.requester_manifest_id(), current_manifest_id);
    added_client.close().await;

    supervisor.shutdown().await.unwrap();
    client.close().await;
    mailbox.close().await;
}

#[tokio::test]
async fn account_network_supervisor_registers_room_sync_and_bootstrap_alpns() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[85; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
    let supervisor =
        AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly, mailbox_route)
            .await
            .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[86; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    for protocol in [HubProtocol::RoomSync, HubProtocol::RoomBootstrap] {
        let connection = timeout(
            Duration::from_secs(5),
            HubDialer::new(protocol).connect(&client, supervisor.endpoint_addr().unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
        connection.close(0u8.into(), b"room protocol registered");
    }

    supervisor.shutdown().await.unwrap();
    client.close().await;
    mailbox.close().await;
}

#[tokio::test]
async fn live_reconcile_adds_connection_retry_route_and_removes_blocked_peer() {
    let sender_directory = tempfile::tempdir().unwrap();
    let receiver_directory = tempfile::tempdir().unwrap();
    let sender = Arc::new(HubApp::open(Some(sender_directory.path())).unwrap());
    let receiver = Arc::new(HubApp::open(Some(receiver_directory.path())).unwrap());
    sender
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    receiver
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let sender_identity = sender.store().local_identity().unwrap().unwrap();
    let receiver_identity = receiver.store().local_identity().unwrap().unwrap();
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[73; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();

    let receiver_node = receiver
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let receiver_card = receiver_node
        .prepare_local_hub_card(&receiver, &mailbox_route, now_ms())
        .unwrap();
    let receiver_proof = receiver
        .current_manifest_proof(receiver_identity.account_id())
        .unwrap();
    let receiver_ingress = FriendRequestIngress::new(
        Arc::clone(&receiver),
        receiver_node.shared_signing_device(),
        receiver_proof,
    )
    .unwrap();
    let post_commit = Arc::new(AtomicBool::new(false));
    let receiver_ingress = DropFirstFriendRequestReceipt {
        inner: receiver_ingress,
        drop_next: AtomicBool::new(true),
        post_commit: Arc::clone(&post_commit),
    };
    let receiver_router = HubRouterBuilder::new(receiver_node.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(receiver_ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();

    let sender_node = sender
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let sender_card = sender_node
        .prepare_local_hub_card(&sender, &mailbox_route, now_ms())
        .unwrap();
    let sender_proof = sender
        .current_manifest_proof(sender_identity.account_id())
        .unwrap();
    let sender_device = sender_node.shared_signing_device();
    sender_node.shutdown().await;

    let mut supervisor = AccountNetworkSupervisor::start(
        Arc::clone(&sender),
        EndpointMode::LocalOnly,
        mailbox_route.clone(),
    )
    .await
    .unwrap();
    assert_eq!(supervisor.route_report().unwrap().delivery_routes, 0);
    let authored = sender
        .friend_authoring()
        .request(
            Arc::clone(&sender_device),
            sender_proof,
            sender_card.card(),
            receiver_card.card(),
            FriendDisplayName::new("Sender".to_owned()).unwrap(),
            None,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let delivery_id = authored.delivery.envelope.delivery_id;
    let AccountNetworkRefresh::Reconciled(reconciled) =
        supervisor.refresh_after_mutation().await.unwrap()
    else {
        panic!("contact mutation must not restart unchanged authority");
    };
    assert_eq!(reconciled.routes.delivery_routes, 1);
    assert_eq!(reconciled.delivery_routes_applied, 1);
    assert_eq!(reconciled.delivery_routes_removed, 0);
    timeout(Duration::from_secs(10), async {
        loop {
            if post_commit.load(Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        sender
            .store()
            .outbox()
            .status(delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Pending
    );
    supervisor.shutdown().await.unwrap();
    supervisor = AccountNetworkSupervisor::start(
        Arc::clone(&sender),
        EndpointMode::LocalOnly,
        mailbox_route.clone(),
    )
    .await
    .unwrap();
    let route_report = supervisor.route_report().unwrap();
    assert_eq!(route_report.delivery_routes, 1);
    assert_eq!(route_report.unresolved_delivery_peers, 0);
    timeout(Duration::from_secs(10), async {
        loop {
            let status = sender
                .store()
                .outbox()
                .status(delivery_id)
                .unwrap()
                .unwrap();
            if status.state == OutboxState::Delivered {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let receiver_view = receiver
        .rebuild_account_view(receiver_identity.account_id())
        .unwrap();
    assert!(
        receiver_view
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(
                |contact| contact.peer_account == sender_identity.account_id()
                    && contact.state == ContactState::PENDING
            )
    );
    sender
        .friend_private_decisions()
        .block(&sender_device, receiver_identity.account_id(), now_ms())
        .unwrap();
    let AccountNetworkRefresh::Reconciled(reconciled) =
        supervisor.refresh_after_mutation().await.unwrap()
    else {
        panic!("block mutation must not restart unchanged authority");
    };
    assert_eq!(reconciled.routes.delivery_routes, 0);
    assert_eq!(reconciled.delivery_routes_applied, 0);
    assert_eq!(reconciled.delivery_routes_removed, 1);

    supervisor.shutdown().await.unwrap();
    receiver_router.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn reconciliation_failure_stops_network_and_recover_restarts_it() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let identity = app.store().local_identity().unwrap().unwrap();
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[75; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
    let mut supervisor =
        AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly, mailbox_route)
            .await
            .unwrap();
    app.store()
        .hub_cards()
        .remove_account(identity.account_id())
        .unwrap();

    assert!(matches!(
        supervisor.refresh_after_mutation().await,
        Err(AccountNetworkSupervisorError::RefreshStopped(_))
    ));
    assert_eq!(supervisor.identity(), None);
    assert_eq!(supervisor.endpoint_addr(), None);
    assert_eq!(supervisor.route_report(), None);

    let recovered = supervisor.recover().await.unwrap();
    assert_eq!(recovered, AccountNetworkRouteReport::default());
    assert_eq!(supervisor.identity(), Some(identity));
    assert!(supervisor.endpoint_addr().is_some());
    supervisor.shutdown().await.unwrap();
    mailbox.close().await;
}

#[tokio::test]
async fn content_supervisor_restart_keeps_shared_blob_store_open() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(&directory.path().join("app"))).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
        .await
        .unwrap();
    let source = directory.path().join("ciphertext");
    std::fs::write(&source, b"opaque ciphertext").unwrap();
    let stored = blobs
        .import_pinned_ciphertext(source, ContentId::from_bytes([0x91; 32]))
        .await
        .unwrap();
    let (signals, _) = tokio::sync::watch::channel(ContentResourceSignals::unknown());
    let content = AccountContentRuntimeConfig::new(blobs.clone(), signals.subscribe());
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[0x92; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();

    for _ in 0..2 {
        AccountNetworkSupervisor::start_with_content(
            Arc::clone(&app),
            EndpointMode::LocalOnly,
            mailbox_route.clone(),
            content.clone(),
        )
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
        assert_eq!(
            blobs.ciphertext_status(stored.hash).await.unwrap(),
            CiphertextBlobStatus::Complete {
                size: stored.ciphertext_size
            }
        );
    }

    blobs.shutdown().await.unwrap();
    mailbox.close().await;
}

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}
