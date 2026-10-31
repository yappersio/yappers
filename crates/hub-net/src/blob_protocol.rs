use iroh_blobs::util::{AsyncWriteSendStream, AsyncWriteSendStreamExtra};
use std::{
    collections::BTreeMap,
    future::Future,
    io,
    pin::Pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::AsyncWrite;

use crate::resources::{SourceAddressBudget, selected_transport};

use iroh_blobs::provider::{
    StreamPair,
    events::{ClientConnected, ConnectionClosed, EventSender, HasErrorCode},
    handle_stream,
};

pub(crate) const MAX_CONCURRENT_BLOB_STREAMS: usize = 32;
pub(crate) const MAX_CONCURRENT_BLOB_CONNECTIONS: usize = 64;
const MAX_BLOB_STREAMS_PER_CONNECTION: usize = 8;
const BLOB_CONNECTION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BLOB_STREAM_DURATION: Duration = Duration::from_secs(15 * 60);
const BLOB_EVENT_TIMEOUT: Duration = Duration::from_secs(5);
const BLOB_PREAUTH_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_BLOB_PREAUTH_STREAMS: usize = 16;
const MAX_BLOB_PREAUTH_PER_SOURCE: usize = 4;
const MAX_BLOB_CONNECTIONS_PER_SOURCE: usize = 4;
// Endpoint ids cost nothing to mint, so the per-endpoint budgets above sit
// beside per-address ones (`SourceAddressBudget`: one direct /24 or /64, or
// every relayed source together): one place holds at most half the pre-auth
// streams, and at most a quarter of the connections (relayed: half).
const MAX_BLOB_PREAUTH_PER_ADDRESS: usize = MAX_BLOB_PREAUTH_STREAMS / 2;
const MAX_BLOB_PREAUTH_RELAYED: usize = MAX_BLOB_PREAUTH_STREAMS / 2;
const MAX_BLOB_CONNECTIONS_PER_ADDRESS: usize = MAX_CONCURRENT_BLOB_CONNECTIONS / 4;
const MAX_BLOB_CONNECTIONS_RELAYED: usize = MAX_CONCURRENT_BLOB_CONNECTIONS / 2;

struct SourceBudget {
    connections: Arc<tokio::sync::Semaphore>,
    preauth: Arc<tokio::sync::Semaphore>,
}

type TransferGuard = (
    tokio::sync::OwnedSemaphorePermit,
    Option<tokio::sync::OwnedRwLockReadGuard<()>>,
);
/// Shared by the post-authorization EOF check and the push writer sync.
/// The upstream GET parser checks EOF once before the request hook; its
/// into_writer checks EOF again after that hook, before opening blob readers.
struct TransferAdmission {
    capacity: Arc<tokio::sync::Semaphore>,
    operations: Option<Arc<tokio::sync::RwLock<()>>>,
    guard: Option<TransferGuard>,
    ready: bool,
    admitted: Arc<AtomicBool>,
    signal: Option<tokio::sync::oneshot::Sender<()>>,
}
impl TransferAdmission {
    async fn admit(&mut self) -> io::Result<()> {
        if self.ready {
            return Ok(());
        }
        if self.guard.is_none() {
            let permit = Arc::clone(&self.capacity)
                .try_acquire_owned()
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::QuotaExceeded, "blob transfer capacity")
                })?;
            self.guard = Some((permit, None));
            self.admitted.store(true, Ordering::Release);
            if let Some(signal) = self.signal.take() {
                let _ = signal.send(());
            }
        }
        // This wait is authorized maintenance/transfer lifetime, not parsing.
        if let Some(operations) = &self.operations {
            let operation = Arc::clone(operations).read_owned().await;
            self.guard.as_mut().expect("transfer permit").1 = Some(operation);
        }
        self.ready = true;
        Ok(())
    }
}

