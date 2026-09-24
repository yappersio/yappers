//! In-memory voice link transport for tests: the scoped link's
//! [`MemoryNetwork`] for streams, plus per-link datagram queues and a path a
//! test sets, so the direct-path rule runs without a relay.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
};

use hub_core::{ids::IrohEndpointId as CoreEndpointId, voice_link::VOICE_LINK_ALPN};
use tokio::sync::{Mutex as TokioMutex, mpsc, watch};

use super::transport::{VoiceLinkDatagramError, VoiceLinkDialer, VoiceLinkTransport};
use crate::{
    AuthenticatedTransportPeer, HubTransportPath, IrohEndpointAddr,
    scoped_link::{
        MemoryNetwork, MemoryScopedListener, ScopedDialer, ScopedLink, ScopedLinkClosed,
        ScopedLinkError, ScopedLinkFuture, ScopedListener, ScopedRecvStream, ScopedSendStream,
        normalize_pair,
    },
};

/// The largest datagram a memory voice link carries, about what a real
/// path's MTU leaves for one.
pub const MEMORY_VOICE_LINK_DATAGRAM_BYTES: usize = 1_200;
/// Datagrams queued per direction before new ones are dropped, as a real
/// connection drops what its receiver does not read in time.
const MEMORY_VOICE_LINK_DATAGRAM_QUEUE: usize = 256;

/// In-memory transport double for voice links. Streams run over an inner
/// [`MemoryNetwork`]; every link also gets two bounded datagram queues and a
/// path, [`HubTransportPath::Direct`] unless [`Self::set_path`] says
/// otherwise for its pair of endpoints.
#[derive(Clone, Default)]
pub struct MemoryVoiceNetwork {
    streams: MemoryNetwork,
    state: Arc<StdMutex<MemoryVoiceState>>,
    /// Serializes dials, so each dial takes exactly the acceptor end its own
    /// stream link queued at the listener.
    dials: Arc<TokioMutex<()>>,
}

#[derive(Default)]
struct MemoryVoiceState {
    listeners: HashMap<CoreEndpointId, MemoryVoiceListenerEntry>,
    links: HashMap<(CoreEndpointId, CoreEndpointId), Vec<Arc<MemoryVoiceShared>>>,
    paths: HashMap<(CoreEndpointId, CoreEndpointId), HubTransportPath>,
}

#[derive(Clone)]
struct MemoryVoiceListenerEntry {
    streams: Arc<MemoryScopedListener>,
    links: mpsc::UnboundedSender<Arc<dyn VoiceLinkTransport>>,
}

impl MemoryVoiceNetwork {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Accepts voice links for `local`, replacing an earlier listener.
    #[must_use]
    pub fn listen(&self, local: CoreEndpointId) -> MemoryVoiceLinkListener {
        let streams = self.streams.listen(local, VOICE_LINK_ALPN);
        let (links, receiver) = mpsc::unbounded_channel();
        self.lock_state()
            .listeners
            .insert(local, MemoryVoiceListenerEntry { streams, links });
        MemoryVoiceLinkListener {
            receiver: TokioMutex::new(receiver),
        }
    }

    /// A dialer that presents as `local`.
    #[must_use]
    pub fn dialer(&self, local: CoreEndpointId) -> Arc<MemoryVoiceLinkDialer> {
        Arc::new(MemoryVoiceLinkDialer {
            local,
            network: self.clone(),
        })
    }

