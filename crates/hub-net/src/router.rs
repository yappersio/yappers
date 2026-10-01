use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hub_core::{
    ALPN_ACCOUNT_RECOVERY, ALPN_BYTE_STREAM, ALPN_DEVICE_CATALOG, ALPN_DEVICE_SYNC,
    ALPN_FRIEND_PACKET, ALPN_FRIEND_REQUEST, ALPN_LIVE_AUDIO, ALPN_MAILBOX, ALPN_MANIFEST_REFRESH,
    ALPN_PAIRING, ALPN_PEER_GOVERNANCE, ALPN_VOICE_LINK,
};
use iroh::{
    Endpoint,
    endpoint::{Accepting, Connection, IncomingAddr},
    protocol::{DynProtocolHandler, IncomingFilterOutcome, ProtocolHandler, Router, RouterBuilder},
};
use tokio::time::timeout;

use crate::{
    AuthorityTransferResources, BlobProtocol, HubConnection, HubConnectionEvent,
    HubConnectionEvents, ProtocolResourceError, ProtocolRuntime,
    voice_link::IrohVoiceLinkAcceptHandler,
};

const HANDSHAKE_ADMISSION_WINDOW: Duration = Duration::from_secs(1);
const VALIDATED_HANDSHAKES_PER_WINDOW: usize = 16;
// Direct peers behind one NAT (and hermetic multi-process clients on loopback)
// share an IP load-shedding key. Reserve global capacity for other sources,
// while allowing one legitimate source to fan out across Hub's independent
// account, content and scoped room protocols without deterministic starvation.
const VALIDATED_HANDSHAKES_RESERVED_FOR_OTHER_SOURCES: usize = 4;
const VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW: usize =
    VALIDATED_HANDSHAKES_PER_WINDOW - VALIDATED_HANDSHAKES_RESERVED_FOR_OTHER_SOURCES;

/// Versioned protocols owned by the Hub application.
///
/// The retired legacy room protocols (room live, sync, join, bootstrap,
/// sibling bootstrap, terminal governance and its acceptance, and Space blob
/// preflight) have no variant; their ALPNs stay reserved and are never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HubProtocol {
    FriendRequest,
    FriendPacket,
    DeviceSync,
    Pairing,
    Mailbox,
    DeviceCatalog,
    PeerGovernance,
    ManifestRefresh,
    ByteStream,
    LiveAudio,
    AccountRecovery,
}

impl HubProtocol {
    #[must_use]
    pub const fn alpn(self) -> &'static [u8] {
        match self {
            Self::FriendRequest => ALPN_FRIEND_REQUEST,
            Self::FriendPacket => ALPN_FRIEND_PACKET,
            Self::DeviceSync => ALPN_DEVICE_SYNC,
            Self::Pairing => ALPN_PAIRING,
            Self::Mailbox => ALPN_MAILBOX,
            Self::DeviceCatalog => ALPN_DEVICE_CATALOG,
            Self::PeerGovernance => ALPN_PEER_GOVERNANCE,
            Self::ManifestRefresh => ALPN_MANIFEST_REFRESH,
            Self::ByteStream => ALPN_BYTE_STREAM,
            Self::LiveAudio => ALPN_LIVE_AUDIO,
            Self::AccountRecovery => ALPN_ACCOUNT_RECOVERY,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FriendRequest => "friend-request",
            Self::FriendPacket => "friend-packet",
            Self::DeviceSync => "device-sync",
            Self::Pairing => "pairing",
            Self::Mailbox => "mailbox",
            Self::DeviceCatalog => "device-catalog",
            Self::PeerGovernance => "peer-governance",
            Self::ManifestRefresh => "manifest-refresh",
            Self::ByteStream => "byte-stream",
            Self::LiveAudio => "live-audio",
            Self::AccountRecovery => "account-recovery",
        }
    }
}

/// Restricts Iroh Router registration to known, versioned Hub protocols.
#[derive(Debug)]
pub struct HubRouterBuilder {
    inner: RouterBuilder,
    local_endpoint_id: iroh::EndpointId,
    protocols: HashSet<HubProtocol>,
    blobs_registered: bool,
    raw_protocols: HashSet<&'static [u8]>,
    voice_link_registered: bool,
    connection_events: Option<HubConnectionEvents>,
    authority_transfer_resources: AuthorityTransferResources,
}

