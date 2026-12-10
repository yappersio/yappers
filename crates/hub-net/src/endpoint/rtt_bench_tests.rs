//! Download throughput of one QUIC stream over a link with a constant added
//! round trip and no jitter: the Hub's own transport configs, two in-process
//! endpoints, and an iroh custom transport that delays every packet by half
//! the round trip behind a fixed-rate bottleneck.
//!
//! A stable round trip may only add delay; it must not cut a download. Run
//! with `cargo test -p hub-net --lib rtt_bench -- --ignored --nocapture`;
//! the table goes to stdout.

use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr,
    endpoint::{
        QuicTransportConfig, presets,
        transports::{CustomEndpoint, CustomSender, CustomTransport, RecvInfo, Transmit},
    },
    test_utils::test_transport::{TEST_TRANSPORT_ID, TestNetwork, TestTransport, to_custom_addr},
};
use iroh_base::CustomAddr;
use tokio::{
    sync::mpsc,
    time::{Instant, sleep_until},
};

use super::{blob_fetch_transport_config, hub_transport_config};

const BENCH_ALPN: &[u8] = b"hub/test/rtt-bench";
/// The bottleneck: 100 Mbit/s, so 300 ms needs 3.75 MB in flight.
const LINK_BYTES_PER_SECOND: u64 = 12_500_000;
/// The bottleneck's queue; a packet that would wait longer is dropped.
const LINK_QUEUE: Duration = Duration::from_millis(500);
const DOWNLOAD_BYTES: u64 = 48 * 1024 * 1024;

struct Packet {
    from: EndpointId,
    data: Bytes,
}

/// Every endpoint's inbox, and each sender's own bottleneck.
#[derive(Clone)]
struct DelayLink {
    one_way: Duration,
    inboxes: Arc<Mutex<HashMap<EndpointId, mpsc::UnboundedSender<Packet>>>>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
    ids: TestNetwork,
}

impl DelayLink {
    fn new(round_trip: Duration) -> Self {
        Self {
            one_way: round_trip / 2,
            inboxes: Arc::default(),
            dropped: Arc::default(),
            ids: TestNetwork::new(),
        }
    }

    fn transport(&self, id: EndpointId) -> Arc<DelayTransport> {
        let (inbox, packets) = mpsc::unbounded_channel();
        self.inboxes.lock().unwrap().insert(id, inbox);
        // The uplink: packets leave in order at the link rate, then arrive
        // `one_way` later.
        let (uplink, mut queued) = mpsc::unbounded_channel::<(Instant, EndpointId, Packet)>();
        let inboxes = Arc::clone(&self.inboxes);
        tokio::spawn(async move {
            while let Some((arrives, to, packet)) = queued.recv().await {
                sleep_until(arrives).await;
                let inbox = inboxes.lock().unwrap().get(&to).cloned();
                if let Some(inbox) = inbox {
                    let _ = inbox.send(packet);
                }
            }
        });
        Arc::new(DelayTransport {
            id,
            addresses: self.ids.create_transport(id).unwrap(),
            packets: Mutex::new(Some(packets)),
            sender: Arc::new(DelaySender {
                id,
                one_way: self.one_way,
                free_at: Mutex::new(Instant::now()),
                uplink,
                dropped: Arc::clone(&self.dropped),
            }),
        })
    }
}

#[derive(Debug)]
struct DelayTransport {
    id: EndpointId,
    /// Only for its watchable custom address.
    addresses: Arc<TestTransport>,
    packets: Mutex<Option<mpsc::UnboundedReceiver<Packet>>>,
    sender: Arc<DelaySender>,
}

impl std::fmt::Debug for Packet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Packet")
    }
}

#[derive(Debug)]
struct DelayEndpoint {
    id: EndpointId,
    addresses: Arc<TestTransport>,
    packets: mpsc::UnboundedReceiver<Packet>,
    sender: Arc<DelaySender>,
}

