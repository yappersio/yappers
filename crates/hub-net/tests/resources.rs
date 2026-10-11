use std::{fmt, future::pending, sync::Mutex, time::Duration};

use hub_net::{
    EndpointConfig, EndpointMode, HubConnectError, HubConnection, HubDialer, HubProtocol,
    HubProtocolHandler, HubRouterBuilder, HubStreamError, ProtocolLimits, ProtocolResourceError,
    ProtocolRuntime,
};
use iroh::{SecretKey, protocol::AcceptError};
use tokio::{
    sync::{Notify, oneshot},
    time::timeout,
};

struct SaturateStreams {
    first_ready: Mutex<Option<oneshot::Sender<()>>>,
    limit_sender: Mutex<Option<oneshot::Sender<HubStreamError>>>,
    release_first: Notify,
}

#[derive(Debug)]
struct HoldConnection;

impl HubProtocolHandler for HoldConnection {
    async fn accept(&self, _connection: HubConnection) -> Result<(), AcceptError> {
        pending().await
    }
}

impl fmt::Debug for SaturateStreams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("SaturateStreams").finish()
    }
}

impl HubProtocolHandler for SaturateStreams {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let result = connection.accept_bi().await;
        let first_sender = self.first_ready.lock().expect("ready lock poisoned").take();
        if let Some(sender) = first_sender {
            let stream = result.map_err(AcceptError::from_err)?;
            let _ = sender.send(());
            self.release_first.notified().await;
            drop(stream);
        } else {
            let error = result.expect_err("global stream limit");
            if let Some(sender) = self
                .limit_sender
                .lock()
                .expect("limit sender lock poisoned")
                .take()
            {
                let _ = sender.send(error);
            }
        }
        Ok(())
    }
}

#[test]
fn protocol_limits_are_nonzero_and_request_path_is_tighter() {
    for protocol in [
        HubProtocol::FriendRequest,
        HubProtocol::FriendPacket,
        HubProtocol::DeviceSync,
        HubProtocol::Pairing,
        HubProtocol::Mailbox,
        HubProtocol::DeviceCatalog,
        HubProtocol::PeerGovernance,
        HubProtocol::ManifestRefresh,
    ] {
        let limits = ProtocolLimits::for_protocol(protocol);
        assert!(limits.max_connections > 0);
        assert!(limits.max_inbound_connections_per_endpoint > 0);
        assert!(limits.max_inbound_connections_per_endpoint <= limits.max_connections);
        assert!(limits.max_streams > 0);
        assert!(!limits.post_alpn_accept_timeout.is_zero());
        assert!(!limits.connection_timeout.is_zero());
        assert!(!limits.frame_read_timeout.is_zero());
        assert!(!limits.frame_write_timeout.is_zero());
    }
    assert!(
        ProtocolLimits::for_protocol(HubProtocol::FriendPacket)
            .handler_timeout
            .is_some()
    );

    assert!(
        ProtocolLimits::for_protocol(HubProtocol::FriendRequest).max_connections
            < ProtocolLimits::for_protocol(HubProtocol::FriendPacket).max_connections
    );
}

#[test]
fn runtime_fails_closed_at_connection_and_stream_limits() {
    let limits = ProtocolLimits::for_protocol(HubProtocol::FriendRequest);
    let runtime = ProtocolRuntime::new(limits);
    let connections: Vec<_> = (0..limits.max_connections)
        .map(|_| runtime.try_acquire_connection().expect("connection permit"))
        .collect();
    assert_eq!(
        runtime.try_acquire_connection().unwrap_err(),
        ProtocolResourceError::ConnectionLimit
    );
    drop(connections);
    assert!(runtime.try_acquire_connection().is_ok());

    let streams: Vec<_> = (0..limits.max_streams)
        .map(|_| runtime.try_acquire_stream().expect("stream permit"))
        .collect();
    assert_eq!(
        runtime.try_acquire_stream().unwrap_err(),
        ProtocolResourceError::StreamLimit
    );
    drop(streams);
    assert!(runtime.try_acquire_stream().is_ok());
}