impl HubRouterBuilder {
    #[must_use]
    pub fn new(endpoint: Endpoint) -> Self {
        let admission = Arc::new(Mutex::new(HandshakeAdmission::new(Instant::now())));
        let local_endpoint_id = endpoint.id();
        Self {
            // No stateless Retry: its token is bound to the address an Initial came from, and
            // iroh 1.3's multipath moves a peer between the relay and a direct path while it
            // connects -- a second connection right after the first found a direct path failed
            // with "invalid Retry Token" (device pairing on one LAN, 2026-09-30). QUIC's own
            // anti-amplification limit covers an unvalidated address, and the admission below
            // bounds handshakes per source.
            inner: Router::builder(endpoint).incoming_filter(Arc::new(move |incoming| {
                if admission
                    .lock()
                    .map(|mut admission| {
                        admission.allow_at(Instant::now(), HandshakeSource::from_incoming(incoming))
                    })
                    .unwrap_or(false)
                {
                    IncomingFilterOutcome::Accept
                } else {
                    IncomingFilterOutcome::Ignore
                }
            })),
            local_endpoint_id,
            protocols: HashSet::new(),
            blobs_registered: false,
            raw_protocols: HashSet::new(),
            voice_link_registered: false,
            connection_events: None,
            authority_transfer_resources: AuthorityTransferResources::default(),
        }
    }

    #[must_use]
    pub fn with_connection_events(mut self, connection_events: HubConnectionEvents) -> Self {
        self.connection_events = Some(connection_events);
        self
    }

    /// Replaces router-wide retained-byte admission for inbound authority pages.
    #[must_use]
    pub fn with_authority_transfer_resources(
        mut self,
        authority_transfer_resources: AuthorityTransferResources,
    ) -> Self {
        self.authority_transfer_resources = authority_transfer_resources;
        self
    }

    fn accept(
        mut self,
        protocol: HubProtocol,
        handler: impl Into<Box<dyn DynProtocolHandler>>,
    ) -> Result<Self, HubRouterBuildError> {
        if !self.protocols.insert(protocol) {
            return Err(HubRouterBuildError::DuplicateProtocol(protocol));
        }
        self.inner = self.inner.accept(protocol.alpn(), handler);
        Ok(self)
    }

    pub fn accept_handler(
        self,
        protocol: HubProtocol,
        handler: impl HubProtocolHandler,
    ) -> Result<Self, HubRouterBuildError> {
        let connection_events = self.connection_events.clone();
        let local_endpoint_id = self.local_endpoint_id;
        let authority_transfer_resources = self.authority_transfer_resources.clone();
        self.accept(
            protocol,
            BoundedProtocolHandler::new(
                protocol,
                local_endpoint_id,
                handler,
                connection_events,
                authority_transfer_resources,
            ),
        )
    }

    pub fn accept_blob_protocol(
        mut self,
        handler: BlobProtocol,
    ) -> Result<Self, HubRouterBuildError> {
        if self.blobs_registered {
            return Err(HubRouterBuildError::DuplicateBlobProtocol);
        }
        self.inner = self.inner.accept(iroh_blobs::ALPN, handler);
        self.blobs_registered = true;
        Ok(self)
    }

    /// Registers a raw ALPN handler directly on the shared production
    /// router, bypassing the [`HubProtocol`] registry and
    /// [`BoundedProtocolHandler`]'s `HubConnection` wrapping entirely.
    /// For a protocol that already carries its own connection- and
    /// session-level admission (the scoped room session transport and,
    /// test round 1 T8, the join preview beside it, `hub-app`'s
    /// `scoped_room` module, each via
    /// [`crate::scoped_link::IrohScopedAcceptHandler::channel`]) and needs
    /// the bare Iroh connection rather than a resource-bounded
    /// `HubConnection`. One registration per ALPN, tracked independently of
    /// the [`HubProtocol`] set.
    pub fn accept_raw(
        mut self,
        alpn: &'static [u8],
        handler: impl Into<Box<dyn DynProtocolHandler>>,
    ) -> Result<Self, HubRouterBuildError> {
        if !self.raw_protocols.insert(alpn) {
            return Err(HubRouterBuildError::DuplicateRawProtocol);
        }
        self.inner = self.inner.accept(alpn, handler);
        Ok(self)
    }

    /// Registers the voice link ALPN (plan milestone M12) on the shared
    /// production router. Like [`Self::accept_raw`], it hands the handler the
    /// bare Iroh connection: a voice link lives as long as its participants
    /// stay in the channel, holds its own per-device link cap
    /// ([`crate::voice_link::VoiceLinkCapacity`]) and needs the connection's
    /// datagrams and path. One registration per builder.
    pub fn accept_voice_link(
        mut self,
        handler: IrohVoiceLinkAcceptHandler,
    ) -> Result<Self, HubRouterBuildError> {
        if self.voice_link_registered {
            return Err(HubRouterBuildError::DuplicateVoiceLinkProtocol);
        }
        self.inner = self.inner.accept(ALPN_VOICE_LINK, handler);
        self.voice_link_registered = true;
        Ok(self)
    }