#[derive(Debug)]
struct DelaySender {
    id: EndpointId,
    one_way: Duration,
    free_at: Mutex<Instant>,
    uplink: mpsc::UnboundedSender<(Instant, EndpointId, Packet)>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
}

impl CustomTransport for DelayTransport {
    fn bind(&self) -> io::Result<Box<dyn CustomEndpoint>> {
        let packets = self
            .packets
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| io::Error::other("bound twice"))?;
        Ok(Box::new(DelayEndpoint {
            id: self.id,
            addresses: Arc::clone(&self.addresses),
            packets,
            sender: Arc::clone(&self.sender),
        }))
    }
}

impl CustomEndpoint for DelayEndpoint {
    fn watch_local_addrs(&self) -> n0_watcher::Direct<Vec<CustomAddr>> {
        CustomEndpoint::watch_local_addrs(self.addresses.as_ref())
    }

    fn create_sender(&self) -> Arc<dyn CustomSender> {
        Arc::clone(&self.sender) as Arc<dyn CustomSender>
    }

    fn poll_recv(
        &mut self,
        cx: &mut Context,
        bufs: &mut [io::IoSliceMut<'_>],
        metas: &mut [noq_udp::RecvMeta],
        recv_infos: &mut [RecvInfo],
    ) -> Poll<io::Result<usize>> {
        let mut filled = 0;
        while filled < bufs.len() {
            let packet = match self.packets.poll_recv(cx) {
                Poll::Ready(Some(packet)) => packet,
                Poll::Ready(None) => return Poll::Ready(Err(io::Error::other("closed"))),
                Poll::Pending => break,
            };
            let length = packet.data.len();
            bufs[filled][..length].copy_from_slice(&packet.data);
            metas[filled].len = length;
            metas[filled].stride = length;
            recv_infos[filled] =
                RecvInfo::new(to_custom_addr(packet.from), Some(to_custom_addr(self.id)));
            filled += 1;
        }
        if filled == 0 {
            Poll::Pending
        } else {
            Poll::Ready(Ok(filled))
        }
    }
}

impl CustomSender for DelaySender {
    fn is_valid_send_addr(&self, addr: &CustomAddr) -> bool {
        addr.id() == TEST_TRANSPORT_ID
    }