type SharedAdmission = Arc<tokio::sync::Mutex<TransferAdmission>>;
struct AdmittedReader {
    inner: iroh::endpoint::RecvStream,
    eof_checks: u8,
    admission: SharedAdmission,
}
impl iroh_blobs::util::RecvStream for AdmittedReader {
    async fn recv_bytes(&mut self, len: usize) -> io::Result<bytes::Bytes> {
        iroh_blobs::util::RecvStream::recv_bytes(&mut self.inner, len).await
    }
    async fn recv_bytes_exact(&mut self, len: usize) -> io::Result<bytes::Bytes> {
        iroh_blobs::util::RecvStream::recv_bytes_exact(&mut self.inner, len).await
    }
    async fn recv_exact(&mut self, target: &mut [u8]) -> io::Result<()> {
        let result = iroh_blobs::util::RecvStream::recv_exact(&mut self.inner, target).await;
        if target.len() == 1
            && result
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::UnexpectedEof)
        {
            self.eof_checks = self.eof_checks.saturating_add(1);
            if self.eof_checks == 2 {
                self.admission.lock().await.admit().await?;
            }
        }
        result
    }
    fn stop(&mut self, code: iroh::endpoint::VarInt) -> io::Result<()> {
        self.inner.stop(code).map_err(io::Error::other)
    }
    fn id(&self) -> u64 {
        self.inner.id().index()
    }
}
struct AdmittedWriter {
    inner: iroh::endpoint::SendStream,
    admission: SharedAdmission,
    // The provider borrows StreamPair across awaits and requires a Sync writer.
    // Exclusive polling uses get_mut; no mutex guard is held across an await.
    #[expect(
        clippy::type_complexity,
        reason = "The Send admission future is held behind a Sync writer without holding a guard across await."
    )]
    pending: std::sync::Mutex<Option<Pin<Box<dyn Future<Output = io::Result<()>> + Send>>>>,
    admitted: Arc<AtomicBool>,
    ready: bool,
}
impl AdmittedWriter {
    fn poll_admit(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.ready {
            return Poll::Ready(Ok(()));
        }
        let pending = self
            .pending
            .get_mut()
            .map_err(|_| io::Error::other("blob admission state unavailable"))?;
        if pending.is_none() {
            let admission = Arc::clone(&self.admission);
            *pending = Some(Box::pin(
                async move { admission.lock().await.admit().await },
            ));
        }
        match pending
            .as_mut()
            .expect("admission future")
            .as_mut()
            .poll(cx)
        {
            Poll::Pending => Poll::Pending,
            Poll::Ready(result) => {
                *pending = None;
                self.ready = result.is_ok();
                Poll::Ready(result)
            }
        }
    }
}
impl Drop for AdmittedWriter {
    fn drop(&mut self) {
        if !self.admitted.load(Ordering::Acquire) {
            let _ = self.inner.reset(1_u8.into());
        }
    }
}