    /// Moves every link between `a` and `b`, and every later one, onto
    /// `path`.
    pub fn set_path(&self, a: CoreEndpointId, b: CoreEndpointId, path: HubTransportPath) {
        let pair = normalize_pair(a, b);
        let links = {
            let mut state = self.lock_state();
            state.paths.insert(pair, path);
            state.links.get(&pair).cloned().unwrap_or_default()
        };
        for shared in links {
            shared.path.send_if_modified(|held| {
                let changed = *held != path;
                *held = path;
                changed
            });
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, MemoryVoiceState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn connect(
        &self,
        local: CoreEndpointId,
        remote: IrohEndpointAddr,
    ) -> Result<Arc<dyn VoiceLinkTransport>, ScopedLinkError> {
        let _dialing = self.dials.lock().await;
        let remote_id = CoreEndpointId::from_bytes(*remote.id.as_bytes());
        let listener = self
            .lock_state()
            .listeners
            .get(&remote_id)
            .cloned()
            .ok_or(ScopedLinkError::Unreachable)?;
        let dialer_streams = self
            .streams
            .dialer(local)
            .dial(remote, VOICE_LINK_ALPN)
            .await?;
        let acceptor_streams = listener.streams.accept().await?;
        let pair = normalize_pair(local, remote_id);
        let shared = {
            let mut state = self.lock_state();
            let path = state
                .paths
                .get(&pair)
                .copied()
                .unwrap_or(HubTransportPath::Direct);
            let shared = Arc::new(MemoryVoiceShared::new(path));
            state.links.entry(pair).or_default().push(shared.clone());
            shared
        };
        let acceptor: Arc<dyn VoiceLinkTransport> = Arc::new(MemoryVoiceLink {
            streams: acceptor_streams,
            shared: shared.clone(),
            side: MemoryVoiceSide::Acceptor,
        });
        listener
            .links
            .send(acceptor)
            .map_err(|_| ScopedLinkError::Unreachable)?;
        Ok(Arc::new(MemoryVoiceLink {
            streams: dialer_streams,
            shared,
            side: MemoryVoiceSide::Dialer,
        }))
    }
}

/// Dials voice links over a [`MemoryVoiceNetwork`].
pub struct MemoryVoiceLinkDialer {
    local: CoreEndpointId,
    network: MemoryVoiceNetwork,
}

impl VoiceLinkDialer for MemoryVoiceLinkDialer {
    fn dial(
        &self,
        remote: IrohEndpointAddr,
    ) -> ScopedLinkFuture<'_, Result<Arc<dyn VoiceLinkTransport>, ScopedLinkError>> {
        Box::pin(self.network.connect(self.local, remote))
    }
}

/// Accepts voice links over a [`MemoryVoiceNetwork`].
pub struct MemoryVoiceLinkListener {
    receiver: TokioMutex<mpsc::UnboundedReceiver<Arc<dyn VoiceLinkTransport>>>,
}

impl MemoryVoiceLinkListener {
    /// The next inbound link.
    pub async fn accept(&self) -> Result<Arc<dyn VoiceLinkTransport>, ScopedLinkError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .ok_or(ScopedLinkError::ListenerClosed)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MemoryVoiceSide {
    Dialer,
    Acceptor,
}

/// What both ends of one memory voice link share.
struct MemoryVoiceShared {
    path: watch::Sender<HubTransportPath>,
    to_dialer: MemoryDatagrams,
    to_acceptor: MemoryDatagrams,
    closed: AtomicBool,
}

impl MemoryVoiceShared {
    fn new(path: HubTransportPath) -> Self {
        Self {
            path: watch::Sender::new(path),
            to_dialer: MemoryDatagrams::new(),
            to_acceptor: MemoryDatagrams::new(),
            closed: AtomicBool::new(false),
        }
    }
}

/// One direction's bounded datagram queue.
struct MemoryDatagrams {
    sender: mpsc::Sender<Vec<u8>>,
    receiver: TokioMutex<mpsc::Receiver<Vec<u8>>>,
}

impl MemoryDatagrams {
    fn new() -> Self {
        let (sender, receiver) = mpsc::channel(MEMORY_VOICE_LINK_DATAGRAM_QUEUE);
        Self {
            sender,
            receiver: TokioMutex::new(receiver),
        }
    }
}

struct MemoryVoiceLink {
    streams: Arc<dyn ScopedLink>,
    shared: Arc<MemoryVoiceShared>,
    side: MemoryVoiceSide,
}

impl MemoryVoiceLink {
    fn outgoing(&self) -> &MemoryDatagrams {
        match self.side {
            MemoryVoiceSide::Dialer => &self.shared.to_acceptor,
            MemoryVoiceSide::Acceptor => &self.shared.to_dialer,
        }
    }

    fn incoming(&self) -> &MemoryDatagrams {
        match self.side {
            MemoryVoiceSide::Dialer => &self.shared.to_dialer,
            MemoryVoiceSide::Acceptor => &self.shared.to_acceptor,
        }
    }
}

impl ScopedLink for MemoryVoiceLink {
    fn remote(&self) -> AuthenticatedTransportPeer {
        self.streams.remote()
    }

    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError> {
        self.streams.export_secret(label, context)
    }

    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.streams.open_bi()
    }

    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.streams.accept_bi()
    }

    fn close(&self, code: u32, reason: &[u8]) {
        self.shared.closed.store(true, Ordering::Release);
        self.streams.close(code, reason);
    }

    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        self.streams.closed()
    }
}

impl VoiceLinkTransport for MemoryVoiceLink {
    fn send_datagram(&self, datagram: Vec<u8>) -> Result<(), VoiceLinkDatagramError> {
        if self.shared.closed.load(Ordering::Acquire) {
            return Err(VoiceLinkDatagramError::Closed);
        }
        if datagram.len() > MEMORY_VOICE_LINK_DATAGRAM_BYTES {
            return Err(VoiceLinkDatagramError::TooLarge);
        }
        match self.outgoing().sender.try_send(datagram) {
            // A full queue drops the datagram, as a congested path would.
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(VoiceLinkDatagramError::Closed),
        }
    }

    fn read_datagram(&self) -> ScopedLinkFuture<'_, Result<Vec<u8>, ScopedLinkError>> {
        Box::pin(async move {
            let mut receiver = self.incoming().receiver.lock().await;
            tokio::select! {
                biased;
                datagram = receiver.recv() => datagram.ok_or(ScopedLinkError::Closed { code: 0 }),
                closed = self.streams.closed() => {
                    Err(ScopedLinkError::Closed { code: closed.code })
                }
            }
        })
    }

    fn max_datagram_size(&self) -> Option<usize> {
        Some(MEMORY_VOICE_LINK_DATAGRAM_BYTES)
    }

    fn path(&self) -> watch::Receiver<HubTransportPath> {
        self.shared.path.subscribe()
    }
}
