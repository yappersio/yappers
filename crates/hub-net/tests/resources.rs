use std::{future::pending, time::Duration};

use hub_net::{
    EndpointConfig, EndpointMode, HubConnectError, HubConnection, HubDialer, HubProtocol,
    HubProtocolHandler, HubRouterBuilder, HubStreamError, ProtocolLimits, ProtocolResourceError,
    ProtocolRuntime,
};
use iroh::{SecretKey, protocol::AcceptError};
use tokio::time::timeout;

#[derive(Debug)]
struct HoldConnection;

impl HubProtocolHandler for HoldConnection {
    async fn accept(&self, _connection: HubConnection) -> Result<(), AcceptError> {
        pending().await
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

    // TH-32: a connection holds its own share of streams; another
    // connection's are its own.
    let connection = runtime.connection_streams();
    let streams: Vec<_> = (0..limits.streams_per_connection())
        .map(|_| {
            runtime
                .try_acquire_stream(&connection)
                .expect("stream permit")
        })
        .collect();
    assert_eq!(
        runtime.try_acquire_stream(&connection).unwrap_err(),
        ProtocolResourceError::StreamLimit
    );
    let other = runtime.connection_streams();
    assert!(runtime.try_acquire_stream(&other).is_ok());
    drop(streams);
    assert!(runtime.try_acquire_stream(&connection).is_ok());

    // The protocol's total still bounds all its connections together.
    let held: Vec<_> = (0..limits.max_streams)
        .map(|_| {
            runtime
                .try_acquire_stream(&runtime.connection_streams())
                .expect("a place in the total")
        })
        .collect();
    assert_eq!(
        runtime
            .try_acquire_stream(&runtime.connection_streams())
            .unwrap_err(),
        ProtocolResourceError::StreamLimit
    );
    drop(held);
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

/// TH-32: a stream whose first byte is [`HOLD`] is held until the test ends;
/// one whose first byte is [`SERVE`] is answered with [`SERVED`]. Every
/// stream of a connection is taken, as a peer opening several would have it.
#[derive(Debug)]
struct HoldOrServe {
    held: tokio::sync::mpsc::UnboundedSender<()>,
}

const HOLD: u8 = 1;
const SERVE: u8 = 2;
const SERVED: u8 = 3;

impl HubProtocolHandler for HoldOrServe {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        loop {
            let mut stream = match connection.accept_bi().await {
                Ok(stream) => stream,
                Err(HubStreamError::Resource(_)) => continue,
                Err(_) => return Ok(()),
            };
            let held = self.held.clone();
            tokio::spawn(async move {
                let mut first = [0_u8; 1];
                if stream.recv_mut().read_exact(&mut first).await.is_err() {
                    return;
                }
                if first[0] == HOLD {
                    let _ = held.send(());
                    pending::<()>().await;
                }
                let _ = stream.send_mut().write_all(&[SERVED]).await;
                let _ = stream.send_mut().finish();
                let _ = timeout(Duration::from_secs(5), stream.send_mut().stopped()).await;
            });
        }
    }
}

/// TH-32: one peer holding every stream its connection may open on a
/// protocol -- a single stream on most -- leaves another peer's stream on
/// that protocol served. Restore-rendezvous admits one connection per
/// source address by design (TH-16), so two local peers cannot both reach
/// it and it is left out.
#[tokio::test]
async fn one_peer_holding_its_streams_never_blocks_another_peers_stream() {
    for (index, protocol) in [
        HubProtocol::FriendRequest,
        HubProtocol::DeviceCatalog,
        HubProtocol::PeerGovernance,
        HubProtocol::ManifestRefresh,
        HubProtocol::AccountRecoveryPaged,
        HubProtocol::ProfilePhoto,
        HubProtocol::AccountBackup,
        HubProtocol::DmHistory,
        HubProtocol::FriendPacket,
        HubProtocol::DeviceSync,
        HubProtocol::Pairing,
        HubProtocol::Mailbox,
        HubProtocol::FriendRecovery,
    ]
    .into_iter()
    .enumerate()
    {
        let marker = 0x80 + 3 * u8::try_from(index).expect("few protocols");
        let server = EndpointConfig::new(
            SecretKey::from_bytes(&[marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .expect("bind server");
        let (held_sender, mut held) = tokio::sync::mpsc::unbounded_channel();
        // The unknown holder must leave stream capacity for this known peer,
        // including protocols that admit only one stranger connection.
        let known = hub_net::KnownPeerEndpoints::default();
        known.replace(
            hub_net::KnownPeerGroup::Account,
            [SecretKey::from_bytes(&[marker + 2; 32]).public()],
        );
        let router = HubRouterBuilder::new(server)
            .with_known_peers(known)
            .accept_handler(protocol, HoldOrServe { held: held_sender })
            .expect("register handler")
            .spawn()
            .expect("spawn router");
        let holder = EndpointConfig::new(
            SecretKey::from_bytes(&[marker + 1; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .expect("bind holder");
        let holding = holder
            .connect(router.endpoint().addr(), protocol.alpn())
            .await
            .expect("connect holder");
        let mut kept = Vec::new();
        for _ in 0..ProtocolLimits::for_protocol(protocol).max_bi_streams {
            let (mut send, recv) = holding.open_bi().await.expect("open a held stream");
            send.write_all(&[HOLD]).await.expect("ask to be held");
            timeout(Duration::from_secs(5), held.recv())
                .await
                .unwrap_or_else(|_| panic!("{protocol:?}: the stream is held"))
                .expect("handler alive");
            kept.push((send, recv));
        }

        let other = EndpointConfig::new(
            SecretKey::from_bytes(&[marker + 2; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .expect("bind other peer");
        let asking = other
            .connect(router.endpoint().addr(), protocol.alpn())
            .await
            .expect("connect other peer");
        let (mut send, mut recv) = asking.open_bi().await.expect("open the other stream");
        send.write_all(&[SERVE]).await.expect("ask to be served");
        send.finish().expect("finish the request");
        let answer = timeout(Duration::from_secs(5), recv.read_to_end(1))
            .await
            .unwrap_or_else(|_| panic!("{protocol:?}: the other peer is answered in time"));
        assert_eq!(
            answer
                .unwrap_or_else(|error| panic!("{protocol:?}: the other peer is served: {error}")),
            vec![SERVED],
            "{protocol:?}"
        );

        drop(kept);
        holding.close(0u8.into(), b"test complete");
        asking.close(0u8.into(), b"test complete");
        holder.close().await;
        other.close().await;
        router.shutdown().await.expect("router shutdown");
    }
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