    fn poll_send(
        &self,
        _cx: &mut Context,
        dst: &CustomAddr,
        _src: Option<&CustomAddr>,
        transmit: &Transmit<'_>,
    ) -> Poll<io::Result<()>> {
        let bytes: [u8; 32] = dst
            .data()
            .try_into()
            .map_err(|_| io::Error::other("address length"))?;
        let to = EndpointId::from_bytes(&bytes).map_err(|_| io::Error::other("address key"))?;
        let segment = transmit.segment_size.unwrap_or(transmit.contents.len());
        let now = Instant::now();
        let mut free_at = self.free_at.lock().unwrap();
        for datagram in transmit.contents.chunks(segment.max(1)) {
            let starts = (*free_at).max(now);
            if starts.duration_since(now) > LINK_QUEUE {
                self.dropped
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                continue;
            }
            let serialise =
                Duration::from_nanos(datagram.len() as u64 * 1_000_000_000 / LINK_BYTES_PER_SECOND);
            *free_at = starts + serialise;
            let packet = Packet {
                from: self.id,
                data: Bytes::copy_from_slice(datagram),
            };
            let _ = self.uplink.send((*free_at + self.one_way, to, packet));
        }
        Poll::Ready(Ok(()))
    }
}

async fn bench_endpoint(
    link: &DelayLink,
    seed: u8,
    transport_config: QuicTransportConfig,
) -> Endpoint {
    let secret = SecretKey::from_bytes(&[seed; 32]);
    let transport = link.transport(secret.public());
    Endpoint::builder(presets::Minimal)
        .secret_key(secret)
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .add_custom_transport(transport)
        .transport_config(transport_config)
        .alpns(vec![BENCH_ALPN.to_vec()])
        .bind()
        .await
        .expect("bench endpoint binds")
}

struct Measured {
    whole_bytes_per_second: f64,
    second_half_bytes_per_second: f64,
    dropped: u64,
}

/// One GET-shaped download: the client asks on a fresh stream, the server
/// writes `DOWNLOAD_BYTES` and finishes, as an iroh-blobs GET answers.
async fn download(round_trip: Duration, fetch_config: QuicTransportConfig) -> Measured {
    let link = DelayLink::new(round_trip);
    let server = bench_endpoint(&link, 0x51, hub_transport_config()).await;
    let client = bench_endpoint(&link, 0x52, fetch_config).await;
    let serving = {
        let server = server.clone();
        tokio::spawn(async move {
            let connection = server.accept().await.unwrap().await.unwrap();
            let (mut send, mut recv) = connection.accept_bi().await.unwrap();
            let mut ask = [0_u8; 8];
            recv.read_exact(&mut ask).await.unwrap();
            let mut left = u64::from_le_bytes(ask);
            let block = vec![0x5a_u8; 64 * 1024];
            while left > 0 {
                let take = left.min(block.len() as u64) as usize;
                send.write_all(&block[..take]).await.unwrap();
                left -= take as u64;
            }
            send.finish().unwrap();
            connection.closed().await;
        })
    };
    let address = EndpointAddr::from_parts(
        server.id(),
        [TransportAddr::Custom(to_custom_addr(server.id()))],
    );
    let connection = client.connect(address, BENCH_ALPN).await.unwrap();
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    let asked = Instant::now();
    send.write_all(&DOWNLOAD_BYTES.to_le_bytes()).await.unwrap();
    send.finish().unwrap();
    let mut buffer = vec![0_u8; 256 * 1024];
    let mut received = 0_u64;
    let mut half = None;
    while let Some(read) = recv.read(&mut buffer).await.unwrap() {
        received += read as u64;
        if half.is_none() && received >= DOWNLOAD_BYTES / 2 {
            half = Some((Instant::now(), received));
        }
    }
    let ended = Instant::now();
    assert_eq!(received, DOWNLOAD_BYTES);
    connection.close(0_u8.into(), b"done");
    let _ = serving.await;
    client.close().await;
    server.close().await;
    let (half_at, half_bytes) = half.unwrap();
    Measured {
        whole_bytes_per_second: DOWNLOAD_BYTES as f64 / ended.duration_since(asked).as_secs_f64(),
        second_half_bytes_per_second: (DOWNLOAD_BYTES - half_bytes) as f64
            / ended.duration_since(half_at).as_secs_f64(),
        dropped: link.dropped.load(std::sync::atomic::Ordering::Relaxed),
    }
}

fn megabits(bytes_per_second: f64) -> f64 {
    bytes_per_second * 8.0 / 1_000_000.0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a throughput measurement of several seconds; run on demand"]
async fn rtt_bench_one_stream_download_over_a_constant_round_trip() {
    println!(
        "link {} Mbit/s, {} MiB per download",
        megabits(LINK_BYTES_PER_SECOND as f64),
        DOWNLOAD_BYTES / (1024 * 1024)
    );
    println!("config      rtt_ms  whole_mbit  second_half_mbit  dropped");
    for (name, config) in [
        (
            "default",
            hub_transport_config as fn() -> QuicTransportConfig,
        ),
        ("blob_fetch", blob_fetch_transport_config),
    ] {
        for round_trip_ms in [0_u64, 100, 300] {
            let measured = download(Duration::from_millis(round_trip_ms), config()).await;
            println!(
                "{name:<11} {round_trip_ms:>6}  {:>10.1}  {:>16.1}  {:>7}",
                megabits(measured.whole_bytes_per_second),
                megabits(measured.second_half_bytes_per_second),
                measured.dropped,
            );
        }
    }
}