#[tokio::test]
async fn inbound_endpoint_admission_keeps_capacity_for_other_peers_and_releases_on_timeout() {
    let limits = ProtocolLimits::for_protocol(HubProtocol::FriendRequest);
    let runtime = ProtocolRuntime::new(limits);
    let peer_a = SecretKey::from_bytes(&[61; 32]).public();
    let peer_b = SecretKey::from_bytes(&[62; 32]).public();
    let permits: Vec<_> = (0..limits.max_inbound_connections_per_endpoint)
        .map(|_| {
            runtime
                .try_acquire_inbound_connection(peer_a, None, true)
                .expect("peer A permit")
        })
        .collect();

    assert_eq!(
        runtime
            .try_acquire_inbound_connection(peer_a, None, true)
            .unwrap_err(),
        ProtocolResourceError::EndpointConnectionLimit
    );
    let peer_b_permit = runtime
        .try_acquire_inbound_connection(peer_b, None, true)
        .expect("peer B remains admitted");
    drop(peer_b_permit);

    let timed_out_permit = permits.into_iter().next().expect("peer A permit");
    timeout(Duration::from_millis(1), async move {
        let _permit = timed_out_permit;
        pending::<()>().await;
    })
    .await
    .expect_err("stalled handler must time out");

    assert!(
        runtime
            .try_acquire_inbound_connection(peer_a, None, true)
            .is_ok()
    );
}

#[test]
fn mailbox_service_admission_caps_one_address_but_not_relayed_peers() {
    let mut limits = ProtocolLimits::mailbox_service();
    limits.max_inbound_connections_per_ip = Some(2);
    let runtime = ProtocolRuntime::new(limits);
    let office = Some("192.0.2.7".parse().unwrap());
    let peer = |marker: u8| SecretKey::from_bytes(&[marker; 32]).public();
    let first = runtime
        .try_acquire_inbound_connection(peer(71), office, true)
        .unwrap();
    let _second = runtime
        .try_acquire_inbound_connection(peer(72), office, true)
        .unwrap();
    assert_eq!(
        runtime
            .try_acquire_inbound_connection(peer(73), office, true)
            .unwrap_err(),
        ProtocolResourceError::IpConnectionLimit
    );
    assert!(
        runtime
            .try_acquire_inbound_connection(peer(73), None, true)
            .is_ok()
    );
    drop(first);
    assert!(
        runtime
            .try_acquire_inbound_connection(peer(73), office, true)
            .is_ok()
    );
}

