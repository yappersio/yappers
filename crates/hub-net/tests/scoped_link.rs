//! Tests for the scoped-protocol transport seam (S9): the same session-facing
//! `ScopedLink`/`ScopedDialer`/`ScopedListener` traits run over an in-memory
//! network with a paused clock, and once over real Iroh (`LocalOnly`).

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_core::{ids::IrohEndpointId, message::MessageType};
use hub_net::{
    EndpointConfig, EndpointMode, HubTransportPath, IrohScopedAcceptHandler, IrohScopedDialer,
    IrohScopedListener, MemoryNetwork, ScopedDialer, ScopedLinkError, ScopedListener,
    read_frame_generic,
    scoped_link::{MemoryStreamWrite, MemoryWriteTap, ScopedLinkTransport},
    write_frame_generic,
};
use iroh::SecretKey;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TEST_ALPN: &[u8] = b"/hub/room-scoped/test";
const TEST_DEADLINE: Duration = Duration::from_secs(5);

#[tokio::test]
async fn iroh_scoped_handler_closes_live_transport_when_consumer_is_dropped() {
    let server_endpoint = with_timeout(
        EndpointConfig::new(SecretKey::from_bytes(&[73; 32]), EndpointMode::LocalOnly).bind(),
    )
    .await
    .unwrap();
    let server_addr = server_endpoint.addr();
    let (handler, mut inbound) = IrohScopedAcceptHandler::channel();
    let router = iroh::protocol::Router::builder(server_endpoint)
        .accept(TEST_ALPN, handler)
        .spawn();
    let client_endpoint = with_timeout(
        EndpointConfig::new(SecretKey::from_bytes(&[74; 32]), EndpointMode::LocalOnly).bind(),
    )
    .await
    .unwrap();
    let dialer = IrohScopedDialer::new(client_endpoint.clone());
    let client = with_timeout(dialer.dial(server_addr, TEST_ALPN))
        .await
        .unwrap();
    let server = with_timeout(inbound.recv()).await.unwrap();
    drop(inbound);
    let closed = with_timeout(client.closed()).await;
    assert_eq!(
        closed.code,
        u32::from(hub_core::room_scoped_session::RoomScopedCloseCode::BUSY.code())
    );
    with_timeout(server.closed()).await;
    with_timeout(router.shutdown()).await.unwrap();
    with_timeout(client_endpoint.close()).await;
}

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

/// ADR 0055 plan slice S26: with an explicit window
/// (`MemoryNetwork::with_stream_window`), a writer that gets more than the
/// window ahead of its reader must genuinely block, and must resume making
/// progress the moment the reader starts draining -- never stay stuck once
/// bytes are actually available to unblock it. This is the primitive
/// `scoped_room::sync_tests`'s own S26 reproduction tests rely on to turn
/// the sync loop's echo-and-a-stalled-reader deadlock into a deterministic
/// failure instead of one that only shows up against a real socket half
/// the time.
#[tokio::test(start_paused = true)]
async fn memory_stream_window_blocks_writer_until_reader_drains() {
    const WINDOW_BYTES: usize = 4096;
    const PAYLOAD_BYTES: usize = WINDOW_BYTES * 3;

    let network = MemoryNetwork::with_stream_window(WINDOW_BYTES);
    let (server_public, server_id) = endpoint_id_from_seed(15);
    let (_client_public, client_id) = endpoint_id_from_seed(16);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");

    let (mut send, _client_recv) = client_link.open_bi().await.expect("open_bi");
    let mut write_task = tokio::spawn(async move { send.write_all(&[7_u8; PAYLOAD_BYTES]).await });

    let (_server_send, mut recv) = server_link.accept_bi().await.expect("accept_bi");

    // Nothing has read anything yet, so the writer can get at most
    // `WINDOW_BYTES` ahead: the remaining `2 * WINDOW_BYTES` must stay
    // genuinely pending. A generous virtual deadline against real wall
    // time proves this is a real notification-based wait, never a
    // sleep-poll -- see `paused_clock_deadline_fires_without_wall_time`'s
    // own use of exactly this proof.
    let wall_clock_start = std::time::Instant::now();
    let still_blocked = tokio::time::timeout(Duration::from_secs(3600), &mut write_task).await;
    assert!(
        still_blocked.is_err(),
        "the writer must still be blocked on the window with nothing read yet"
    );
    assert!(
        wall_clock_start.elapsed() < Duration::from_secs(5),
        "a paused clock must advance the deadline without sleeping in wall time"
    );

    // Draining the whole payload lets the writer make incremental progress
    // exactly as fast as it is read -- this proves resumption, not merely
    // that blocking occurred in the first place.
    let mut received = vec![0_u8; PAYLOAD_BYTES];
    tokio::time::timeout(Duration::from_secs(30), recv.read_exact(&mut received))
        .await
        .expect("the read must not hang once it starts draining the writer's backlog")
        .expect("read the full payload");
    assert_eq!(received, vec![7_u8; PAYLOAD_BYTES]);

    tokio::time::timeout(TEST_DEADLINE, write_task)
        .await
        .expect("the writer must finish promptly once the reader has drained everything")
        .expect("the writer task did not panic")
        .expect("the write itself must not error");
}