impl AsyncWrite for AdmittedWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        std::task::ready!(self.poll_admit(cx))?;
        AsyncWrite::poll_write(Pin::new(&mut self.inner), cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        std::task::ready!(self.poll_admit(cx))?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        std::task::ready!(self.poll_admit(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
impl AsyncWriteSendStreamExtra for AdmittedWriter {
    fn inner(&mut self) -> &mut (impl AsyncWrite + Unpin + Send) {
        self
    }
    fn reset(&mut self, code: iroh::endpoint::VarInt) -> io::Result<()> {
        self.inner.reset(code).map_err(io::Error::other)
    }
    async fn stopped(&mut self) -> io::Result<Option<iroh::endpoint::VarInt>> {
        self.inner.stopped().await.map_err(io::Error::other)
    }
    fn id(&self) -> u64 {
        self.inner.id().index()
    }
}

#[derive(Clone)]
pub struct BlobProtocol {
    store: iroh_blobs::api::Store,
    events: EventSender,
    operations: Option<Arc<tokio::sync::RwLock<()>>>,
    stream_capacity: Arc<tokio::sync::Semaphore>,
    connection_capacity: Arc<tokio::sync::Semaphore>,
    preauth_capacity: Arc<tokio::sync::Semaphore>,
    sources: Arc<Mutex<BTreeMap<iroh::EndpointId, Weak<SourceBudget>>>>,
    address_connections: Arc<SourceAddressBudget>,
    address_preauth: Arc<SourceAddressBudget>,
}

impl BlobProtocol {
    pub(crate) fn new(
        store: iroh_blobs::api::Store,
        events: EventSender,
        operations: Option<Arc<tokio::sync::RwLock<()>>>,
        stream_capacity: Arc<tokio::sync::Semaphore>,
        connection_capacity: Arc<tokio::sync::Semaphore>,
    ) -> Self {
        Self {
            store,
            events,
            operations,
            stream_capacity,
            connection_capacity,
            preauth_capacity: Arc::new(tokio::sync::Semaphore::new(MAX_BLOB_PREAUTH_STREAMS)),
            sources: Arc::new(Mutex::new(BTreeMap::new())),
            address_connections: SourceAddressBudget::new(
                MAX_BLOB_CONNECTIONS_PER_ADDRESS,
                MAX_BLOB_CONNECTIONS_RELAYED,
                usize::MAX,
            ),
            address_preauth: SourceAddressBudget::new(
                MAX_BLOB_PREAUTH_PER_ADDRESS,
                MAX_BLOB_PREAUTH_RELAYED,
                usize::MAX,
            ),
        }
    }
}

impl std::fmt::Debug for BlobProtocol {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BlobProtocol")
    }
}

impl iroh::protocol::ProtocolHandler for BlobProtocol {
    async fn accept(
        &self,
        connection: iroh::endpoint::Connection,
    ) -> Result<(), iroh::protocol::AcceptError> {
        let Ok(_connection_capacity) = Arc::clone(&self.connection_capacity).try_acquire_owned()
        else {
            connection.close(1_u8.into(), b"blob connection capacity");
            return Ok(());
        };
        // The address this connection arrived from, `None` while relayed; kept
        // for its pre-auth streams too.
        let direct_ip = selected_transport(&connection).direct_ip;
        let Some(_address_connection) = self.address_connections.try_acquire(direct_ip) else {
            connection.close(1_u8.into(), b"blob source address capacity");
            return Ok(());
        };
        let source_capacity = {
            let mut sources = self
                .sources
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            sources.retain(|_, capacity| capacity.strong_count() > 0);
            let entry = sources.entry(connection.remote_id()).or_default();
            match entry.upgrade() {
                Some(capacity) => capacity,
                None => {
                    let capacity = Arc::new(SourceBudget {
                        connections: Arc::new(tokio::sync::Semaphore::new(
                            MAX_BLOB_CONNECTIONS_PER_SOURCE,
                        )),
                        preauth: Arc::new(tokio::sync::Semaphore::new(MAX_BLOB_PREAUTH_PER_SOURCE)),
                    });
                    *entry = Arc::downgrade(&capacity);
                    capacity
                }
            }
        };
        let Ok(_source_connection) = Arc::clone(&source_capacity.connections).try_acquire_owned()
        else {
            connection.close(1_u8.into(), b"blob source connection capacity");
            return Ok(());
        };
        let connection_id = connection.stable_id() as u64;
        match tokio::time::timeout(
            BLOB_EVENT_TIMEOUT,
            self.events.client_connected(|| ClientConnected {
                connection_id,
                endpoint_id: Some(connection.remote_id()),
            }),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                connection.close(error.code(), error.reason());
                return Ok(());
            }
            Err(_) => {
                connection.close(1_u8.into(), b"blob event timeout");
                return Ok(());
            }
        }
        let mut streams = tokio::task::JoinSet::new();
        loop {
            if streams.len() >= MAX_BLOB_STREAMS_PER_CONNECTION {
                streams.join_next().await;
                continue;
            }
            let pair = if streams.is_empty() {
                match tokio::time::timeout(BLOB_CONNECTION_IDLE_TIMEOUT, connection.accept_bi())
                    .await
                {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(_)) => break,
                    Err(_) => {
                        connection.close(1_u8.into(), b"blob connection idle");
                        break;
                    }
                }
            } else {
                tokio::select! {
                    result = connection.accept_bi() => {
                        match result {
                            Ok(pair) => pair,
                            Err(_) => break,
                        }
                    }
                    _ = streams.join_next() => continue,
                }
            };
            let (mut writer, mut reader) = pair;
            let preauth = Arc::clone(&self.preauth_capacity).try_acquire_owned();
            let source = Arc::clone(&source_capacity.preauth).try_acquire_owned();
            let address = self.address_preauth.try_acquire(direct_ip);
            let (Ok(preauth), Ok(source), Some(address)) = (preauth, source, address) else {
                let _ = writer.reset(1_u8.into());
                let _ = reader.stop(1_u8.into());
                continue;
            };
            let (admitted, admission) = tokio::sync::oneshot::channel();
            let admitted_flag = Arc::new(AtomicBool::new(false));
            let admission_state = Arc::new(tokio::sync::Mutex::new(TransferAdmission {
                capacity: Arc::clone(&self.stream_capacity),
                operations: self.operations.clone(),
                guard: None,
                ready: false,
                admitted: Arc::clone(&admitted_flag),
                signal: Some(admitted),
            }));
            let writer = AsyncWriteSendStream::new(AdmittedWriter {
                inner: writer,
                admission: Arc::clone(&admission_state),
                pending: std::sync::Mutex::new(None),
                admitted: admitted_flag,
                ready: false,
            });
            let reader = AdmittedReader {
                inner: reader,
                eof_checks: 0,
                admission: admission_state,
            };
            let pair = StreamPair::new(connection_id, reader, writer, self.events.clone());
            let store = self.store.clone();
            let deadline = tokio::time::Instant::now() + BLOB_PREAUTH_TIMEOUT;
            streams.spawn(async move {
                let handler = handle_stream(pair, store);
                tokio::pin!(handler);
                tokio::select! {
                    _ = &mut handler => {},
                    result = tokio::time::timeout_at(deadline, admission) => {
                        if matches!(result, Ok(Ok(()))) {
                            drop(preauth);
                            drop(source);
                            drop(address);
                            let _ = tokio::time::timeout(MAX_BLOB_STREAM_DURATION, handler).await;
                        }
                    }
                }
            });
        }
        while streams.join_next().await.is_some() {}
        let _ = tokio::time::timeout(
            BLOB_EVENT_TIMEOUT,
            self.events
                .connection_closed(|| ConnectionClosed { connection_id }),
        )
        .await;
        Ok(())
    }

    async fn shutdown(&self) {
        // FilesystemBlobStore owns shared store shutdown across router restarts.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EndpointConfig, EndpointMode, FilesystemBlobStore, HubRouterBuilder};
    use iroh_blobs::provider::events::{
        AbortReason, ConnectMode, EventMask, ProviderMessage, RequestMode, ThrottleMode,
    };
    use std::{collections::BTreeMap, net::IpAddr};

    #[test]
    fn one_address_or_all_relayed_sources_leave_pre_auth_streams_for_others() {
        let budget = SourceAddressBudget::new(
            MAX_BLOB_PREAUTH_PER_ADDRESS,
            MAX_BLOB_PREAUTH_RELAYED,
            usize::MAX,
        );
        let one_address = Some(IpAddr::from([198, 51, 100, 7]));
        // However many endpoint ids it mints, one address gets only its share.
        let from_one_address = (0..MAX_BLOB_PREAUTH_STREAMS)
            .filter_map(|_| budget.try_acquire(one_address))
            .collect::<Vec<_>>();
        assert_eq!(from_one_address.len(), MAX_BLOB_PREAUTH_PER_ADDRESS);
        assert!(from_one_address.len() < MAX_BLOB_PREAUTH_STREAMS);
        let relayed = (0..MAX_BLOB_PREAUTH_STREAMS)
            .filter_map(|_| budget.try_acquire(None))
            .collect::<Vec<_>>();
        assert_eq!(relayed.len(), MAX_BLOB_PREAUTH_RELAYED);
        assert!(relayed.len() < MAX_BLOB_PREAUTH_STREAMS);
        assert!(
            budget
                .try_acquire(Some(IpAddr::from([203, 0, 113, 7])))
                .is_some(),
            "a different address still gets pre-auth slots"
        );
    }

    #[tokio::test]
    async fn four_connections_of_incomplete_gets_leave_capacity_for_a_slow_authorized_get() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("ciphertext");
        let ciphertext = vec![0x73; 8 * 1024 * 1024];
        std::fs::write(&source, &ciphertext).unwrap();
        let store = FilesystemBlobStore::load(root.path().join("provider"))
            .await
            .unwrap();
        let stored = store
            .import_pinned_ciphertext(&source, hub_core::ids::ContentId::from_bytes([91; 32]))
            .await
            .unwrap();
        let provider = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[91; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let attacker = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[92; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let reader = EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[93; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let destination = provider.addr();
        let permitted = reader.id();
        let mask = EventMask {
            connected: ConnectMode::Intercept,
            get: RequestMode::Intercept,
            throttle: ThrottleMode::Intercept,
            ..EventMask::DEFAULT
        };
        let (events, mut messages) = EventSender::channel(64, mask);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let observer = tokio::spawn(async move {
            let mut connections = BTreeMap::new();
            let mut started = Some(started_tx);
            let mut release = Some(release_rx);
            while let Some(event) = messages.recv().await {
                match event {
                    ProviderMessage::ClientConnected(message) => {
                        connections.insert(message.connection_id, message.endpoint_id);
                        let _ = message.tx.send(Ok(())).await;
                    }
                    ProviderMessage::GetRequestReceived(message) => {
                        let admitted =
                            connections.get(&message.inner.connection_id) == Some(&Some(permitted));
                        let _ = message
                            .tx
                            .send(if admitted {
                                Ok(())
                            } else {
                                Err(AbortReason::Permission)
                            })
                            .await;
                    }
                    ProviderMessage::Throttle(message) => {
                        if let Some(started) = started.take() {
                            let _ = started.send(());
                            if let Some(release) = release.take() {
                                let _ = release.await;
                            }
                        }
                        let _ = message.tx.send(Ok(())).await;
                    }
                    _ => {}
                }
            }
        });
        let protocol = store.protocol_with_events(events);
        let capacity = Arc::clone(&protocol.stream_capacity);
        let operations = Arc::clone(protocol.operations.as_ref().unwrap());
        let router = HubRouterBuilder::new(provider)
            .accept_blob_protocol(protocol)
            .unwrap()
            .spawn()
            .unwrap();
        let mut connections = Vec::new();
        let mut prefixes = Vec::new();
        for _ in 0..4 {
            let connection = attacker
                .connect(destination.clone(), iroh_blobs::ALPN)
                .await
                .unwrap();
            for _ in 0..8 {
                let (mut send, recv) = connection.open_bi().await.unwrap();
                // GET's type byte, no request body and no FIN. All 32 real streams
                // remain owned here; the provider must enforce its own deadline.
                let _ = send.write_all(&[0]).await;
                prefixes.push((send, recv));
            }
            connections.push(connection);
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            capacity.available_permits() > 0,
            "unauthorized GET prefixes consumed the global transfer budget"
        );
        let receiver_store = FilesystemBlobStore::load(root.path().join("receiver"))
            .await
            .unwrap();
        let receiver = receiver_store.clone();
        let read_endpoint = reader.clone();
        let read_destination = destination.clone();
        let maintenance = operations.write().await;
        let download = tokio::spawn(async move {
            receiver
                .download_ciphertext(
                    &read_endpoint,
                    read_destination,
                    hub_core::ids::ContentId::from_bytes([91; 32]),
                    stored.hash,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while capacity.available_permits() == MAX_CONCURRENT_BLOB_STREAMS {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(
            !download.is_finished(),
            "authorized maintenance wait was cut by the pre-auth deadline"
        );
        assert_eq!(
            capacity.available_permits(),
            MAX_CONCURRENT_BLOB_STREAMS - 1
        );
        drop(maintenance);
        tokio::time::timeout(Duration::from_secs(10), started_rx)
            .await
            .unwrap()
            .unwrap();
        // A valid large transfer survives longer than the absolute pre-auth window.
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!download.is_finished());
        assert_eq!(
            capacity.available_permits(),
            MAX_CONCURRENT_BLOB_STREAMS - 1
        );
        for (_, recv) in &mut prefixes {
            assert!(
                tokio::time::timeout(Duration::from_secs(1), recv.read_to_end(1))
                    .await
                    .unwrap()
                    .is_err(),
                "incomplete GET did not close at the pre-auth boundary"
            );
        }
        release_tx.send(()).unwrap();
        let downloaded = tokio::time::timeout(Duration::from_secs(20), download)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(downloaded, stored);
        drop(prefixes);
        for connection in connections {
            connection.close(0u8.into(), b"fixture complete");
        }
        router.shutdown().await.unwrap();
        attacker.close().await;
        reader.close().await;
        receiver_store.shutdown().await.unwrap();
        store.shutdown().await.unwrap();
        observer.abort();
        let _ = observer.await;
    }
}