    pub fn spawn(self) -> Result<Router, HubRouterBuildError> {
        if self.protocols.is_empty()
            && !self.blobs_registered
            && self.raw_protocols.is_empty()
            && !self.voice_link_registered
        {
            return Err(HubRouterBuildError::EmptyRegistry);
        }
        Ok(self.inner.spawn())
    }
}

#[derive(Debug)]
struct BoundedProtocolHandler<H> {
    inner: H,
    local_endpoint_id: iroh::EndpointId,
    runtime: ProtocolRuntime,
    protocol: HubProtocol,
    connection_events: Option<HubConnectionEvents>,
    authority_transfer_resources: AuthorityTransferResources,
}

#[derive(Debug, thiserror::Error)]
#[error(
    "Hub {protocol:?} TLS acceptance at {local_endpoint_id} failed before application dispatch: {source}"
)]
struct ProtocolAcceptFailure {
    protocol: HubProtocol,
    local_endpoint_id: iroh::EndpointId,
    #[source]
    source: iroh::protocol::AcceptError,
}

impl<H> BoundedProtocolHandler<H> {
    fn new(
        protocol: HubProtocol,
        local_endpoint_id: iroh::EndpointId,
        inner: H,
        connection_events: Option<HubConnectionEvents>,
        authority_transfer_resources: AuthorityTransferResources,
    ) -> Self {
        Self {
            inner,
            local_endpoint_id,
            runtime: ProtocolRuntime::new(crate::ProtocolLimits::for_protocol(protocol)),
            protocol,
            connection_events,
            authority_transfer_resources,
        }
    }
}

impl<H: HubProtocolHandler> ProtocolHandler for BoundedProtocolHandler<H> {
    async fn on_accepting(
        &self,
        accepting: Accepting,
    ) -> Result<Connection, iroh::protocol::AcceptError> {
        let result = timeout(self.runtime.limits().post_alpn_accept_timeout, accepting)
            .await
            .map_err(|_| {
                iroh::protocol::AcceptError::from_err(ProtocolResourceError::AcceptTimeout)
            })
            .and_then(|result| result.map_err(iroh::protocol::AcceptError::from_err));
        result.map_err(|source| {
            iroh::protocol::AcceptError::from_err(ProtocolAcceptFailure {
                protocol: self.protocol,
                local_endpoint_id: self.local_endpoint_id,
                source,
            })
        })
    }

    async fn accept(&self, connection: Connection) -> Result<(), iroh::protocol::AcceptError> {
        let permit = self
            .runtime
            .try_acquire_inbound_connection(connection.remote_id())
            .map_err(iroh::protocol::AcceptError::from_err)?;
        connection.set_max_concurrent_bi_streams(iroh::endpoint::VarInt::from_u32(
            self.runtime.limits().max_bi_streams as u32,
        ));
        connection.set_max_concurrent_uni_streams(iroh::endpoint::VarInt::from_u32(
            self.runtime.limits().max_uni_streams as u32,
        ));
        if let Some(events) = &self.connection_events {
            events.emit(HubConnectionEvent::ConnectionEstablished {
                remote_id: connection.remote_id(),
                protocol: self.protocol,
            });
        }
        let connection = HubConnection::new(
            connection,
            self.local_endpoint_id,
            self.runtime.clone(),
            permit,
            self.authority_transfer_resources.clone(),
        );
        if let Some(handler_timeout) = self.runtime.limits().handler_timeout {
            timeout(handler_timeout, self.inner.accept(connection))
                .await
                .map_err(|_| {
                    iroh::protocol::AcceptError::from_err(ProtocolResourceError::ConnectionTimeout)
                })?
        } else {
            self.inner.accept(connection).await
        }
    }

    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

/// Handler contract exposing only resource-bounded Hub connections.
pub trait HubProtocolHandler: Send + Sync + std::fmt::Debug + 'static {
    fn accept(
        &self,
        connection: HubConnection,
    ) -> impl Future<Output = Result<(), iroh::protocol::AcceptError>> + Send;

    fn shutdown(&self) -> impl Future<Output = ()> + Send {
        async move {}
    }
}

impl<T: HubProtocolHandler> HubProtocolHandler for Arc<T> {
    async fn accept(&self, connection: HubConnection) -> Result<(), iroh::protocol::AcceptError> {
        self.as_ref().accept(connection).await
    }

