#![cfg(windows)]

use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

use hub_app::{
    AccountNetworkRouteReport, AccountNetworkRuntime, DefaultMailboxRoute, FriendRequestIngress,
    HubApp, InitialVaultProtector,
};
use hub_core::{friend::FriendDisplayName, wire::ContactState};
use hub_crypto::OsEntropy;
use hub_net::{
    EndpointConfig, EndpointMode, FriendRequestHandler, HubDialer, HubProtocol, HubRouterBuilder,
};
use hub_store::OutboxState;
use iroh::SecretKey;
use tokio::time::timeout;

#[tokio::test]
async fn account_network_runtime_composes_six_alpns_and_background_workers() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[71; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
    let runtime =
        AccountNetworkRuntime::start(Arc::clone(&app), EndpointMode::LocalOnly, &mailbox_route)
            .await
            .unwrap();
    let runtime_endpoint = runtime.endpoint().clone();
    assert_eq!(
        runtime.identity().iroh_endpoint_id().as_bytes(),
        runtime.endpoint().id().as_bytes()
    );
    assert_eq!(runtime.route_report(), AccountNetworkRouteReport::default());

    let client = EndpointConfig::new(SecretKey::from_bytes(&[72; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    for protocol in [
        HubProtocol::FriendRequest,
        HubProtocol::FriendPacket,
        HubProtocol::DeviceCatalog,
        HubProtocol::DeviceSync,
        HubProtocol::PeerGovernance,
        HubProtocol::ManifestRefresh,
    ] {
        let connection = timeout(
            Duration::from_secs(5),
            HubDialer::new(protocol).connect(&client, runtime.endpoint_addr()),
        )
        .await
        .unwrap()
        .unwrap();
        connection.close(0u8.into(), b"protocol registered");
    }

    runtime.shutdown().await.unwrap();
    assert!(runtime_endpoint.is_closed());
    client.close().await;
    mailbox.close().await;
}

#[tokio::test]
async fn startup_restores_pending_route_and_delivers_directly() {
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
    let authored = sender
        .friend_authoring()
        .request(
            sender_node.shared_signing_device(),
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
    sender_node.shutdown().await;

    let runtime =
        AccountNetworkRuntime::start(Arc::clone(&sender), EndpointMode::LocalOnly, &mailbox_route)
            .await
            .unwrap();
    assert_eq!(runtime.route_report().delivery_routes, 1);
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

    runtime.shutdown().await.unwrap();
    receiver_router.shutdown().await.unwrap();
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
