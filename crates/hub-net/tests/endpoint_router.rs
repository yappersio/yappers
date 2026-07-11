use std::{
    fmt,
    future::pending,
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubRouterBuildError, HubRouterBuilder,
};
use iroh::{SecretKey, protocol::AcceptError};
use tokio::{sync::oneshot, time::timeout};

struct ObserveRemote {
    sender: Arc<Mutex<Option<oneshot::Sender<hub_core::ids::IrohEndpointId>>>>,
}

struct BlockUntilShutdown {
    accepted: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    shutdown: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl fmt::Debug for BlockUntilShutdown {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("BlockUntilShutdown").finish()
    }
}

impl HubProtocolHandler for BlockUntilShutdown {
    async fn accept(&self, _connection: HubConnection) -> Result<(), AcceptError> {
        if let Some(sender) = self.accepted.lock().expect("accepted lock poisoned").take() {
            let _ = sender.send(());
        }
        pending().await
    }

    async fn shutdown(&self) {
        if let Some(sender) = self.shutdown.lock().expect("shutdown lock poisoned").take() {
            let _ = sender.send(());
        }
    }
}

impl fmt::Debug for ObserveRemote {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ObserveRemote").finish()
    }
}

impl HubProtocolHandler for ObserveRemote {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        if let Some(sender) = self.sender.lock().expect("observer lock poisoned").take() {
            let _ =
                sender.send(AuthenticatedTransportPeer::from_connection(&connection).endpoint_id());
        }
        Ok(())
    }
}

#[tokio::test]
async fn local_router_authenticates_remote_and_shuts_down() {
    let server_secret = SecretKey::from_bytes(&[7; 32]);
    let client_secret = SecretKey::from_bytes(&[9; 32]);
    let expected_server = server_secret.public();
    let expected_client = client_secret.public();

    let server = EndpointConfig::new(server_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    assert_eq!(server.id(), expected_server);

    let (sender, receiver) = oneshot::channel();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::FriendRequest,
            ObserveRemote {
                sender: Arc::new(Mutex::new(Some(sender))),
            },
        )
        .expect("register friend request")
        .spawn()
        .expect("spawn router");
    assert_eq!(router.endpoint().bound_sockets().len(), 1);
    assert!(router.endpoint().bound_sockets()[0].ip().is_loopback());

    let client = EndpointConfig::new(client_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind client");
    let unsupported = timeout(
        Duration::from_secs(5),
        client.connect(router.endpoint().addr(), HubProtocol::FriendPacket.alpn()),
    )
    .await
    .expect("unsupported ALPN timeout");
    assert!(unsupported.is_err());

    let connection = timeout(
        Duration::from_secs(5),
        HubDialer::new(HubProtocol::FriendRequest).connect(&client, router.endpoint().addr()),
    )
    .await
    .expect("connect timeout")
    .expect("connect");
    assert_eq!(connection.remote_id(), expected_server);
    assert_eq!(
        timeout(Duration::from_secs(5), receiver)
            .await
            .expect("handler timeout")
            .expect("handler exited"),
        hub_core::ids::IrohEndpointId::from_bytes(*expected_client.as_bytes())
    );

    connection.close(0u8.into(), b"test complete");
    client.close().await;
    router.shutdown().await.expect("router shutdown");
    assert!(router.is_shutdown());
    router.shutdown().await.expect("idempotent router shutdown");
}

#[tokio::test]
async fn router_registry_rejects_empty_and_duplicate_protocols() {
    let empty_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[11; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .expect("bind empty endpoint");
    assert!(matches!(
        HubRouterBuilder::new(empty_endpoint).spawn(),
        Err(HubRouterBuildError::EmptyRegistry)
    ));

    let duplicate_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[12; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .expect("bind duplicate endpoint");
    let (first_sender, _first_receiver) = oneshot::channel();
    let builder = HubRouterBuilder::new(duplicate_endpoint)
        .accept_handler(
            HubProtocol::DeviceSync,
            ObserveRemote {
                sender: Arc::new(Mutex::new(Some(first_sender))),
            },
        )
        .expect("register first handler");
    let (second_sender, _second_receiver) = oneshot::channel();
    assert!(matches!(
        builder.accept_handler(
            HubProtocol::DeviceSync,
            ObserveRemote {
                sender: Arc::new(Mutex::new(Some(second_sender))),
            },
        ),
        Err(HubRouterBuildError::DuplicateProtocol(
            HubProtocol::DeviceSync
        ))
    ));
}

#[tokio::test]
async fn router_shutdown_notifies_then_cancels_in_flight_handler() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[21; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    let (accepted_sender, accepted_receiver) = oneshot::channel();
    let (shutdown_sender, shutdown_receiver) = oneshot::channel();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceSync,
            BlockUntilShutdown {
                accepted: Arc::new(Mutex::new(Some(accepted_sender))),
                shutdown: Arc::new(Mutex::new(Some(shutdown_sender))),
            },
        )
        .expect("register handler")
        .spawn()
        .expect("spawn router");
    let client = EndpointConfig::new(SecretKey::from_bytes(&[22; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind client");
    let _connection = client
        .connect(router.endpoint().addr(), HubProtocol::DeviceSync.alpn())
        .await
        .expect("connect");
    timeout(Duration::from_secs(5), accepted_receiver)
        .await
        .expect("accept timeout")
        .expect("handler exited");

    timeout(Duration::from_secs(5), router.shutdown())
        .await
        .expect("router shutdown timeout")
        .expect("router shutdown");
    timeout(Duration::from_secs(1), shutdown_receiver)
        .await
        .expect("handler shutdown timeout")
        .expect("handler shutdown sender dropped");
    assert!(router.is_shutdown());
    client.close().await;
}

#[test]
fn endpoint_config_debug_redacts_secret_key() {
    let debug = format!(
        "{:?}",
        EndpointConfig::new(SecretKey::from_bytes(&[42; 32]), EndpointMode::Public)
    );
    assert!(debug.contains("endpoint_id"));
    assert!(!debug.contains("42, 42"));
}
