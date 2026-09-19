//! Tests for the scoped-protocol transport seam (S9): the same session-facing
//! `ScopedLink`/`ScopedDialer`/`ScopedListener` traits run over an in-memory
//! network with a paused clock, and once over real Iroh (`LocalOnly`).

use std::time::Duration;

use hub_core::{ids::IrohEndpointId, message::MessageType};
use hub_net::{
    EndpointConfig, EndpointMode, IrohScopedDialer, IrohScopedListener, MemoryNetwork,
    ScopedDialer, ScopedLinkError, ScopedListener, read_frame_generic, write_frame_generic,
};
use iroh::SecretKey;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TEST_ALPN: &[u8] = b"/hub/room-scoped/test";
const TEST_DEADLINE: Duration = Duration::from_secs(5);

/// Derives a valid Iroh endpoint identity from a byte seed, along with the
/// raw `hub-core` identity `MemoryNetwork` keys endpoints by.
fn endpoint_id_from_seed(seed: u8) -> (iroh::EndpointId, IrohEndpointId) {
    let secret = SecretKey::from_bytes(&[seed; 32]);
    let public = secret.public();
    let core_id = IrohEndpointId::from_bytes(*public.as_bytes());
    (public, core_id)
}

#[tokio::test]
async fn memory_link_round_trips_frames() {
    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(1);
    let (_client_public, client_id) = endpoint_id_from_seed(2);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");

    let (mut client_send, _client_recv) = client_link.open_bi().await.expect("open_bi");

    // The stream is not visible to the peer until the opener writes (see
    // `memory_stream_is_invisible_until_first_write`), so the write must
    // come before the acceptor's `accept_bi`.
    write_frame_generic(
        &mut client_send,
        MessageType::Receipt,
        b"scoped-hello",
        TEST_DEADLINE,
    )
    .await
    .expect("write frame");

    let (_server_send, mut server_recv) = server_link.accept_bi().await.expect("accept_bi");

    let frame = read_frame_generic(&mut server_recv, &[MessageType::Receipt], TEST_DEADLINE)
        .await
        .expect("read frame");
    assert_eq!(frame.body(), b"scoped-hello");
}

#[tokio::test]
async fn memory_link_exporter_secret_matches_both_ends_and_differs_per_link() {
    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(3);
    let (_client_public, client_id) = endpoint_id_from_seed(4);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_a, accept_a) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link_a = dial_a.expect("dial a succeeds");
    let server_link_a = accept_a.expect("accept a succeeds");

    let secret_a_client = client_link_a
        .export_secret(b"label", b"context")
        .expect("export secret on the dialer side of link a");
    let secret_a_server = server_link_a
        .export_secret(b"label", b"context")
        .expect("export secret on the acceptor side of link a");
    assert_eq!(
        secret_a_client, secret_a_server,
        "both ends of one link must derive the same secret"
    );

    let (dial_b, accept_b) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link_b = dial_b.expect("dial b succeeds");
    let _server_link_b = accept_b.expect("accept b succeeds");

    let secret_b_client = client_link_b
        .export_secret(b"label", b"context")
        .expect("export secret on the dialer side of link b");
    assert_ne!(
        secret_a_client, secret_b_client,
        "different links must never derive the same secret"
    );
}

#[tokio::test]
async fn memory_partition_fails_dial_and_closes_live_link() {
    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(5);
    let (_client_public, client_id) = endpoint_id_from_seed(6);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds before the partition");
    let server_link = accept_result.expect("accept succeeds before the partition");

    network.partition(client_id, server_id);

    let dial_after_partition = dialer
        .dial(iroh::EndpointAddr::new(server_public), TEST_ALPN)
        .await;
    assert!(matches!(
        dial_after_partition,
        Err(ScopedLinkError::Partitioned)
    ));

    let closed = tokio::time::timeout(TEST_DEADLINE, client_link.closed())
        .await
        .expect("the live link closes once partitioned");
    assert_eq!(closed.code, 1);

    let accept_after_partition = server_link.accept_bi().await;
    assert!(matches!(
        accept_after_partition,
        Err(ScopedLinkError::Closed { .. })
    ));
}