/// ADR 0055 plan slice S26: [`MemoryNetwork::new`] (no configured window)
/// must keep behaving exactly as it did before this slice -- a write of
/// any realistic size completes without the sender ever blocking on its
/// peer reading, even when nothing ever does. Every test written before
/// this slice depends on that; only [`MemoryNetwork::with_stream_window`]
/// opts in to a bound.
#[tokio::test(start_paused = true)]
async fn memory_stream_default_window_is_effectively_unbounded() {
    // Far bigger than this seam's own old fixed 64 KiB duplex buffer, and
    // far bigger than any real scoped-protocol frame
    // (`hub_core::limits::ROOM_SCOPED_SESSION_FRAME_BYTES`).
    const PAYLOAD_BYTES: usize = 8 * 1024 * 1024;

    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(17);
    let (_client_public, client_id) = endpoint_id_from_seed(18);
    // Registered so the dial below has somewhere to resolve to, but never
    // accepted: this test's whole point is that the writer needs no reader
    // at all, on the default window.
    let _listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let client_link = dialer
        .dial(iroh::EndpointAddr::new(server_public), TEST_ALPN)
        .await
        .expect("dial succeeds");
    let (mut send, _client_recv) = client_link.open_bi().await.expect("open_bi");

    let wall_clock_start = std::time::Instant::now();
    tokio::time::timeout(TEST_DEADLINE, send.write_all(&vec![9_u8; PAYLOAD_BYTES]))
        .await
        .expect("an unbounded write must complete even though nothing ever reads it")
        .expect("write succeeds");
    assert!(
        wall_clock_start.elapsed() < Duration::from_secs(5),
        "the default window must never make a write wait at all"
    );
}

/// ADR 0055 plan slice M11g: with a link delay
/// (`MemoryNetwork::with_link_delay`), a write returns at once, but its
/// bytes reach the reader exactly the delay later, in order, in both
/// directions, and a finish reaches it the same way -- on a paused clock,
/// without spending the delay in wall time.
#[tokio::test(start_paused = true)]
async fn memory_link_delay_holds_every_write_back_by_the_delay() {
    const DELAY: Duration = Duration::from_millis(50);

    let network = MemoryNetwork::new().with_link_delay(DELAY);
    let (server_public, server_id) = endpoint_id_from_seed(19);
    let (_client_public, client_id) = endpoint_id_from_seed(20);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");

    let wall_clock_start = std::time::Instant::now();
    let (mut client_send, mut client_recv) = client_link.open_bi().await.expect("open_bi");
    let sent_at = tokio::time::Instant::now();
    client_send.write_all(b"ping").await.expect("write ping");
    client_send.write_all(b"-2").await.expect("write the rest");
    assert_eq!(
        tokio::time::Instant::now(),
        sent_at,
        "a delayed write must still return at once"
    );

    let (mut server_send, mut server_recv) = server_link.accept_bi().await.expect("accept_bi");
    let mut received = [0_u8; 6];
    server_recv
        .read_exact(&mut received)
        .await
        .expect("read ping");
    assert_eq!(&received, b"ping-2");
    assert_eq!(
        sent_at.elapsed(),
        DELAY,
        "the bytes arrive exactly the delay later"
    );

    let replied_at = tokio::time::Instant::now();
    server_send.write_all(b"pong").await.expect("write pong");
    server_send.shutdown().await.expect("finish the reply");
    let mut reply = Vec::new();
    client_recv
        .read_to_end(&mut reply)
        .await
        .expect("read the reply to its finish");
    assert_eq!(reply, b"pong");
    assert_eq!(
        replied_at.elapsed(),
        DELAY,
        "the reply and its finish arrive exactly the delay later"
    );
    assert!(
        wall_clock_start.elapsed() < Duration::from_secs(5),
        "a paused clock must advance the delay without sleeping in wall time"
    );
}

