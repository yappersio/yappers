//! What one connection may cost this device before and whatever its
//! protocol does: the endpoint's connection-wide receive window, the bound on
//! a TLS accept that never completes, and the transfer speed a large blob
//! keeps under both.

use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use hub_net::{EndpointConfig, EndpointMode, HubRouterBuilder, IrohEndpoint};
use iroh::{
    EndpointAddr, SecretKey,
    endpoint::{Accepting, Connection, VarInt},
    protocol::{AcceptError, ProtocolHandler, Router},
};
use tokio::{net::UdpSocket, task::JoinSet, time::timeout};

/// The most stream data one connection may buffer unread before its
/// protocol raises it, all its streams together.
const CONNECTION_WINDOW: u64 = 16 * 1024 * 1024;
/// How long a TLS accept on a raw protocol may stay incomplete.
const RAW_ACCEPT_BOUND: Duration = Duration::from_secs(10);

const HOARD_ALPN: &[u8] = b"/hub-test/hoard/1";
const PROBE_ALPN: &[u8] = b"/hub-test/accept-probe/1";

async fn local_endpoint(seed: u8) -> IrohEndpoint {
    EndpointConfig::new(SecretKey::from_bytes(&[seed; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap()
}

/// A protocol that lets its peer hold 128 unidirectional streams open and
/// never reads them, as a protocol granting a share's frame streams does.
#[derive(Debug, Clone)]
struct Hoarder;

impl ProtocolHandler for Hoarder {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        connection.set_max_concurrent_uni_streams(VarInt::from_u32(128));
        let _ = connection.closed().await;
        Ok(())
    }
}

/// A connection's peer can make this device buffer no more than the
/// endpoint's connection window, however many streams its protocol lets it
/// open: 64 streams offered 1 MiB each find room for at most the window.
#[tokio::test]
async fn a_connection_buffers_at_most_the_endpoint_window_however_many_streams_it_may_open() {
    let server = local_endpoint(0x91).await;
    let router = Router::builder(server).accept(HOARD_ALPN, Hoarder).spawn();
    let client = local_endpoint(0x92).await;
    let connection = client
        .connect(router.endpoint().addr(), HOARD_ALPN)
        .await
        .unwrap();

    let buffered = Arc::new(AtomicU64::new(0));
    let mut writers = JoinSet::new();
    for _ in 0..64 {
        let (connection, buffered) = (connection.clone(), Arc::clone(&buffered));
        writers.spawn(async move {
            let Ok(mut send) = connection.open_uni().await else {
                return;
            };
            let chunk = vec![0x5a_u8; 64 * 1024];
            let mut left = 1024 * 1024;
            while left > 0 {
                match send.write(&chunk[..chunk.len().min(left)]).await {
                    Ok(written) => {
                        left -= written;
                        buffered.fetch_add(written as u64, Ordering::AcqRel);
                    }
                    Err(_) => return,
                }
            }
        });
    }
    let _ = timeout(Duration::from_secs(4), async {
        while writers.join_next().await.is_some() {}
    })
    .await;
    let buffered = buffered.load(Ordering::Acquire);
    println!(
        "a hoarding peer got {buffered} bytes buffered of {} offered",
        64 * 1024 * 1024
    );
    assert!(
        buffered <= CONNECTION_WINDOW,
        "{buffered} bytes buffered unread, past the {CONNECTION_WINDOW}-byte window"
    );
    assert!(
        buffered >= CONNECTION_WINDOW / 2,
        "only {buffered} bytes moved"
    );

    writers.abort_all();
    drop(connection);
    client.close().await;
    router.shutdown().await.unwrap();
}

/// A large blob still crosses at the speed it did before the window: one
/// transfer is held by its stream's own window, never the connection's.
#[tokio::test]
async fn a_large_blob_still_crosses_at_full_speed() {
    const BLOB_BYTES: usize = 64 * 1024 * 1024;
    let root = tempfile::Builder::new()
        .prefix("hub-budget-")
        .tempdir()
        .unwrap();
    let source = root.path().join("large.ciphertext");
    let bytes: Vec<u8> = (0..BLOB_BYTES)
        .map(|index| (index as u32).wrapping_mul(2_654_435_761) as u8)
        .collect();
    std::fs::write(&source, &bytes).unwrap();
    drop(bytes);

    let sender_store = hub_net::FilesystemBlobStore::load(root.path().join("sender"))
        .await
        .unwrap();
    let content_id = hub_core::ids::ContentId::from_bytes([0x93; 32]);
    let stored = sender_store
        .import_pinned_ciphertext(&source, content_id)
        .await
        .unwrap();
    let router = HubRouterBuilder::new(local_endpoint(0x94).await)
        .accept_blob_protocol(sender_store.protocol())
        .unwrap()
        .spawn()
        .unwrap();
    let receiver_store = hub_net::FilesystemBlobStore::load(root.path().join("receiver"))
        .await
        .unwrap();
    let receiver = local_endpoint(0x95).await;

    let started = Instant::now();
    let downloaded = timeout(
        Duration::from_secs(120),
        receiver_store.download_ciphertext(
            &receiver,
            router.endpoint().addr(),
            content_id,
            stored.hash,
        ),
    )
    .await
    .expect("the download ends")
    .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(downloaded, stored);
    let rate = BLOB_BYTES as f64 / elapsed.as_secs_f64() / (1024.0 * 1024.0);
    println!("a {BLOB_BYTES}-byte blob crossed loopback in {elapsed:?}: {rate:.1} MiB/s");
    assert!(rate >= 8.0, "a large blob crossed at only {rate:.1} MiB/s");

    receiver_store.shutdown().await.unwrap();
    receiver.close().await;
    router.shutdown().await.unwrap();
    sender_store.shutdown().await.unwrap();
}

/// The datagrams a dialer's TLS hello takes: iroh 1.7's post-quantum key share does not fit one.
const HELLO_DATAGRAMS: usize = 2;

/// Forwards one dialer's TLS hello to `server` and nothing it sends after, while passing back everything the server answers: the server's
/// TLS accept can never complete.
async fn stalling_proxy(server: SocketAddr) -> SocketAddr {
    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buffer = vec![0_u8; 65_536];
        let mut dialer: Option<SocketAddr> = None;
        let mut forwarded = 0;
        loop {
            let Ok((len, from)) = socket.recv_from(&mut buffer).await else {
                return;
            };
            if from == server {
                if let Some(dialer) = dialer {
                    let _ = socket.send_to(&buffer[..len], dialer).await;
                }
                continue;
            }
            dialer = Some(from);
            let initial = len > 0 && buffer[0] & 0xf0 == 0xc0;
            if initial && forwarded < HELLO_DATAGRAMS {
                forwarded += 1;
                let _ = socket.send_to(&buffer[..len], server).await;
            }
        }
    });
    address
}