#[tokio::test]
async fn router_path_enforces_stream_limit_on_real_connection() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[41; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    let (ready_sender, ready_receiver) = oneshot::channel();
    let (limit_sender, limit_receiver) = oneshot::channel();
    let handler = std::sync::Arc::new(SaturateStreams {
        first_ready: Mutex::new(Some(ready_sender)),
        limit_sender: Mutex::new(Some(limit_sender)),
        release_first: Notify::new(),
    });
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::FriendRequest, handler.clone())
        .expect("register handler")
        .spawn()
        .expect("spawn router");
    let first_client =
        EndpointConfig::new(SecretKey::from_bytes(&[42; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .expect("bind client");
    let first_connection = first_client
        .connect(router.endpoint().addr(), HubProtocol::FriendRequest.alpn())
        .await
        .expect("connect first client");
    let (mut first_send, first_recv) = first_connection.open_bi().await.expect("open first stream");
    first_send
        .write_all(&[1])
        .await
        .expect("make first stream visible");
    timeout(Duration::from_secs(5), ready_receiver)
        .await
        .expect("first stream timeout")
        .expect("first handler exited");

    let second_client =
        EndpointConfig::new(SecretKey::from_bytes(&[43; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .expect("bind second client");
    let second_connection = second_client
        .connect(router.endpoint().addr(), HubProtocol::FriendRequest.alpn())
        .await
        .expect("connect second client");
    let (mut second_send, second_recv) = second_connection
        .open_bi()
        .await
        .expect("open second stream");
    second_send
        .write_all(&[1])
        .await
        .expect("make second stream visible");

    let error = timeout(Duration::from_secs(5), limit_receiver)
        .await
        .expect("limit result timeout")
        .expect("handler exited");
    assert!(matches!(
        error,
        HubStreamError::Resource(ProtocolResourceError::StreamLimit)
    ));

    handler.release_first.notify_one();
    drop((first_send, first_recv, second_send, second_recv));
    first_connection.close(0u8.into(), b"test complete");
    second_connection.close(0u8.into(), b"test complete");
    first_client.close().await;
    second_client.close().await;
    router.shutdown().await.expect("router shutdown");
}

#[tokio::test]
async fn outbound_dialer_holds_connection_permits() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[51; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::FriendRequest, HoldConnection)
        .expect("register handler")
        .spawn()
        .expect("spawn router");
    let client = EndpointConfig::new(SecretKey::from_bytes(&[52; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind client");
    let dialer = HubDialer::new(HubProtocol::FriendRequest);
    let mut connections = Vec::new();
    for _ in 0..dialer.limits().max_connections {
        connections.push(
            dialer
                .connect(&client, router.endpoint().addr())
                .await
                .expect("bounded outbound connect"),
        );
    }
    assert!(matches!(
        dialer.connect(&client, router.endpoint().addr()).await,
        Err(HubConnectError::Resource(
            ProtocolResourceError::ConnectionLimit
        ))
    ));

    for connection in &connections {
        connection.close(0u8.into(), b"test complete");
    }
    drop(connections);
    client.close().await;
    router.shutdown().await.expect("router shutdown");
}

/// A raw handler that holds its connection, for a router built without the
/// Hub router's declines: a build that knows only this protocol.
#[derive(Debug)]
struct RawHold;

impl iroh::protocol::ProtocolHandler for RawHold {
    async fn accept(&self, _connection: iroh::endpoint::Connection) -> Result<(), AcceptError> {
        pending().await
    }
}

/// D7: a peer whose build lacks an ALPN refuses it in the handshake
/// (`no_application_protocol`, 0x178); the dialer classifies that as
/// `PeerLacksProtocol`, apart from network errors. One refusal never blocks:
/// the next dial goes out again (the confirm-then-block policy is tested on
/// an injected clock in `peer_protocol`). A Hub router that declines what it
/// does not serve now is never taken for a build that lacks the protocol.
#[tokio::test]
async fn dialer_classifies_a_refusal_and_one_refusal_does_not_block() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[0xd7; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    // A build that knows only friend requests.
    let router = iroh::protocol::Router::builder(server)
        .accept(HubProtocol::FriendRequest.alpn(), RawHold)
        .spawn();
    let server_id = router.endpoint().id();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[0xd8; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind client");
    let lacking = HubProtocol::DeviceCatalog;

    for attempt in 0..2 {
        let error = timeout(
            Duration::from_secs(10),
            HubDialer::new(lacking).connect(&client, router.endpoint().addr()),
        )
        .await
        .expect("refusal arrives before the deadline")
        .expect_err("the server does not serve the protocol");
        let refusal = error
            .peer_lacks_protocol()
            .unwrap_or_else(|| panic!("classified as a missing protocol, got {error:?}"));
        assert_eq!(refusal.remote(), server_id);
        assert_eq!(refusal.alpn(), lacking.alpn());
        assert_eq!(
            refusal.retry_after(),
            None,
            "attempt {attempt}: not confirmed"
        );
        assert!(!hub_net::peer_lacks_protocol(
            client.id(),
            server_id,
            lacking.alpn()
        ));
    }
    // The protocol the peer serves still dials.
    let served = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .expect("the served protocol connects");
    served.close(0u8.into(), b"test complete");
    drop(served);
    router.shutdown().await.expect("router shutdown");

    // A Hub router serving part of the protocols on a device key for a while
    // (pairing, a restore) declines the rest after the handshake: a dialer
    // sees "not now", never a refusal.
    let partial = EndpointConfig::new(SecretKey::from_bytes(&[0xd9; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind partial server");
    let partial = HubRouterBuilder::new(partial)
        .accept_handler(HubProtocol::FriendRequest, HoldConnection)
        .expect("register handler")
        .decline_unserved_protocols()
        .spawn()
        .expect("spawn partial router");
    let declined = timeout(
        Duration::from_secs(10),
        HubDialer::new(lacking).connect(&client, partial.endpoint().addr()),
    )
    .await
    .expect("handshake completes before the deadline")
    .expect("a known protocol is never refused in the handshake");
    let closed = timeout(Duration::from_secs(10), declined.closed())
        .await
        .expect("declined at once");
    assert!(
        matches!(
            &closed,
            iroh::endpoint::ConnectionError::ApplicationClosed(close)
                if close.error_code == 0u32.into()
        ),
        "{closed:?}"
    );
    drop(declined);
    client.close().await;
    partial.shutdown().await.expect("partial router shutdown");
}
