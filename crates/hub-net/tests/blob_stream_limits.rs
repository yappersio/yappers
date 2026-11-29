//! P6-S3: an admitted blob stream has no time limit; it ends early only when
//! its peer stops taking it (the write stall) or takes it too slowly (the
//! minimum rate), and the provider's own pacing never counts against the peer.
//! A blob connection buffers at most 256 KiB unread once accepted.
//!
//! The limits are shortened through `BlobProtocol::with_stream_limits`, so
//! these targets need `--features test-support`.

use std::time::Duration;

use hub_core::ids::ContentId;
use hub_net::{
    BlobProtocol, BlobStreamLimits, EndpointConfig, EndpointMode, FilesystemBlobStore,
    HubRouterBuilder, MAX_CONCURRENT_BLOB_STREAMS, StoredCiphertextBlob,
};
use iroh::{
    SecretKey,
    endpoint::{Connection, ReadError, RecvStream, VarInt},
};
use iroh_blobs::{
    protocol::{ERR_LIMIT, GetRequest, PushRequest, Request},
    provider::events::{
        ConnectMode, EventMask, EventSender, ProviderMessage, RequestMode, ThrottleMode,
    },
};
use tokio::time::Instant;

const TEST_TIMEOUT: Duration = Duration::from_secs(30);
const MIB: usize = 1024 * 1024;

/// A provider serving one blob under `limits`, and a reader endpoint.
struct Fixture {
    _root: tempfile::TempDir,
    store: FilesystemBlobStore,
    protocol: BlobProtocol,
    router: iroh::protocol::Router,
    reader: iroh::Endpoint,
    stored: StoredCiphertextBlob,
    observer: tokio::task::JoinHandle<()>,
}

