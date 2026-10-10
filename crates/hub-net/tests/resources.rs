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
                .try_acquire_inbound_connection(peer_a, None)
                .expect("peer A permit")
        })
        .collect();

    assert_eq!(
        runtime
            .try_acquire_inbound_connection(peer_a, None)
            .unwrap_err(),
        ProtocolResourceError::EndpointConnectionLimit
    );
    let peer_b_permit = runtime
        .try_acquire_inbound_connection(peer_b, None)
        .expect("peer B remains admitted");
    drop(peer_b_permit);

    let timed_out_permit = permits.into_iter().next().expect("peer A permit");
    timeout(Duration::from_millis(1), async move {
        let _permit = timed_out_permit;
        pending::<()>().await;
    })
    .await
    .expect_err("stalled handler must time out");

    assert!(runtime.try_acquire_inbound_connection(peer_a, None).is_ok());
}

#[test]
fn mailbox_service_admission_caps_one_address_but_not_relayed_peers() {
    let mut limits = ProtocolLimits::mailbox_service();
    limits.max_inbound_connections_per_ip = Some(2);
    let runtime = ProtocolRuntime::new(limits);
    let office = Some("192.0.2.7".parse().unwrap());
    let peer = |marker: u8| SecretKey::from_bytes(&[marker; 32]).public();
    let first = runtime
        .try_acquire_inbound_connection(peer(71), office)
        .unwrap();
    let _second = runtime
        .try_acquire_inbound_connection(peer(72), office)
        .unwrap();
    assert_eq!(
        runtime
            .try_acquire_inbound_connection(peer(73), office)
            .unwrap_err(),
        ProtocolResourceError::IpConnectionLimit
    );
    assert!(
        runtime
            .try_acquire_inbound_connection(peer(73), None)
            .is_ok()
    );
    drop(first);
    assert!(
        runtime
            .try_acquire_inbound_connection(peer(73), office)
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

/// D7: a peer that does not serve an ALPN refuses it in the handshake
/// (`no_application_protocol`, 0x178); the dialer classifies that as
/// `PeerLacksProtocol`, apart from network errors, and answers a second dial
/// from memory without dialing.
#[tokio::test]
async fn dialer_classifies_and_remembers_a_peer_that_lacks_the_protocol() {
    let server = EndpointConfig::new(SecretKey::from_bytes(&[0xd7; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind server");
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::FriendRequest, HoldConnection)
        .expect("register handler")
        .spawn()
        .expect("spawn router");
    let server_id = router.endpoint().id();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[0xd8; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .expect("bind client");
    let lacking = HubProtocol::DeviceCatalog;
    assert!(!hub_net::peer_lacks_protocol(server_id, lacking.alpn()));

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
    assert!(hub_net::peer_lacks_protocol(server_id, lacking.alpn()));
    // Only that (peer, ALPN) pair: the protocol the peer serves still dials.
    assert!(!hub_net::peer_lacks_protocol(
        server_id,
        HubProtocol::FriendRequest.alpn()
    ));
    let served = HubDialer::new(HubProtocol::FriendRequest)
        .connect(&client, router.endpoint().addr())
        .await
        .expect("the served protocol connects");
    served.close(0u8.into(), b"test complete");
    drop(served);

    // With the server gone, a real dial could only time out or fail as a
    // network error; the remembered refusal answers at once.
    router.shutdown().await.expect("router shutdown");
    let remembered = timeout(
        Duration::from_secs(1),
        HubDialer::new(lacking).connect(&client, router.endpoint().addr()),
    )
    .await
    .expect("answered without dialing")
    .expect_err("still remembered");
    assert!(remembered.peer_lacks_protocol().is_some(), "{remembered:?}");

    // An inbound connection on that protocol proves the peer has it now.
    hub_net::note_peer_speaks_protocol(server_id, lacking.alpn());
    assert!(!hub_net::peer_lacks_protocol(server_id, lacking.alpn()));
    client.close().await;
}
