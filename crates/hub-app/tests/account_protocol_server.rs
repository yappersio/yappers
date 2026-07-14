#![cfg(windows)]

use std::{sync::Arc, time::Duration};

use hub_app::{AccountProtocolServer, DefaultMailboxRoute, HubApp, InitialVaultProtector};
use hub_net::{EndpointConfig, EndpointMode, HubConnectionEvent, HubDialer, HubProtocol};
use iroh::SecretKey;
use tokio::time::timeout;

#[tokio::test]
async fn one_account_protocol_server_registers_six_alpns_and_shuts_down() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let mailbox = EndpointConfig::new(SecretKey::from_bytes(&[71; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
    let runtime = AccountProtocolServer::start_with_mailbox_route(
        Arc::clone(&app),
        EndpointMode::LocalOnly,
        &mailbox_route,
    )
    .await
    .unwrap();
    let runtime_endpoint = runtime.endpoint().clone();
    assert_eq!(
        runtime.identity().iroh_endpoint_id().as_bytes(),
        runtime.endpoint().id().as_bytes()
    );

    let client = EndpointConfig::new(SecretKey::from_bytes(&[72; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let mut events = runtime.connection_events().subscribe();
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
        assert_eq!(
            timeout(Duration::from_secs(5), events.recv())
                .await
                .unwrap()
                .unwrap(),
            HubConnectionEvent::ConnectionEstablished {
                remote_id: client.id(),
                protocol,
            }
        );
        connection.close(0u8.into(), b"protocol registered");
    }

    runtime.shutdown().await.unwrap();
    assert!(runtime_endpoint.is_closed());
    client.close().await;
    mailbox.close().await;
}
