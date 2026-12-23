//! A hosted service's full share: the oldest silent connection gives way to a newcomer.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use hub_net::{
    EndpointConfig, EndpointMode, HubConnection, HubProtocol, HubProtocolHandler, HubRouterBuilder,
    ProtocolLimits, StrangerConnections,
};
use iroh::{SecretKey, endpoint::Connection, protocol::AcceptError};
use tokio::time::timeout;

#[derive(Debug)]
struct Hold;

impl HubProtocolHandler for Hold {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        connection.closed().await;
        Ok(())
    }
}

async fn local_endpoint(seed: u8) -> hub_net::IrohEndpoint {
    EndpointConfig::new(SecretKey::from_bytes(&[seed; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap()
}

/// Whether the service keeps `connection`: a refused one is closed at once.
async fn is_kept(connection: &Connection) -> bool {
    timeout(Duration::from_millis(700), connection.closed())
        .await
        .is_err()
}

#[tokio::test]
async fn a_silent_connection_gives_way_once_it_had_time_to_sign_in() {
    let mut limits = ProtocolLimits::mailbox_service();
    limits.stranger_connections = Some(StrangerConnections {
        total: 2,
        per_source: 2,
        relayed: 2,
    });
    let router = HubRouterBuilder::new(local_endpoint(0x61).await)
        .accept_handler_with_limits(HubProtocol::Mailbox, Hold, limits)
        .unwrap()
        .spawn()
        .unwrap();
    let address = router.endpoint().addr();
    let mut clients = Vec::new();
    let mut connections = Vec::new();
    for seed in 0x62..0x64 {
        let client = local_endpoint(seed).await;
        connections.push(
            client
                .connect(address.clone(), HubProtocol::Mailbox.alpn())
                .await
                .unwrap(),
        );
        clients.push(client);
    }
    assert!(is_kept(&connections[0]).await && is_kept(&connections[1]).await);

    // Too early: nobody pushes out a connection that is still signing in.
    let newcomer = local_endpoint(0x64).await;
    let early = newcomer
        .connect(address.clone(), HubProtocol::Mailbox.alpn())
        .await
        .unwrap();
    assert!(!is_kept(&early).await);
    assert!(is_kept(&connections[0]).await);

    tokio::time::sleep(Duration::from_secs(10)).await;
    let late = newcomer
        .connect(address, HubProtocol::Mailbox.alpn())
        .await
        .unwrap();
    assert!(is_kept(&late).await, "the newcomer has its place");
    assert!(!is_kept(&connections[0]).await, "the oldest gave way");
    assert!(is_kept(&connections[1]).await, "only the oldest");
    router.shutdown().await.unwrap();
}