impl Fixture {
    /// `throttle_delay` holds every 16 KiB chunk group back on the provider.
    async fn start(
        key: u8,
        blob_bytes: usize,
        limits: BlobStreamLimits,
        throttle_delay: Duration,
    ) -> Self {
        let root = tempfile::Builder::new()
            .prefix("hub-blob-limits-")
            .tempdir()
            .unwrap();
        let source = root.path().join("ciphertext");
        std::fs::write(&source, vec![0x5c; blob_bytes]).unwrap();
        let store = FilesystemBlobStore::load(root.path().join("provider"))
            .await
            .unwrap();
        let stored = store
            .import_pinned_ciphertext(&source, ContentId::from_bytes([key; 32]))
            .await
            .unwrap();
        let provider =
            EndpointConfig::new(SecretKey::from_bytes(&[key; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let reader = EndpointConfig::new(
            SecretKey::from_bytes(&[key.wrapping_add(1); 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let mask = EventMask {
            connected: ConnectMode::Intercept,
            get: RequestMode::Intercept,
            // Push requests are disabled by default; this fixture holds them open.
            push: RequestMode::Intercept,
            throttle: ThrottleMode::Intercept,
            ..EventMask::DEFAULT
        };
        let (events, mut messages) = EventSender::channel(64, mask);
        let observer = tokio::spawn(async move {
            // Push requests are held unanswered: their data is never read.
            let mut held_pushes = Vec::new();
            while let Some(event) = messages.recv().await {
                match event {
                    ProviderMessage::ClientConnected(message) => {
                        let _ = message.tx.send(Ok(())).await;
                    }
                    ProviderMessage::GetRequestReceived(message) => {
                        let _ = message.tx.send(Ok(())).await;
                    }
                    ProviderMessage::Throttle(message) => {
                        if throttle_delay.is_zero() {
                            let _ = message.tx.send(Ok(())).await;
                        } else {
                            tokio::spawn(async move {
                                tokio::time::sleep(throttle_delay).await;
                                let _ = message.tx.send(Ok(())).await;
                            });
                        }
                    }
                    ProviderMessage::PushRequestReceived(message) => held_pushes.push(message),
                    _ => {}
                }
            }
        });
        let protocol = store
            .protocol_with_events(events)
            .with_stream_limits(limits);
        let router = HubRouterBuilder::new(provider)
            .accept_blob_protocol(protocol.clone())
            .unwrap()
            .spawn()
            .unwrap();
        Self {
            _root: root,
            store,
            protocol,
            router,
            reader,
            stored,
            observer,
        }
    }

    async fn connect(&self, endpoint: &iroh::Endpoint) -> Connection {
        endpoint
            .connect(self.router.endpoint().addr(), iroh_blobs::ALPN)
            .await
            .unwrap()
    }

    /// Opens a whole-blob GET on `connection` and returns its response stream.
    async fn get(&self, connection: &Connection) -> RecvStream {
        let hash = iroh_blobs::Hash::from_bytes(*self.stored.hash.as_bytes());
        let request = postcard::to_stdvec(&Request::Get(GetRequest::blob(hash))).unwrap();
        let (mut send, recv) = connection.open_bi().await.unwrap();
        send.write_all(&request).await.unwrap();
        send.finish().unwrap();
        recv
    }

    async fn wait_for_free_slots(&self, free: usize) {
        tokio::time::timeout(TEST_TIMEOUT, async {
            while self.protocol.available_transfer_slots() != free {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "expected {free} free transfer slots, have {}",
                self.protocol.available_transfer_slots()
            )
        });
    }

    async fn shutdown(self) {
        self.router.shutdown().await.unwrap();
        self.reader.close().await;
        self.store.shutdown().await.unwrap();
        self.observer.abort();
        let _ = self.observer.await;
    }
}

/// Reads `recv` at about `bytes_per_second` (0: as fast as it comes) until it
/// ends: the bytes read, or how it was cut.
async fn read_paced(recv: &mut RecvStream, bytes_per_second: usize) -> Result<usize, ReadError> {
    const STEP: usize = 16 * 1024;
    let started = Instant::now();
    let mut total = 0;
    let mut buffer = vec![0; STEP];
    loop {
        if bytes_per_second > 0 {
            let due = started + Duration::from_secs_f64(total as f64 / bytes_per_second as f64);
            tokio::time::sleep_until(due).await;
        }
        match recv.read(&mut buffer).await? {
            Some(read) => total += read,
            None => return Ok(total),
        }
    }
}

/// The response size of a whole-blob GET: size header, outboard and data.
fn whole_response_floor(fixture: &Fixture) -> usize {
    usize::try_from(fixture.stored.ciphertext_size).unwrap()
}

fn limits(
    write_stall: Duration,
    rate_window: Duration,
    min_rate_bytes_per_second: u64,
) -> BlobStreamLimits {
    BlobStreamLimits {
        write_stall,
        rate_window,
        min_window_bytes: min_rate_bytes_per_second * rate_window.as_millis() as u64 / 1_000,
        failed_windows: 3,
        ..BlobStreamLimits::DEFAULT
    }
}

#[tokio::test]
async fn a_reader_that_stops_reading_is_reset_after_the_stall_limit_and_frees_its_slot() {
    let stall = Duration::from_secs(1);
    let fixture = Fixture::start(
        0x31,
        8 * MIB,
        limits(stall, Duration::from_secs(600), 1),
        Duration::ZERO,
    )
    .await;
    let connection = fixture.connect(&fixture.reader).await;
    let mut recv = fixture.get(&connection).await;
    fixture
        .wait_for_free_slots(MAX_CONCURRENT_BLOB_STREAMS - 1)
        .await;
    let admitted = Instant::now();
    // Nobody reads: the provider's write waits on the full stream window.
    fixture
        .wait_for_free_slots(MAX_CONCURRENT_BLOB_STREAMS)
        .await;
    assert!(
        admitted.elapsed() >= stall - Duration::from_millis(100),
        "the stream was cut before the stall limit"
    );
    let cut = tokio::time::timeout(TEST_TIMEOUT, read_paced(&mut recv, 0))
        .await
        .unwrap();
    assert_eq!(
        cut.unwrap_err(),
        ReadError::Reset(ERR_LIMIT),
        "a stalled reader is reset with ERR_LIMIT"
    );
    connection.close(0u8.into(), b"done");
    fixture.shutdown().await;
}

#[tokio::test]
async fn a_trickle_reader_under_the_minimum_rate_is_reset_after_three_windows() {
    let window = Duration::from_secs(1);
    let fixture = Fixture::start(
        0x33,
        32 * MIB,
        limits(Duration::from_secs(600), window, 2 * MIB as u64),
        Duration::ZERO,
    )
    .await;
    let connection = fixture.connect(&fixture.reader).await;
    let mut recv = fixture.get(&connection).await;
    let started = Instant::now();
    let cut = tokio::time::timeout(TEST_TIMEOUT, read_paced(&mut recv, 512 * 1024))
        .await
        .expect("a trickle under the minimum rate must be cut");
    assert_eq!(cut.unwrap_err(), ReadError::Reset(ERR_LIMIT));
    assert!(
        started.elapsed() >= window * 3,
        "cut after {:?}, before three windows",
        started.elapsed()
    );
    fixture
        .wait_for_free_slots(MAX_CONCURRENT_BLOB_STREAMS)
        .await;
    connection.close(0u8.into(), b"done");
    fixture.shutdown().await;
}

/// Every limit is shortened to a second, so a transfer of more than five
/// seconds outlasts the stall limit and several rate windows over and over:
/// nothing bounds a transfer that keeps moving, as the old 15 min cap did.
#[tokio::test]
async fn a_reader_above_the_minimum_rate_completes_however_long_it_takes() {
    let window = Duration::from_secs(1);
    let fixture = Fixture::start(
        0x35,
        6 * MIB,
        limits(window, window, 512 * 1024),
        Duration::ZERO,
    )
    .await;
    let connection = fixture.connect(&fixture.reader).await;
    let mut recv = fixture.get(&connection).await;
    let started = Instant::now();
    let read = tokio::time::timeout(TEST_TIMEOUT, read_paced(&mut recv, MIB))
        .await
        .unwrap()
        .expect("a reader above the minimum rate is never cut");
    assert!(read >= whole_response_floor(&fixture));
    assert!(
        started.elapsed() >= window * 4,
        "the transfer should outlast several windows, took {:?}",
        started.elapsed()
    );
    connection.close(0u8.into(), b"done");
    fixture.shutdown().await;
}

#[tokio::test]
async fn a_transfer_the_provider_paces_itself_is_not_reset() {
    let window = Duration::from_secs(1);
    // 64 chunk groups held 50 ms each: about 3.2 s at 320 KiB/s, far under
    // the minimum rate, but the provider is the one holding it back.
    let fixture = Fixture::start(
        0x37,
        MIB,
        limits(window, window, 4 * MIB as u64),
        Duration::from_millis(50),
    )
    .await;
    let connection = fixture.connect(&fixture.reader).await;
    let mut recv = fixture.get(&connection).await;
    let started = Instant::now();
    let read = tokio::time::timeout(TEST_TIMEOUT, read_paced(&mut recv, 0))
        .await
        .unwrap()
        .expect("provider pacing never counts against the reader");
    assert!(read >= whole_response_floor(&fixture));
    assert!(started.elapsed() >= window * 3);
    connection.close(0u8.into(), b"done");
    fixture.shutdown().await;
}

#[tokio::test]
async fn serving_on_a_relayed_path_is_paced_and_never_reset_for_it() {
    let window = Duration::from_secs(1);
    let fixture = Fixture::start(
        0x39,
        MIB,
        BlobStreamLimits {
            relayed_bytes_per_second: 256 * 1024,
            relayed_burst_bytes: 16 * 1024,
            assume_relayed: true,
            ..limits(window, window, 4 * MIB as u64)
        },
        Duration::ZERO,
    )
    .await;
    let connection = fixture.connect(&fixture.reader).await;
    let mut recv = fixture.get(&connection).await;
    let started = Instant::now();
    let read = tokio::time::timeout(TEST_TIMEOUT, read_paced(&mut recv, 0))
        .await
        .unwrap()
        .expect("relay pacing never counts against the reader");
    assert!(read >= whole_response_floor(&fixture));
    assert!(
        started.elapsed() >= Duration::from_millis(3_500),
        "1 MiB at 256 KiB/s took only {:?}",
        started.elapsed()
    );
    connection.close(0u8.into(), b"done");
    fixture.shutdown().await;
}

#[tokio::test]
async fn eight_stalled_streams_from_one_connection_leave_room_for_another_source() {
    let fixture = Fixture::start(
        0x3b,
        8 * MIB,
        limits(Duration::from_secs(600), Duration::from_secs(600), 1),
        Duration::ZERO,
    )
    .await;
    let holder = EndpointConfig::new(SecretKey::from_bytes(&[0x3d; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let held = fixture.connect(&holder).await;
    let mut stalled = Vec::new();
    for opened in 1..=8 {
        // One at a time, so each is admitted before the next is pre-auth.
        stalled.push(fixture.get(&held).await);
        fixture
            .wait_for_free_slots(MAX_CONCURRENT_BLOB_STREAMS - opened)
            .await;
    }
    let connection = fixture.connect(&fixture.reader).await;
    let mut recv = fixture.get(&connection).await;
    let read = tokio::time::timeout(TEST_TIMEOUT, read_paced(&mut recv, 0))
        .await
        .unwrap()
        .expect("another source's GET is served");
    assert!(read >= whole_response_floor(&fixture));
    assert_eq!(
        fixture.protocol.available_transfer_slots(),
        MAX_CONCURRENT_BLOB_STREAMS - 8,
        "the eight stalled streams still hold their slots"
    );
    drop(stalled);
    held.close(0u8.into(), b"done");
    connection.close(0u8.into(), b"done");
    holder.close().await;
    fixture.shutdown().await;
}

/// The window advertised in the handshake stays usable once (QUIC shrinks by
/// debt): the test reads that much through the provider first, then shows a
/// stream nobody reads takes at most 256 KiB, where 1 MiB fits the 1.25 MB
/// stream window without the shrink.
#[tokio::test]
async fn an_accepted_blob_connection_buffers_at_most_256_kib_unread() {
    let fixture = Fixture::start(0x3f, 16 * 1024, BlobStreamLimits::DEFAULT, Duration::ZERO).await;
    let connection = fixture.connect(&fixture.reader).await;
    // Pays off the handshake's 16 MiB: request bytes the provider reads to
    // their end (at most 1 MiB each) and refuses.
    let junk = vec![0xff_u8; 1_000_000];
    for _ in 0..18 {
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        send.write_all(&[0]).await.unwrap();
        send.write_all(&junk).await.unwrap();
        send.finish().unwrap();
        let _ = tokio::time::timeout(TEST_TIMEOUT, recv.read_to_end(1024))
            .await
            .expect("the provider ends a junk request");
    }
    // A push whose request the provider reads and holds: nobody reads its data.
    let hash = iroh_blobs::Hash::from_bytes(*fixture.stored.hash.as_bytes());
    let push = postcard::to_stdvec(&PushRequest::new(
        hash,
        iroh_blobs::protocol::ChunkRangesSeq::root(),
    ))
    .unwrap();
    let (mut send, _recv) = connection.open_bi().await.unwrap();
    // RequestType::Push, then the length-prefixed request.
    send.write_all(&[8, u8::try_from(push.len()).unwrap()])
        .await
        .unwrap();
    send.write_all(&push).await.unwrap();
    let chunk = vec![0x11_u8; 16 * 1024];
    let mut accepted = 0;
    while accepted < MIB {
        match tokio::time::timeout(Duration::from_millis(750), send.write_all(&chunk)).await {
            Ok(Ok(())) => accepted += chunk.len(),
            Ok(Err(error)) => panic!("the unread stream failed: {error}"),
            Err(_) => break,
        }
    }
    assert!(
        accepted <= 256 * 1024 + 64 * 1024,
        "the provider took {accepted} unread bytes on one connection"
    );
    let _ = send.reset(VarInt::from_u32(0));
    connection.close(0u8.into(), b"done");
    fixture.shutdown().await;
}

/// NET-3: a peer that keeps opening streams that never pass the pre-auth
/// check does not keep its connection: it idles out 30 s after its start, as
/// a connection with no stream does, so strangers cannot hold every blob
/// connection slot by trickling streams.
#[tokio::test]
async fn streams_that_are_never_admitted_do_not_keep_a_blob_connection() {
    let fixture = Fixture::start(
        0x3d,
        MIB,
        limits(Duration::from_secs(15), Duration::from_secs(10), 1),
        Duration::ZERO,
    )
    .await;
    let connection = fixture.connect(&fixture.reader).await;
    let started = Instant::now();
    let mut streams = Vec::new();
    while connection.close_reason().is_none() && started.elapsed() < Duration::from_secs(45) {
        if let Ok((mut send, recv)) = connection.open_bi().await {
            // A GET's type byte and nothing more: never admitted.
            let _ = send.write_all(&[0]).await;
            streams.push((send, recv));
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    let closed_after = started.elapsed();
    assert!(
        connection.close_reason().is_some(),
        "never-admitted streams kept the connection for {closed_after:?}"
    );
    assert!(
        closed_after < Duration::from_secs(40),
        "closed only after {closed_after:?}"
    );
    drop(streams);
    fixture.shutdown().await;
}
