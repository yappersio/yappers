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
    AccountNetworkRuntimeConfig, AccountNetworkSupervisor, ContentResourceSignals,
    FriendRequestIngress, HubApp, InitialVaultProtector,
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
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use iroh::SecretKey;
use tokio::time::timeout;
#[path = "account_protocol_server/request_retry.rs"]
mod request_retry;

/// R-PAIR-4: pairing a sibling changes the account's manifest; the running
/// network carries it in place -- same endpoint, same runtime, no restart --
/// and every protocol answers with the new authority.
#[tokio::test]
async fn account_network_supervisor_applies_a_sibling_authority_change_in_place() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let mut supervisor = AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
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
            proof
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .clone(),
            1,
        )
        .unwrap();
    // Route publication re-prepares the local HubCard, which needs the advanced manifest to be
    // trusted, so the authorization commits together with it as the approver path does.
    let mut operations = proof.governance_operations.as_slice().to_vec();
    operations.push(authorization.clone());
    let advanced = validate_complete_governance(
        proof.manifest.decode().unwrap().id_body.account_id,
        &operations,
    )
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
            proof
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .as_slice(),
            &catalog.validated_manifest(advanced.manifest_id).unwrap(),
        )
        .unwrap();
    let endpoint_before = supervisor.endpoint_addr().unwrap().id;
    let refresh = supervisor.refresh_after_mutation().await.unwrap();
    let AccountNetworkRefresh::AuthorityApplied {
        previous_manifest_id,
        current_manifest_id,
        report,
    } = refresh
    else {
        panic!("a sibling's authority change is carried in place: {refresh:?}");
    };
    assert_eq!(
        previous_manifest_id,
        proof.manifest.decode().unwrap().manifest_id
    );
    assert_ne!(current_manifest_id, previous_manifest_id);
    assert_eq!(
        report.routes.manifest_refresh_routes + report.routes.unresolved_manifest_devices,
        1
    );
    assert_eq!(
        supervisor.authority_manifest_id(),
        Some(current_manifest_id)
    );
    assert_eq!(supervisor.restart_count(), 0);
    // The same runtime runs on: its endpoint, and the audio receiver taken
    // above, which a restarted runtime would offer again.
    assert_eq!(supervisor.endpoint_addr().unwrap().id, endpoint_before);
    assert!(supervisor.take_incoming_audio_sessions().unwrap().is_none());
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
        connection.close(0u8.into(), b"protocol still registered");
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
}

/// R-NET-4: the account's mailbox route going unreadable stops nothing: the
/// refresh reconciles, the running network runs on and `recover` finds it
/// running.
#[tokio::test]
async fn an_unreadable_mailbox_route_keeps_the_network_running() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let identity = app.store().local_identity().unwrap().unwrap();
    let mut supervisor = AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
        .await
        .unwrap();
    app.store()
        .hub_cards()
        .remove_account(identity.account_id())
        .unwrap();

    let endpoint = supervisor.endpoint_addr().unwrap().id;

    let AccountNetworkRefresh::Reconciled(report) =
        supervisor.refresh_after_mutation().await.unwrap()
    else {
        panic!("an unreadable mailbox route is no reason to stop or restart");
    };
    assert!(!report.mailbox_destinations_changed);
    assert_eq!(supervisor.identity(), Some(identity));
    assert_eq!(supervisor.endpoint_addr().unwrap().id, endpoint);
    assert_eq!(supervisor.restart_count(), 0);

    let recovered = supervisor.recover().await.unwrap();
    assert_eq!(recovered, AccountNetworkRouteReport::default());
    assert_eq!(supervisor.endpoint_addr().unwrap().id, endpoint);
    supervisor.shutdown().await.unwrap();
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

    for _ in 0..2 {
        AccountNetworkSupervisor::start_with_content(
            Arc::clone(&app),
            EndpointMode::LocalOnly,
            AccountNetworkRuntimeConfig::default(),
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