#[tokio::test]
async fn memory_heal_allows_new_dial() {
    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(7);
    let (_client_public, client_id) = endpoint_id_from_seed(8);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    network.partition(client_id, server_id);
    let blocked = dialer
        .dial(iroh::EndpointAddr::new(server_public), TEST_ALPN)
        .await;
    assert!(matches!(blocked, Err(ScopedLinkError::Partitioned)));

    network.heal(client_id, server_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    dial_result.expect("dial succeeds again once healed");
    accept_result.expect("accept succeeds again once healed");
}

#[tokio::test]
async fn memory_close_code_propagates() {
    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(9);
    let (_client_public, client_id) = endpoint_id_from_seed(10);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");

    client_link.close(42, b"bye");

    let closed = tokio::time::timeout(TEST_DEADLINE, server_link.closed())
        .await
        .expect("the peer observes the close before the test deadline");
    assert_eq!(closed.code, 42);
    assert_eq!(closed.reason.as_slice(), b"bye");
}

#[tokio::test(start_paused = true)]
async fn paused_clock_deadline_fires_without_wall_time() {
    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(11);
    let (_client_public, client_id) = endpoint_id_from_seed(12);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");

    let (mut send, _client_recv) = client_link.open_bi().await.expect("open_bi");
    // One byte reveals the stream to the peer (see
    // `memory_stream_is_invisible_until_first_write`), letting `accept_bi`
    // resolve; once that byte is read back out, nothing else is ever
    // written, so the read below can only resolve through its own deadline
    // elapsing, never through data arriving.
    send.write_all(&[0]).await.expect("reveal write");
    let (_accepted_send, mut recv) = server_link.accept_bi().await.expect("accept_bi");
    recv.read_exact(&mut [0_u8; 1])
        .await
        .expect("read the revealing byte");

    let wall_clock_start = std::time::Instant::now();
    let mut byte = [0_u8; 1];
    let result = tokio::time::timeout(Duration::from_secs(3600), recv.read_exact(&mut byte)).await;

    assert!(result.is_err(), "the read must never complete");
    assert!(
        wall_clock_start.elapsed() < Duration::from_secs(5),
        "a paused clock must advance the deadline without sleeping in wall time"
    );
}

#[tokio::test(start_paused = true)]
async fn memory_stream_is_invisible_until_first_write() {
    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(13);
    let (_client_public, client_id) = endpoint_id_from_seed(14);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");

    let (mut client_send, _client_recv) = client_link.open_bi().await.expect("open_bi");

    // Nothing has been written yet, so the peer's accept queue must stay
    // empty: `accept_bi` can only resolve through its own deadline, the
    // same way real Iroh never learns of a stream before a STREAM frame
    // for it arrives.
    let wall_clock_start = std::time::Instant::now();
    let before_write =
        tokio::time::timeout(Duration::from_secs(3600), server_link.accept_bi()).await;
    assert!(
        before_write.is_err(),
        "accept_bi must not see the stream before the opener writes"
    );
    assert!(
        wall_clock_start.elapsed() < Duration::from_secs(5),
        "a paused clock must advance the deadline without sleeping in wall time"
    );

    write_frame_generic(
        &mut client_send,
        MessageType::Receipt,
        b"now-visible",
        TEST_DEADLINE,
    )
    .await
    .expect("write frame");

    let (_server_send, mut server_recv) =
        tokio::time::timeout(TEST_DEADLINE, server_link.accept_bi())
            .await
            .expect("accept_bi resolves promptly once the opener has written")
            .expect("accept_bi");

    let frame = read_frame_generic(&mut server_recv, &[MessageType::Receipt], TEST_DEADLINE)
        .await
        .expect("read frame");
    assert_eq!(frame.body(), b"now-visible");
}

/// Bounds one `.await` so a regression in the transport seam fails the test
/// promptly instead of hanging until the outer test-runner kill bound.
async fn with_timeout<F>(future: F) -> F::Output
where
    F: std::future::Future,
{
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("operation must not hang past the test's timeout bound")
}

#[tokio::test]
async fn iroh_link_round_trips_frames_local_only() {
    let server_endpoint = with_timeout(
        EndpointConfig::new(SecretKey::from_bytes(&[61; 32]), EndpointMode::LocalOnly).bind(),
    )
    .await
    .expect("bind server");
    let server_addr = server_endpoint.addr();
    let listener = IrohScopedListener::bind(server_endpoint, TEST_ALPN);

    let client_endpoint = with_timeout(
        EndpointConfig::new(SecretKey::from_bytes(&[62; 32]), EndpointMode::LocalOnly).bind(),
    )
    .await
    .expect("bind client");
    let dialer = IrohScopedDialer::new(client_endpoint.clone());

    let (dial_result, accept_result) = with_timeout(async {
        tokio::join!(dialer.dial(server_addr, TEST_ALPN), listener.accept())
    })
    .await;
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");

    let (mut client_send, _client_recv) =
        with_timeout(client_link.open_bi()).await.expect("open_bi");

    // A bidirectional stream only becomes visible to the peer once the
    // opener sends on it: `open_bi` only reserves a local stream id
    // (`noq::connection::poll_open` allocates it from the local stream
    // budget with no network I/O) and puts nothing on the wire by itself.
    // Calling the peer's `accept_bi` before this write would wait forever
    // for a stream it never learns about.
    with_timeout(write_frame_generic(
        &mut client_send,
        MessageType::Receipt,
        b"local-only-hello",
        TEST_DEADLINE,
    ))
    .await
    .expect("write frame");

    let (_server_send, mut server_recv) = with_timeout(server_link.accept_bi())
        .await
        .expect("accept_bi");

    let frame = with_timeout(read_frame_generic(
        &mut server_recv,
        &[MessageType::Receipt],
        TEST_DEADLINE,
    ))
    .await
    .expect("read frame");
    assert_eq!(frame.body(), b"local-only-hello");

    client_link.close(0, b"test complete");
    with_timeout(client_endpoint.close()).await;
}