    async fn shutdown(&self) {
        self.as_ref().shutdown().await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubRouterBuildError {
    EmptyRegistry,
    DuplicateProtocol(HubProtocol),
    DuplicateBlobProtocol,
    DuplicateRawProtocol,
    DuplicateVoiceLinkProtocol,
}

impl std::fmt::Display for HubRouterBuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyRegistry => formatter.write_str("at least one Hub protocol is required"),
            Self::DuplicateProtocol(protocol) => {
                write!(formatter, "duplicate Hub protocol: {}", protocol.label())
            }
            Self::DuplicateBlobProtocol => formatter.write_str("duplicate Iroh Blobs protocol"),
            Self::DuplicateRawProtocol => formatter.write_str("duplicate raw ALPN protocol"),
            Self::DuplicateVoiceLinkProtocol => {
                formatter.write_str("duplicate voice link protocol")
            }
        }
    }
}

impl std::error::Error for HubRouterBuildError {}

#[derive(Debug)]
struct HandshakeAdmission {
    window_start: Instant,
    accepted: usize,
    sources: HashMap<HandshakeSource, usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum HandshakeSource {
    // Load-shedding keys only. Neither route hint establishes account authority.
    Ip(std::net::IpAddr),
    Relay(iroh::EndpointId),
}

impl HandshakeSource {
    fn from_incoming(incoming: &iroh::endpoint::Incoming) -> Option<Self> {
        match incoming.remote_addr() {
            IncomingAddr::Ip(address) => Some(Self::Ip(address.ip())),
            IncomingAddr::Relay { endpoint_id, .. } => Some(Self::Relay(endpoint_id)),
            _ => None,
        }
    }
}

impl HandshakeAdmission {
    fn new(now: Instant) -> Self {
        Self {
            window_start: now,
            accepted: 0,
            sources: HashMap::new(),
        }
    }

    fn allow_at(&mut self, now: Instant, source: Option<HandshakeSource>) -> bool {
        if now.saturating_duration_since(self.window_start) >= HANDSHAKE_ADMISSION_WINDOW {
            self.window_start = now;
            self.accepted = 0;
            self.sources.clear();
        }
        if self.accepted >= VALIDATED_HANDSHAKES_PER_WINDOW {
            return false;
        }
        if let Some(source) = source {
            let count = self.sources.entry(source).or_default();
            if *count >= VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
                return false;
            }
            *count += 1;
        }
        self.accepted += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validated_handshake_admission_is_bounded_and_refills() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start);
        for _ in 0..VALIDATED_HANDSHAKES_PER_WINDOW {
            assert!(admission.allow_at(start, None));
        }
        assert!(!admission.allow_at(start, None));
        assert!(admission.allow_at(start + HANDSHAKE_ADMISSION_WINDOW, None));
    }

    #[test]
    fn handshake_admission_keeps_one_source_from_consuming_global_capacity() {
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start);
        let source_a = HandshakeSource::Ip("127.0.0.1".parse().unwrap());
        let source_b = HandshakeSource::Relay(iroh::SecretKey::from_bytes(&[9; 32]).public());

        for _ in 0..VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert!(admission.allow_at(start, Some(source_a)));
        }
        assert!(!admission.allow_at(start, Some(source_a)));
        assert!(admission.allow_at(start, Some(source_b)));
        assert!(admission.sources.len() <= VALIDATED_HANDSHAKES_PER_WINDOW);
    }

    #[test]
    fn handshake_admission_supports_nat_fanout_and_reserves_global_capacity() {
        const PRODUCT_NAT_FANOUT_BURST: usize = 6;
        let start = Instant::now();
        let mut admission = HandshakeAdmission::new(start);
        let nat = HandshakeSource::Ip("127.0.0.1".parse().unwrap());
        let other = HandshakeSource::Relay(iroh::SecretKey::from_bytes(&[7; 32]).public());

        for _ in 0..PRODUCT_NAT_FANOUT_BURST {
            assert!(admission.allow_at(start, Some(nat)));
        }
        for _ in PRODUCT_NAT_FANOUT_BURST..VALIDATED_HANDSHAKES_PER_SOURCE_PER_WINDOW {
            assert!(admission.allow_at(start, Some(nat)));
        }
        assert!(!admission.allow_at(start, Some(nat)));
        for _ in 0..VALIDATED_HANDSHAKES_RESERVED_FOR_OTHER_SOURCES {
            assert!(admission.allow_at(start, Some(other)));
        }
        assert!(!admission.allow_at(start, None));
    }
}