/// ADR 0055 plan slice M11g: a write tap (`MemoryNetwork::with_write_tap`)
/// sees every write on either end of a stream, with its writer and its
/// stream's index on the link, and the bytes in the order they were written.
#[tokio::test(start_paused = true)]
async fn memory_write_tap_sees_every_write_with_its_writer_and_stream() {
    type Seen = Vec<(IrohEndpointId, u64, Vec<u8>)>;
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let tap_seen = Arc::clone(&seen);
    let tap: MemoryWriteTap = Arc::new(move |write: MemoryStreamWrite<'_>| {
        tap_seen
            .lock()
            .expect("tap lock")
            .push((write.writer, write.stream, write.bytes.to_vec()));
    });
    let network = MemoryNetwork::new().with_write_tap(tap);
    let (server_public, server_id) = endpoint_id_from_seed(21);
    let (_client_public, client_id) = endpoint_id_from_seed(22);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(iroh::EndpointAddr::new(server_public), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");

    let (mut first_send, _first_recv) = client_link.open_bi().await.expect("open the first");
    first_send.write_all(b"one").await.expect("write one");
    let (mut second_send, _second_recv) = client_link.open_bi().await.expect("open the second");
    second_send.write_all(b"two").await.expect("write two");
    let (_accepted_first_send, _accepted_first_recv) =
        server_link.accept_bi().await.expect("accept the first");
    let (mut accepted_second_send, _accepted_second_recv) =
        server_link.accept_bi().await.expect("accept the second");
    accepted_second_send
        .write_all(b"back")
        .await
        .expect("write back");

    let seen = seen.lock().expect("tap lock").clone();
    assert_eq!(
        seen,
        vec![
            (client_id, 0, b"one".to_vec()),
            (client_id, 1, b"two".to_vec()),
            (server_id, 1, b"back".to_vec()),
        ]
    );
}

/// Plan slice S44b: a memory link reports what the test set for its pair, at
/// both ends, from the moment it is set; a pair nobody set reports nothing.
#[tokio::test]
async fn memory_link_reports_the_transport_its_test_sets() {
    let network = MemoryNetwork::new();
    let (server_public, server_id) = endpoint_id_from_seed(1);
    let (_client_public, client_id) = endpoint_id_from_seed(2);
    let (_other_public, other_id) = endpoint_id_from_seed(3);
    let listener = network.listen(server_id, TEST_ALPN);
    let dialer = network.dialer(client_id);
    let server_addr = iroh::EndpointAddr::new(server_public);

    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(server_addr.clone(), TEST_ALPN),
        listener.accept()
    );
    let client_link = dial_result.expect("dial succeeds");
    let server_link = accept_result.expect("accept succeeds");
    assert_eq!(client_link.transport(), None);
    assert_eq!(server_link.transport(), None);

    // An open link follows the setting at both ends.
    let relayed = ScopedLinkTransport {
        path: HubTransportPath::Relay,
        rtt_ms: Some(80),
    };
    network.set_transport(server_id, client_id, relayed);
    assert_eq!(client_link.transport(), Some(relayed));
    assert_eq!(server_link.transport(), Some(relayed));

    // Setting the pair again, in either order, moves it and every later link.
    let direct = ScopedLinkTransport {
        path: HubTransportPath::Direct,
        rtt_ms: Some(3),
    };
    network.set_transport(client_id, server_id, direct);
    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(server_addr.clone(), TEST_ALPN),
        listener.accept()
    );
    let later_link = dial_result.expect("dial succeeds");
    accept_result.expect("accept succeeds");
    assert_eq!(later_link.transport(), Some(direct));
    assert_eq!(client_link.transport(), Some(direct));

    // Another pair's link reports nothing.
    let other_dialer = network.dialer(other_id);
    let (dial_result, accept_result) = tokio::join!(
        other_dialer.dial(server_addr.clone(), TEST_ALPN),
        listener.accept()
    );
    assert_eq!(dial_result.expect("dial succeeds").transport(), None);
    assert_eq!(accept_result.expect("accept succeeds").transport(), None);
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

    // Plan slice S44b: loopback is a direct path with an RTT estimate.
    let transport = client_link.transport().expect("transport");
    assert_eq!(transport.path, HubTransportPath::Direct);
    assert!(transport.rtt_ms.is_some());

    client_link.close(0, b"test complete");
    with_timeout(client_endpoint.close()).await;
}
