use std::{future::pending, time::Duration};

use hub_net::{
    EndpointConfig, EndpointMode, HubConnection, HubConnectionEvent, HubConnectionEvents,
    HubDialer, HubProtocol, HubProtocolHandler, HubRouterBuilder, wait_for_endpoint_addr_change,
};
use iroh::{EndpointAddr, SecretKey, protocol::AcceptError};
use tokio::{sync::broadcast::error::TryRecvError, time::timeout};

#[derive(Debug)]
struct HoldConnection;

impl HubProtocolHandler for HoldConnection {
    async fn accept(&self, _connection: HubConnection) -> Result<(), AcceptError> {
        pending().await
    }
}

#[tokio::test]
async fn successful_dial_emits_connection_event() {
    let server_secret = SecretKey::from_bytes(&[61; 32]);
    let expected_server = server_secret.public();
    let server = EndpointConfig::new(server_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    let router_events = HubConnectionEvents::new();
    let mut router_receiver = router_events.subscribe();
    let router = HubRouterBuilder::new(server)
        .with_connection_events(router_events)
        .accept_handler(HubProtocol::FriendRequest, HoldConnection)
        .expect("register handler")
        .spawn()
        .expect("spawn router");
    let client = EndpointConfig::new(SecretKey::from_bytes(&[62; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind client");
    let expected_client = client.id();
    let events = HubConnectionEvents::new();
    let mut receiver = events.subscribe();
    let dialer = HubDialer::new(HubProtocol::FriendRequest).with_connection_events(events);

    let connection = timeout(
        Duration::from_secs(5),
        dialer.connect(&client, router.endpoint().addr()),
    )
    .await
    .expect("connect timeout")
    .expect("connect");
    assert_eq!(
        receiver.recv().await.expect("connection event"),
        HubConnectionEvent::ConnectionEstablished {
            remote_id: expected_server,
            protocol: HubProtocol::FriendRequest,
        }
    );
    assert_eq!(
        router_receiver
            .recv()
            .await
            .expect("inbound connection event"),
        HubConnectionEvent::ConnectionEstablished {
            remote_id: expected_client,
            protocol: HubProtocol::FriendRequest,
        }
    );

    connection.close(0u8.into(), b"test complete");
    client.close().await;
    router.shutdown().await.expect("router shutdown");
}

#[tokio::test]
async fn failed_dial_does_not_emit_connection_event() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[63; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::FriendRequest, HoldConnection)
        .expect("register handler")
        .spawn()
        .expect("spawn router");
    let client = EndpointConfig::new(SecretKey::from_bytes(&[64; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind client");
    let events = HubConnectionEvents::new();
    let mut receiver = events.subscribe();
    let dialer = HubDialer::new(HubProtocol::FriendPacket).with_connection_events(events);

    let result = timeout(
        Duration::from_secs(5),
        dialer.connect(&client, router.endpoint().addr()),
    )
    .await
    .expect("failed connect timeout");
    assert!(result.is_err());
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));

    client.close().await;
    router.shutdown().await.expect("router shutdown");
}

#[tokio::test]
async fn address_change_helper_returns_current_and_handles_endpoint_close() {
    let endpoint = EndpointConfig::new(SecretKey::from_bytes(&[65; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind endpoint");
    let current = endpoint.addr();
    let stale = EndpointAddr::new(SecretKey::from_bytes(&[66; 32]).public());

    assert_eq!(
        wait_for_endpoint_addr_change(&endpoint, stale).await,
        Some(current.clone())
    );

    let waiting = wait_for_endpoint_addr_change(&endpoint, current);
    endpoint.close().await;
    assert_eq!(
        timeout(Duration::from_secs(5), waiting)
            .await
            .expect("endpoint close timeout"),
        None
    );
}