/// Counts the TLS accepts of its protocol in progress.
#[derive(Debug, Clone)]
struct AcceptProbe {
    accepting: Arc<AtomicUsize>,
}

struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ProtocolHandler for AcceptProbe {
    async fn on_accepting(&self, accepting: Accepting) -> Result<Connection, AcceptError> {
        self.accepting.fetch_add(1, Ordering::AcqRel);
        let _counted = Counted(Arc::clone(&self.accepting));
        Ok(accepting.await?)
    }

    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let _ = connection.closed().await;
        Ok(())
    }
}

/// A raw protocol's TLS accept that never completes ends within its bound,
/// instead of lasting for as long as the dialer keeps the handshake alive.
#[tokio::test]
async fn a_stalled_tls_accept_on_a_raw_protocol_ends_within_its_bound() {
    let accepting = Arc::new(AtomicUsize::new(0));
    let router = HubRouterBuilder::new(local_endpoint(0x96).await)
        .accept_raw(
            PROBE_ALPN,
            AcceptProbe {
                accepting: Arc::clone(&accepting),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let server = router.endpoint().addr();
    let server_ip = *server.ip_addrs().next().expect("a loopback address");
    let proxy = stalling_proxy(server_ip).await;
    let client = local_endpoint(0x97).await;
    let dialing = tokio::spawn({
        let client = client.clone();
        let target = EndpointAddr::new(server.id).with_ip_addr(proxy);
        async move {
            let _ = timeout(Duration::from_secs(40), client.connect(target, PROBE_ALPN)).await;
        }
    });

    let started = Instant::now();
    timeout(Duration::from_secs(5), async {
        while accepting.load(Ordering::Acquire) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the stalled TLS accept reached the protocol");
    let ended = timeout(RAW_ACCEPT_BOUND + Duration::from_secs(2), async {
        while accepting.load(Ordering::Acquire) > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    println!("the stalled TLS accept lasted {:?}", started.elapsed());
    assert!(
        ended.is_ok(),
        "a stalled TLS accept outlived its {RAW_ACCEPT_BOUND:?} bound"
    );

    dialing.abort();
    client.close().await;
    router.shutdown().await.unwrap();
}
