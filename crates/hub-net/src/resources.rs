use std::{
    collections::HashMap,
    future::Future,
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use hub_core::{
    account_governance::MAX_ACCOUNT_GOVERNANCE_COMPACT_EVIDENCE_BODY_BYTES,
    frame::FRAME_HEADER_LEN,
    hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
    ids::{AccountId, IrohEndpointId as CoreEndpointId},
    limits::{
        ARTIFACT_AUTHORITY_SESSION_BYTES, ROOM_LIVE_INBOUND_SESSIONS_PER_ACCOUNT,
        ROOM_LIVE_INBOUND_SESSIONS_PER_ENDPOINT,
    },
    manifest_authority::{MAX_MANIFEST_AUTHORITY_PAGES, ManifestAuthorityCarrier},
};
use iroh::{Endpoint, EndpointAddr, EndpointId, Watcher};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast};
use tokio::time::{Instant, timeout};

use crate::HubProtocol;
use iroh::endpoint::{Connection, RecvStream, SendStream};

const CONNECTION_EVENT_CAPACITY: usize = 64;
const DEFAULT_PAIRING_PRE_AUTHORIZED_SESSIONS: usize = 2;
const DEFAULT_PAIRING_PRE_AUTHORIZED_SESSIONS_PER_ENDPOINT: usize = 1;
const DEFAULT_PAIRING_PRE_AUTHORIZED_BYTES: usize = 128 * 1024 * 1024;
const DEFAULT_AUTHORITY_TRANSFER_BYTES: usize = ARTIFACT_AUTHORITY_SESSION_BYTES;
pub const ROOM_JOIN_INBOUND_SESSIONS_PER_ACCOUNT: usize = 4;

/// Slowest admitted authority-page transfer rate. This is deliberately below
/// normal relay throughput so valid large account closures have room to finish.
pub const AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND: u64 = 128 * 1024;
/// Fixed scheduling and canonical decode allowance for each admitted page.
pub const AUTHORITY_TRANSFER_PAGE_ALLOWANCE: Duration = Duration::from_secs(1);
/// Finite router ceiling for authority-bearing protocol handlers.
pub const AUTHORITY_TRANSFER_HARD_MAX: Duration = Duration::from_secs(20 * 60);
/// Full artifact-authority session at the admitted minimum transfer rate.
pub const ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX: Duration = Duration::from_secs(36 * 60);
/// Global ceiling for every finite authority exchange.
pub const AUTHORITY_EXCHANGE_GLOBAL_HARD_MAX: Duration = Duration::from_secs(40 * 60);
/// DeviceCatalog maximum covers its full admitted request and response at the
/// production minimum rate, service allowance, and one frame allowance.
pub const DEVICE_CATALOG_EXCHANGE_HARD_MAX: Duration = Duration::from_secs(32 * 60);
/// PeerGovernance maximum covers its full admitted request and response at the
/// production minimum rate, service allowance, and one frame allowance.
pub const PEER_GOVERNANCE_EXCHANGE_HARD_MAX: Duration = Duration::from_secs(28 * 60);
/// Maximum application/service wait inside one authority-bearing exchange.
pub const AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE: Duration = Duration::from_secs(60);
/// Maximum framed authority bytes retained in one direction of an exchange.
pub const AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT: u64 = 128 * 1024 * 1024;
/// Maximum framed artifact-authority bytes in one exchange direction.
///
/// This permits a 128 MiB canonical closure plus page framing; exact
/// request-plus-response accounting remains bounded by the session limit.
pub const ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT: u64 = ARTIFACT_AUTHORITY_SESSION_BYTES as u64;
/// Per-frame deadline for admitted authority pages, including the wire header.
pub const AUTHORITY_PAGE_FRAME_TIMEOUT: Duration = authority_page_frame_timeout_for_body_bytes(
    if MAX_ACCOUNT_GOVERNANCE_COMPACT_EVIDENCE_BODY_BYTES
        > MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES
    {
        MAX_ACCOUNT_GOVERNANCE_COMPACT_EVIDENCE_BODY_BYTES
    } else {
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES
    },
);

const NANOS_PER_SECOND: u64 = 1_000_000_000;

const fn authority_page_frame_timeout_for_body_bytes(body_bytes: usize) -> Duration {
    let wire_bytes = body_bytes.saturating_add(FRAME_HEADER_LEN) as u64;
    let transfer_nanos = wire_bytes
        .saturating_mul(NANOS_PER_SECOND)
        .div_ceil(AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND);
    Duration::from_nanos(
        transfer_nanos.saturating_add(AUTHORITY_TRANSFER_PAGE_ALLOWANCE.as_nanos() as u64),
    )
}

/// Finite deadline parameters for authority-bearing request/response exchanges.
///
/// Production uses [`Default`] unless a protocol has a larger documented hard
/// maximum. Custom values cannot exceed the global service, frame, or hard ceilings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthorityExchangePolicy {
    min_rate_bytes_per_second: u64,
    frame_allowance: Duration,
    service_allowance: Duration,
    hard_max: Duration,
}

impl AuthorityExchangePolicy {
    pub fn production(hard_max: Duration) -> Result<Self, ProtocolResourceError> {
        Self::new(
            AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND,
            AUTHORITY_TRANSFER_PAGE_ALLOWANCE,
            AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE,
            hard_max,
        )
    }

    pub fn new(
        min_rate_bytes_per_second: u64,
        frame_allowance: Duration,
        service_allowance: Duration,
        hard_max: Duration,
    ) -> Result<Self, ProtocolResourceError> {
        if min_rate_bytes_per_second < AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND
            || frame_allowance.is_zero()
            || service_allowance.is_zero()
            || hard_max.is_zero()
            || frame_allowance > AUTHORITY_TRANSFER_PAGE_ALLOWANCE
            || service_allowance > AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE
            || service_allowance > hard_max
            || hard_max > AUTHORITY_EXCHANGE_GLOBAL_HARD_MAX
        {
            return Err(ProtocolResourceError::AuthorityExchangeInvalidPolicy);
        }
        Ok(Self {
            min_rate_bytes_per_second,
            frame_allowance,
            service_allowance,
            hard_max,
        })
    }

    #[must_use]
    pub const fn service_allowance(self) -> Duration {
        self.service_allowance
    }

    pub fn admitted_exchange_duration(
        self,
        wire_bytes: u64,
        byte_limit: u64,
    ) -> Result<Duration, ProtocolResourceError> {
        let duration = self
            .service_allowance
            .checked_add(self.transfer_duration(wire_bytes, byte_limit)?)
            .and_then(|duration| duration.checked_add(self.frame_allowance))
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        self.require_within_hard_max(duration)
    }

    fn transfer_duration(
        self,
        wire_bytes: u64,
        byte_limit: u64,
    ) -> Result<Duration, ProtocolResourceError> {
        if wire_bytes > byte_limit {
            return Err(ProtocolResourceError::AuthorityExchangeByteLimit);
        }
        let nanos = u128::from(wire_bytes)
            .checked_mul(u128::from(NANOS_PER_SECOND))
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?
            .div_ceil(u128::from(self.min_rate_bytes_per_second));
        let nanos = u64::try_from(nanos)
            .map_err(|_| ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        Ok(Duration::from_nanos(nanos))
    }

    fn cumulative_duration(
        self,
        wire_bytes: u64,
        byte_limit: u64,
    ) -> Result<Duration, ProtocolResourceError> {
        let duration = self
            .service_allowance
            .checked_add(self.transfer_duration(wire_bytes, byte_limit)?)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        self.require_within_hard_max(duration)
    }

    fn frame_duration(
        self,
        wire_bytes: u64,
        byte_limit: u64,
    ) -> Result<Duration, ProtocolResourceError> {
        let duration = self
            .transfer_duration(wire_bytes, byte_limit)?
            .checked_add(self.frame_allowance)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        self.require_within_hard_max(duration)
    }

    fn require_within_hard_max(
        self,
        duration: Duration,
    ) -> Result<Duration, ProtocolResourceError> {
        if duration > self.hard_max {
            return Err(ProtocolResourceError::AuthorityExchangeDeadlineLimit);
        }
        Ok(duration)
    }
}

impl Default for AuthorityExchangePolicy {
    fn default() -> Self {
        Self {
            min_rate_bytes_per_second: AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND,
            frame_allowance: AUTHORITY_TRANSFER_PAGE_ALLOWANCE,
            service_allowance: AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE,
            hard_max: AUTHORITY_TRANSFER_HARD_MAX,
        }
    }
}

pub(crate) fn artifact_authority_exchange_policy() -> AuthorityExchangePolicy {
    AuthorityExchangePolicy::production(ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX)
        .expect("artifact authority policy constants satisfy production ceilings")
}

/// One fixed-start authority exchange deadline. Phase deadlines are always
/// derived from `started_at`; receiving another frame never resets the exchange.
#[derive(Clone, Copy, Debug)]
pub struct AuthorityExchangeDeadline {
    policy: AuthorityExchangePolicy,
    started_at: Instant,
    hard_deadline: Instant,
}

impl AuthorityExchangeDeadline {
    pub fn start(policy: AuthorityExchangePolicy) -> Result<Self, ProtocolResourceError> {
        Self::from_start(Instant::now(), policy)
    }

    pub fn from_start(
        started_at: Instant,
        policy: AuthorityExchangePolicy,
    ) -> Result<Self, ProtocolResourceError> {
        let hard_deadline = started_at
            .checked_add(policy.hard_max)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        Ok(Self {
            policy,
            started_at,
            hard_deadline,
        })
    }

    #[must_use]
    pub const fn policy(self) -> AuthorityExchangePolicy {
        self.policy
    }

    #[must_use]
    pub const fn hard_deadline(self) -> Instant {
        self.hard_deadline
    }

    pub fn cumulative_deadline(
        self,
        wire_bytes: u64,
        byte_limit: u64,
    ) -> Result<Instant, ProtocolResourceError> {
        let duration = self.policy.cumulative_duration(wire_bytes, byte_limit)?;
        let deadline = self
            .started_at
            .checked_add(duration)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        Ok(deadline)
    }

    pub fn frame_deadline(
        self,
        now: Instant,
        wire_bytes: u64,
        byte_limit: u64,
        phase_deadline: Instant,
    ) -> Result<Instant, ProtocolResourceError> {
        let duration = self.policy.frame_duration(wire_bytes, byte_limit)?;
        let deadline = now
            .checked_add(duration)
            .ok_or(ProtocolResourceError::AuthorityExchangeArithmeticOverflow)?;
        Ok(deadline.min(phase_deadline).min(self.hard_deadline))
    }
}

/// One successful Hub protocol connection observed by an opted-in process.
/// Routers emit inbound accepts; clients may also emit outbound dials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubConnectionEvent {
    ConnectionEstablished {
        remote_id: EndpointId,
        protocol: HubProtocol,
    },
}

/// Selected Iroh transport path observed for one Hub connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubTransportPath {
    Direct,
    Relay,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HubTransportObservation {
    pub path: HubTransportPath,
    pub direct_ip: Option<IpAddr>,
}

/// Bounded process-local observations for opted-in successful connections.
#[derive(Clone, Debug)]
pub struct HubConnectionEvents {
    sender: broadcast::Sender<HubConnectionEvent>,
}

impl HubConnectionEvents {
    #[must_use]
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(CONNECTION_EVENT_CAPACITY);
        Self { sender }
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<HubConnectionEvent> {
        self.sender.subscribe()
    }

    pub(crate) fn emit(&self, event: HubConnectionEvent) {
        let _ = self.sender.send(event);
    }
}

impl Default for HubConnectionEvents {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns the current address if it differs, otherwise waits for a change.
///
/// The returned future does not borrow or retain the endpoint. It resolves to
/// `None` if the endpoint closes or is dropped before its address changes.
pub fn wait_for_endpoint_addr_change(
    endpoint: &Endpoint,
    observed: EndpointAddr,
) -> impl Future<Output = Option<EndpointAddr>> + Send + use<> {
    let mut watcher = endpoint.watch_addr();
    let closed = endpoint.closed();

    async move {
        let current = watcher.get();
        if current != observed {
            return Some(current);
        }

        closed
            .run_until(async move {
                loop {
                    let current = watcher.updated().await.ok()?;
                    if current != observed {
                        return Some(current);
                    }
                }
            })
            .await
            .flatten()
    }
}

/// Process-local limits for one registered protocol handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtocolLimits {
    pub max_connections: usize,
    pub max_inbound_connections_per_endpoint: usize,
    pub max_streams: usize,
    pub max_bi_streams: usize,
    pub max_uni_streams: usize,
    pub post_alpn_accept_timeout: Duration,
    pub handler_timeout: Option<Duration>,
    pub connection_timeout: Duration,
    pub frame_read_timeout: Duration,
    pub frame_write_timeout: Duration,
}

impl ProtocolLimits {
    #[must_use]
    pub const fn for_protocol(protocol: HubProtocol) -> Self {
        match protocol {
            HubProtocol::FriendRequest => Self::authority_transfer_with_hard_max(
                8,
                2,
                1,
                5,
                125,
                15,
                15,
                ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX,
            ),
            HubProtocol::FriendPacket => Self::authority_transfer_with_hard_max(
                16,
                4,
                4,
                10,
                60,
                15,
                15,
                ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX,
            ),
            HubProtocol::DeviceSync => Self::new(8, 2, 2, 10, 65, 15, 15),
            HubProtocol::Pairing => Self::authority_transfer(8, 2, 2, 10, 120, 15, 15),
            HubProtocol::Mailbox => Self::authority_transfer_with_hard_max(
                16,
                4,
                4,
                10,
                60,
                15,
                15,
                ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX,
            ),
            HubProtocol::DeviceCatalog => Self::authority_transfer_with_hard_max(
                8,
                2,
                1,
                10,
                60,
                15,
                15,
                DEVICE_CATALOG_EXCHANGE_HARD_MAX,
            ),
            HubProtocol::PeerGovernance => Self::authority_transfer_with_hard_max(
                8,
                2,
                1,
                10,
                60,
                15,
                15,
                PEER_GOVERNANCE_EXCHANGE_HARD_MAX,
            ),
            HubProtocol::ManifestRefresh => Self::authority_transfer(8, 2, 1, 10, 60, 15, 15),
            HubProtocol::RoomLive => Self::new_long_lived(32, 4, 32, 5, 15, 15, 5),
            HubProtocol::RoomSync => Self::new(8, 2, 1, 10, 125, 15, 15),
            // Account admission (4 concurrent sessions) happens after the
            // carrier proves its account; endpoint admission is transport-side.
            HubProtocol::RoomJoin => Self::new(64, 2, 1, 30, 30, 30, 30),
            HubProtocol::RoomBootstrap => Self::new(8, 2, 1, 10, 125, 15, 15),
            HubProtocol::RoomSiblingBootstrap => Self::new(8, 2, 1, 10, 125, 15, 15),
            HubProtocol::SpaceBlobPreflight => Self::new(8, 2, 1, 10, 125, 15, 15),
            HubProtocol::RoomTerminalGovernance => Self::new(8, 2, 1, 10, 125, 15, 15),
            HubProtocol::RoomTerminalGovernanceAcceptance => Self::new(8, 2, 1, 10, 30, 15, 15),
            HubProtocol::ByteStream => Self::byte_stream(),
            HubProtocol::LiveAudio => Self::live_audio(),
            HubProtocol::AccountRecovery => Self::new(8, 2, 1, 5, 20, 10, 10),
        }
    }

    #[must_use]
    pub(crate) const fn transport_max_bi_streams(self, protocol: HubProtocol) -> usize {
        match protocol {
            HubProtocol::RoomLive => 8,
            _ => self.max_bi_streams,
        }
    }

    const fn new(
        max_connections: usize,
        max_inbound_connections_per_endpoint: usize,
        max_streams: usize,
        handshake_seconds: u64,
        connection_seconds: u64,
        read_seconds: u64,
        write_seconds: u64,
    ) -> Self {
        Self {
            max_connections,
            max_inbound_connections_per_endpoint,
            max_streams,
            max_bi_streams: max_streams,
            max_uni_streams: 0,
            post_alpn_accept_timeout: Duration::from_secs(handshake_seconds),
            handler_timeout: Some(Duration::from_secs(connection_seconds)),
            connection_timeout: Duration::from_secs(connection_seconds),
            frame_read_timeout: Duration::from_secs(read_seconds),
            frame_write_timeout: Duration::from_secs(write_seconds),
        }
    }

    const fn new_long_lived(
        max_connections: usize,
        max_inbound_connections_per_endpoint: usize,
        max_streams: usize,
        handshake_seconds: u64,
        connection_seconds: u64,
        read_seconds: u64,
        write_seconds: u64,
    ) -> Self {
        let mut limits = Self::new(
            max_connections,
            max_inbound_connections_per_endpoint,
            max_streams,
            handshake_seconds,
            connection_seconds,
            read_seconds,
            write_seconds,
        );
        limits.handler_timeout = None;
        limits
    }

    const fn authority_transfer(
        max_connections: usize,
        max_inbound_connections_per_endpoint: usize,
        max_streams: usize,
        handshake_seconds: u64,
        connection_seconds: u64,
        read_seconds: u64,
        write_seconds: u64,
    ) -> Self {
        Self::authority_transfer_with_hard_max(
            max_connections,
            max_inbound_connections_per_endpoint,
            max_streams,
            handshake_seconds,
            connection_seconds,
            read_seconds,
            write_seconds,
            AUTHORITY_TRANSFER_HARD_MAX,
        )
    }

    #[allow(clippy::too_many_arguments)]
    const fn authority_transfer_with_hard_max(
        max_connections: usize,
        max_inbound_connections_per_endpoint: usize,
        max_streams: usize,
        handshake_seconds: u64,
        connection_seconds: u64,
        read_seconds: u64,
        write_seconds: u64,
        hard_max: Duration,
    ) -> Self {
        let mut limits = Self::new(
            max_connections,
            max_inbound_connections_per_endpoint,
            max_streams,
            handshake_seconds,
            connection_seconds,
            read_seconds,
            write_seconds,
        );
        limits.handler_timeout = Some(hard_max);
        limits
    }

    const fn byte_stream() -> Self {
        let mut limits = Self::new_long_lived(64, 4, 128, 10, 1_800, 60, 60);
        limits.max_bi_streams = 2;
        limits.max_uni_streams = 1;
        limits
    }

    const fn live_audio() -> Self {
        let mut limits = Self::new_long_lived(16, 2, 16, 10, 7_200, 10, 10);
        limits.max_bi_streams = 1;
        limits.max_uni_streams = 0;
        limits
    }
}

/// Absolute exchange budget after a valid authority carrier was admitted.
///
/// Inline carriers retain `connection_timeout`. Paged carriers add transfer
/// time for exact committed closure bytes plus one bounded allowance for every
/// page that commitment can admit, then clamp to the finite router ceiling.
#[must_use]
pub fn manifest_authority_exchange_timeout(
    limits: ProtocolLimits,
    authority: &ManifestAuthorityCarrier,
) -> Duration {
    if !authority.requires_pages() {
        return limits.connection_timeout;
    }

    let commitment = &authority.binding.unsigned.commitment;
    let bytes = u64::from(commitment.aggregate_closure_byte_count);
    let transfer_seconds = bytes.div_ceil(AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND);
    let page_count = usize::min(
        MAX_MANIFEST_AUTHORITY_PAGES,
        commitment.operation_count as usize,
    ) as u64;
    let page_seconds = AUTHORITY_TRANSFER_PAGE_ALLOWANCE
        .as_secs()
        .saturating_mul(page_count);
    limits
        .connection_timeout
        .saturating_add(Duration::from_secs(
            transfer_seconds.saturating_add(page_seconds),
        ))
        .min(AUTHORITY_TRANSFER_HARD_MAX)
}

#[derive(Clone, Debug)]
pub struct ProtocolRuntime {
    limits: ProtocolLimits,
    connections: Arc<Semaphore>,
    inbound_connections: Arc<Mutex<HashMap<EndpointId, usize>>>,
    streams: Arc<Semaphore>,
}

impl ProtocolRuntime {
    #[must_use]
    pub fn new(limits: ProtocolLimits) -> Self {
        Self {
            limits,
            connections: Arc::new(Semaphore::new(limits.max_connections)),
            inbound_connections: Arc::new(Mutex::new(HashMap::new())),
            streams: Arc::new(Semaphore::new(limits.max_streams)),
        }
    }

    #[must_use]
    pub const fn limits(&self) -> ProtocolLimits {
        self.limits
    }

    pub fn try_acquire_connection(&self) -> Result<OwnedSemaphorePermit, ProtocolResourceError> {
        self.connections
            .clone()
            .try_acquire_owned()
            .map_err(|_| ProtocolResourceError::ConnectionLimit)
    }

    /// Acquires bounded inbound capacity after Iroh authenticated `remote_id`.
    pub fn try_acquire_inbound_connection(
        &self,
        endpoint_id: EndpointId,
    ) -> Result<InboundConnectionPermit, ProtocolResourceError> {
        let connection = self.try_acquire_connection()?;
        let mut counts = self
            .inbound_connections
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let count = counts.entry(endpoint_id).or_default();
        if *count >= self.limits.max_inbound_connections_per_endpoint {
            return Err(ProtocolResourceError::EndpointConnectionLimit);
        }
        *count += 1;
        drop(counts);
        Ok(InboundConnectionPermit {
            _connection: connection,
            endpoint_id,
            inbound_connections: self.inbound_connections.clone(),
        })
    }

    pub fn try_acquire_stream(&self) -> Result<OwnedSemaphorePermit, ProtocolResourceError> {
        self.streams
            .clone()
            .try_acquire_owned()
            .map_err(|_| ProtocolResourceError::StreamLimit)
    }
}

#[cfg(test)]
mod protocol_runtime_tests {
    use super::*;

    #[test]
    fn room_live_stream_limit_is_shared_and_bounded_at_thirty_two() {
        let runtime = ProtocolRuntime::new(ProtocolLimits::for_protocol(HubProtocol::RoomLive));
        let clone = runtime.clone();
        let mut permits = Vec::new();
        for index in 0..32 {
            permits.push(if index % 2 == 0 {
                runtime.try_acquire_stream().unwrap()
            } else {
                clone.try_acquire_stream().unwrap()
            });
        }
        assert_eq!(
            clone.try_acquire_stream().unwrap_err(),
            ProtocolResourceError::StreamLimit
        );
        drop(permits.pop());
        assert!(runtime.try_acquire_stream().is_ok());
    }
}

/// RAII admission for one authenticated inbound connection.
#[derive(Debug)]
pub struct InboundConnectionPermit {
    _connection: OwnedSemaphorePermit,
    endpoint_id: EndpointId,
    inbound_connections: Arc<Mutex<HashMap<EndpointId, usize>>>,
}

impl Drop for InboundConnectionPermit {
    fn drop(&mut self) {
        let mut counts = self
            .inbound_connections
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        decrement_count(&mut counts, self.endpoint_id);
    }
}

/// Two-stage admission for authenticated inbound room-live sessions.
#[derive(Clone, Debug)]
pub struct RoomLiveInboundSessions {
    inner: Arc<Mutex<RoomLiveInboundSessionCounts>>,
    max_per_endpoint: usize,
    max_per_account: usize,
}

impl RoomLiveInboundSessions {
    #[must_use]
    pub fn new(max_per_endpoint: usize, max_per_account: usize) -> Self {
        assert!(
            max_per_endpoint > 0,
            "endpoint session limit must be nonzero"
        );
        assert!(max_per_account > 0, "account session limit must be nonzero");
        Self {
            inner: Arc::new(Mutex::new(RoomLiveInboundSessionCounts::default())),
            max_per_endpoint,
            max_per_account,
        }
    }

    pub fn try_acquire_endpoint(
        &self,
        endpoint_id: CoreEndpointId,
    ) -> Result<RoomLiveEndpointSessionPermit, ProtocolResourceError> {
        let mut counts = self.counts();
        let count = counts.by_endpoint.entry(endpoint_id).or_default();
        if *count >= self.max_per_endpoint {
            return Err(ProtocolResourceError::RoomLiveEndpointSessionLimit);
        }
        *count += 1;
        drop(counts);
        Ok(RoomLiveEndpointSessionPermit {
            sessions: self.clone(),
            endpoint_id,
        })
    }

    fn counts(&self) -> MutexGuard<'_, RoomLiveInboundSessionCounts> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Default for RoomLiveInboundSessions {
    fn default() -> Self {
        Self::new(
            ROOM_LIVE_INBOUND_SESSIONS_PER_ENDPOINT,
            ROOM_LIVE_INBOUND_SESSIONS_PER_ACCOUNT,
        )
    }
}

#[derive(Debug, Default)]
struct RoomLiveInboundSessionCounts {
    by_endpoint: HashMap<CoreEndpointId, usize>,
    by_account: HashMap<AccountId, usize>,
}

#[derive(Debug)]
pub struct RoomLiveEndpointSessionPermit {
    sessions: RoomLiveInboundSessions,
    endpoint_id: CoreEndpointId,
}

impl RoomLiveEndpointSessionPermit {
    pub fn try_acquire_account(
        self,
        account_id: AccountId,
    ) -> Result<RoomLiveSessionPermit, ProtocolResourceError> {
        let mut counts = self.sessions.counts();
        let count = counts.by_account.entry(account_id).or_default();
        if *count >= self.sessions.max_per_account {
            return Err(ProtocolResourceError::RoomLiveAccountSessionLimit);
        }
        *count += 1;
        drop(counts);
        Ok(RoomLiveSessionPermit {
            endpoint: self,
            account_id,
        })
    }
}

impl Drop for RoomLiveEndpointSessionPermit {
    fn drop(&mut self) {
        let mut counts = self.sessions.counts();
        decrement_count(&mut counts.by_endpoint, self.endpoint_id);
    }
}

#[derive(Debug)]
pub struct RoomLiveSessionPermit {
    endpoint: RoomLiveEndpointSessionPermit,
    account_id: AccountId,
}

/// Process-local admission and retained-byte budget for pairing authority pages.
///
/// A session enters only after application pre-authorization accepted its QR
/// transcript. Page bytes retain permits until application proof validation
/// completes or the connection closes.
#[derive(Clone, Debug)]
pub struct PairingPreAuthorizationResources {
    inner: Arc<Mutex<PairingPreAuthorizationCounts>>,
    bytes: Arc<Semaphore>,
    max_sessions: usize,
    max_per_endpoint: usize,
}

impl PairingPreAuthorizationResources {
    #[must_use]
    pub fn new(max_sessions: usize, max_per_endpoint: usize, max_bytes: usize) -> Self {
        assert!(max_sessions > 0, "pairing session limit must be nonzero");
        assert!(
            max_per_endpoint > 0,
            "pairing endpoint session limit must be nonzero"
        );
        assert!(
            max_bytes > 0 && max_bytes <= u32::MAX as usize,
            "invalid pairing byte budget"
        );
        Self {
            inner: Arc::new(Mutex::new(PairingPreAuthorizationCounts::default())),
            bytes: Arc::new(Semaphore::new(max_bytes)),
            max_sessions,
            max_per_endpoint,
        }
    }

    pub fn try_acquire(
        &self,
        endpoint_id: CoreEndpointId,
    ) -> Result<PairingPreAuthorizationSessionPermit, ProtocolResourceError> {
        let mut counts = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if counts.total >= self.max_sessions {
            return Err(ProtocolResourceError::PairingPreAuthorizationSessionLimit);
        }
        if counts
            .by_endpoint
            .get(&endpoint_id)
            .is_some_and(|count| *count >= self.max_per_endpoint)
        {
            return Err(ProtocolResourceError::PairingPreAuthorizationEndpointLimit);
        }
        counts.total += 1;
        *counts.by_endpoint.entry(endpoint_id).or_default() += 1;
        drop(counts);
        Ok(PairingPreAuthorizationSessionPermit {
            resources: self.clone(),
            endpoint_id,
            _bytes: Vec::new(),
        })
    }
}

impl Default for PairingPreAuthorizationResources {
    fn default() -> Self {
        Self::new(
            DEFAULT_PAIRING_PRE_AUTHORIZED_SESSIONS,
            DEFAULT_PAIRING_PRE_AUTHORIZED_SESSIONS_PER_ENDPOINT,
            DEFAULT_PAIRING_PRE_AUTHORIZED_BYTES,
        )
    }
}

#[derive(Debug, Default)]
struct PairingPreAuthorizationCounts {
    total: usize,
    by_endpoint: HashMap<CoreEndpointId, usize>,
}

/// RAII lease for one admitted pairing transcript and its retained authority pages.
#[derive(Debug)]
pub struct PairingPreAuthorizationSessionPermit {
    resources: PairingPreAuthorizationResources,
    endpoint_id: CoreEndpointId,
    _bytes: Vec<OwnedSemaphorePermit>,
}

/// Process-wide retained-byte admission for inbound paged manifest authority.
///
/// A router owns one instance and shares it between authority-bearing ALPN
/// handlers. Each transfer lease keeps its page bytes reserved until the
/// handler has finished using the decoded authority.
#[derive(Clone, Debug)]
pub struct AuthorityTransferResources {
    bytes: Arc<Semaphore>,
}

impl AuthorityTransferResources {
    #[must_use]
    pub fn new(max_bytes: usize) -> Self {
        assert!(
            max_bytes > 0 && max_bytes <= u32::MAX as usize,
            "invalid authority transfer byte budget"
        );
        Self {
            bytes: Arc::new(Semaphore::new(max_bytes)),
        }
    }

    #[must_use]
    pub fn begin_transfer(&self) -> AuthorityTransferPermit {
        AuthorityTransferPermit {
            resources: self.clone(),
            retained_bytes: 0,
            _bytes: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn available_bytes(&self) -> usize {
        self.bytes.available_permits()
    }
}

impl Default for AuthorityTransferResources {
    fn default() -> Self {
        Self::new(DEFAULT_AUTHORITY_TRANSFER_BYTES)
    }
}

/// RAII retained-byte lease for one inbound authority transfer.
#[derive(Debug)]
pub struct AuthorityTransferPermit {
    resources: AuthorityTransferResources,
    retained_bytes: usize,
    _bytes: Vec<OwnedSemaphorePermit>,
}

impl AuthorityTransferPermit {
    /// Reserves the already-declared complete frame size before body allocation.
    pub fn reserve_frame_bytes(&mut self, bytes: usize) -> Result<(), ProtocolResourceError> {
        let retained_bytes = self
            .retained_bytes
            .checked_add(bytes)
            .ok_or(ProtocolResourceError::AuthorityTransferByteLimit)?;
        if u64::try_from(retained_bytes)
            .ok()
            .filter(|total| *total <= ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT)
            .is_none()
        {
            return Err(ProtocolResourceError::AuthorityTransferByteLimit);
        }
        let permits = u32::try_from(bytes)
            .ok()
            .filter(|permits| *permits > 0)
            .ok_or(ProtocolResourceError::AuthorityTransferByteLimit)?;
        let permit = self
            .resources
            .bytes
            .clone()
            .try_acquire_many_owned(permits)
            .map_err(|_| ProtocolResourceError::AuthorityTransferByteLimit)?;
        self._bytes.push(permit);
        self.retained_bytes = retained_bytes;
        Ok(())
    }
}

impl PairingPreAuthorizationSessionPermit {
    pub fn reserve_page_bytes(&mut self, bytes: usize) -> Result<(), ProtocolResourceError> {
        let permits = u32::try_from(bytes)
            .ok()
            .filter(|permits| *permits > 0)
            .ok_or(ProtocolResourceError::PairingPreAuthorizationByteLimit)?;
        let permit = self
            .resources
            .bytes
            .clone()
            .try_acquire_many_owned(permits)
            .map_err(|_| ProtocolResourceError::PairingPreAuthorizationByteLimit)?;
        self._bytes.push(permit);
        Ok(())
    }
}

impl Drop for PairingPreAuthorizationSessionPermit {
    fn drop(&mut self) {
        let mut counts = self
            .resources
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        counts.total = counts.total.saturating_sub(1);
        decrement_count(&mut counts.by_endpoint, self.endpoint_id);
    }
}

impl Drop for RoomLiveSessionPermit {
    fn drop(&mut self) {
        let mut counts = self.endpoint.sessions.counts();
        decrement_count(&mut counts.by_account, self.account_id);
    }
}

fn decrement_count<K: Eq + std::hash::Hash + Copy>(counts: &mut HashMap<K, usize>, key: K) {
    let remove = match counts.get_mut(&key) {
        Some(count) => {
            debug_assert!(*count > 0, "room-live session count underflow");
            *count = count.saturating_sub(1);
            *count == 0
        }
        None => {
            debug_assert!(false, "room-live session permit missing its count");
            false
        }
    };
    if remove {
        counts.remove(&key);
    }
}

#[cfg(test)]
mod pairing_pre_authorization_tests {
    use hub_core::ids::IrohEndpointId;

    use super::{PairingPreAuthorizationResources, ProtocolResourceError};

    #[test]
    fn pairing_pre_authorization_rejects_endpoint_and_global_session_overflow() {
        let resources = PairingPreAuthorizationResources::new(2, 1, 8);
        let first = resources
            .try_acquire(IrohEndpointId::from_bytes([1; 32]))
            .unwrap();
        assert!(matches!(
            resources.try_acquire(IrohEndpointId::from_bytes([1; 32])),
            Err(ProtocolResourceError::PairingPreAuthorizationEndpointLimit)
        ));
        let second = resources
            .try_acquire(IrohEndpointId::from_bytes([2; 32]))
            .unwrap();
        assert!(matches!(
            resources.try_acquire(IrohEndpointId::from_bytes([3; 32])),
            Err(ProtocolResourceError::PairingPreAuthorizationSessionLimit)
        ));
        drop(first);
        drop(second);
        assert!(
            resources
                .try_acquire(IrohEndpointId::from_bytes([1; 32]))
                .is_ok()
        );
    }

    #[test]
    fn pairing_pre_authorization_reclaims_global_page_bytes() {
        let resources = PairingPreAuthorizationResources::new(2, 1, 4);
        let mut first = resources
            .try_acquire(IrohEndpointId::from_bytes([1; 32]))
            .unwrap();
        let mut second = resources
            .try_acquire(IrohEndpointId::from_bytes([2; 32]))
            .unwrap();
        first.reserve_page_bytes(3).unwrap();
        assert!(matches!(
            second.reserve_page_bytes(2),
            Err(ProtocolResourceError::PairingPreAuthorizationByteLimit)
        ));
        drop(first);
        second.reserve_page_bytes(2).unwrap();
    }
}

#[cfg(test)]
mod authority_transfer_resource_tests {
    use super::{
        ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT, AuthorityTransferResources, ProtocolResourceError,
    };

    #[test]
    fn default_shared_budget_admits_one_maximum_artifact_transfer() {
        let resources = AuthorityTransferResources::default();
        let mut transfer = resources.begin_transfer();
        transfer
            .reserve_frame_bytes(usize::try_from(ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT).unwrap())
            .unwrap();
    }

    #[test]
    fn shared_budget_covers_mixed_authority_protocol_transfers() {
        let resources = AuthorityTransferResources::new(24);
        let mut friend_request = resources.begin_transfer();
        let mut friend_packet = resources.begin_transfer();
        let mut device_catalog = resources.begin_transfer();
        let mut peer_governance = resources.begin_transfer();

        friend_request.reserve_frame_bytes(6).unwrap();
        friend_packet.reserve_frame_bytes(6).unwrap();
        device_catalog.reserve_frame_bytes(6).unwrap();
        peer_governance.reserve_frame_bytes(6).unwrap();
        assert_eq!(resources.available_bytes(), 0);
        assert!(matches!(
            friend_request.reserve_frame_bytes(1),
            Err(ProtocolResourceError::AuthorityTransferByteLimit)
        ));

        drop(peer_governance);
        assert_eq!(resources.available_bytes(), 6);
        friend_request.reserve_frame_bytes(6).unwrap();
        assert_eq!(resources.available_bytes(), 0);
    }

    #[test]
    fn authority_transfer_boundary_overflow_and_drop_restore_capacity() {
        let resources = AuthorityTransferResources::new(8);
        let mut transfer = resources.begin_transfer();
        transfer.reserve_frame_bytes(8).unwrap();
        assert!(matches!(
            transfer.reserve_frame_bytes(1),
            Err(ProtocolResourceError::AuthorityTransferByteLimit)
        ));
        assert_eq!(resources.available_bytes(), 0);
        drop(transfer);
        assert_eq!(resources.available_bytes(), 8);

        let inline_authority = resources.begin_transfer();
        assert_eq!(resources.available_bytes(), 8);
        drop(inline_authority);
        assert_eq!(resources.available_bytes(), 8);
    }
}

#[cfg(test)]
mod authority_transfer_tests {
    use std::time::Duration;

    use hub_core::{
        governance::GovernanceRefs,
        ids::{
            AccountId, DeviceId, GovernanceOpId, ManifestAuthorityBindingId, ManifestId, PacketId,
        },
        manifest::ManifestProofBytes,
        manifest_authority::{
            ManifestAuthorityBinding, ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
            ManifestAuthorityCommitment, ManifestAuthoritySubject,
        },
        wire::{Ed25519Signature, WireVersion},
    };

    use crate::HubProtocol;

    use super::{
        ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX, AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT,
        AUTHORITY_EXCHANGE_GLOBAL_HARD_MAX, AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE,
        AUTHORITY_PAGE_FRAME_TIMEOUT, AUTHORITY_TRANSFER_HARD_MAX,
        AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND, AUTHORITY_TRANSFER_PAGE_ALLOWANCE,
        AuthorityExchangePolicy, DEVICE_CATALOG_EXCHANGE_HARD_MAX,
        PEER_GOVERNANCE_EXCHANGE_HARD_MAX, ProtocolLimits, ProtocolResourceError,
        ROOM_JOIN_INBOUND_SESSIONS_PER_ACCOUNT, RoomJoinAccountSessions,
        authority_page_frame_timeout_for_body_bytes, manifest_authority_exchange_timeout,
    };

    fn authority(
        operation_count: u32,
        closure_bytes: u32,
        inline: bool,
    ) -> ManifestAuthorityCarrier {
        let commitment = ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            target_manifest_id: ManifestId::from_bytes([2; 32]),
            target_manifest_generation: 1,
            target_governance_heads: GovernanceRefs::new(vec![GovernanceOpId::from_bytes([3; 32])])
                .unwrap(),
            evidence_set_hash: hub_core::ids::ManifestAuthorityEvidenceSetHash::from_bytes([4; 32]),
            operation_count,
            aggregate_closure_byte_count: closure_bytes,
        };
        ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: ManifestAuthorityBinding {
                version: WireVersion::new(),
                binding_id: ManifestAuthorityBindingId::from_bytes([5; 32]),
                unsigned: ManifestAuthorityBindingUnsigned {
                    version: WireVersion::new(),
                    subject: ManifestAuthoritySubject::Packet(PacketId::from_bytes([6; 32])),
                    signer_device_id: DeviceId::from_bytes([7; 32]),
                    signer_device_generation: 1,
                    commitment,
                },
                device_signature: Ed25519Signature::from_bytes([8; 64]),
            },
            inline_manifest_proof: inline.then(|| ManifestProofBytes::new(vec![9]).unwrap()),
        }
    }

    #[test]
    fn authority_budget_counts_exact_bytes_and_page_bound() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::DeviceCatalog);
        let authority = authority(
            1,
            AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND as u32,
            false,
        );

        assert_eq!(
            manifest_authority_exchange_timeout(limits, &authority),
            limits.connection_timeout
                + std::time::Duration::from_secs(1)
                + AUTHORITY_TRANSFER_PAGE_ALLOWANCE
        );
    }

    #[test]
    fn authority_page_frame_timeout_covers_rate_boundary_and_allowance() {
        let one_second_body = AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND as usize
            - hub_core::frame::FRAME_HEADER_LEN;

        assert_eq!(
            authority_page_frame_timeout_for_body_bytes(one_second_body),
            std::time::Duration::from_secs(2)
        );
        assert!(
            authority_page_frame_timeout_for_body_bytes(one_second_body + 1)
                > std::time::Duration::from_secs(2)
        );
    }

    #[test]
    fn authority_page_frame_timeout_is_large_and_finite() {
        let pairing = ProtocolLimits::for_protocol(HubProtocol::Pairing);

        assert_eq!(
            AUTHORITY_PAGE_FRAME_TIMEOUT,
            std::time::Duration::from_nanos(57_000_122_071)
        );
        assert_eq!(
            pairing.frame_read_timeout,
            std::time::Duration::from_secs(15)
        );
        assert_eq!(
            pairing.frame_write_timeout,
            std::time::Duration::from_secs(15)
        );
        assert!(AUTHORITY_PAGE_FRAME_TIMEOUT > pairing.frame_read_timeout);
        assert!(AUTHORITY_PAGE_FRAME_TIMEOUT > pairing.frame_write_timeout);
        assert!(AUTHORITY_PAGE_FRAME_TIMEOUT < AUTHORITY_TRANSFER_HARD_MAX);
    }

    #[test]
    fn authority_exchange_policy_covers_sixty_four_mib_without_unbounded_time() {
        let policy = AuthorityExchangePolicy::default();
        let duration = policy
            .cumulative_duration(64 * 1024 * 1024, AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT)
            .unwrap();

        assert!(duration > AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE);
        assert_eq!(duration, std::time::Duration::from_secs(9 * 60 + 32));
        assert!(duration <= AUTHORITY_TRANSFER_HARD_MAX);
    }

    #[test]
    fn authority_exchange_policy_fails_closed_on_cap_overflow_and_invalid_values() {
        let policy = AuthorityExchangePolicy::default();
        assert_eq!(
            policy
                .transfer_duration(
                    AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT + 1,
                    AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT
                )
                .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeByteLimit
        );
        assert_eq!(
            policy.transfer_duration(u64::MAX, u64::MAX).unwrap_err(),
            ProtocolResourceError::AuthorityExchangeArithmeticOverflow
        );
        assert_eq!(
            AuthorityExchangePolicy::new(
                0,
                std::time::Duration::from_millis(1),
                std::time::Duration::from_millis(1),
                std::time::Duration::from_millis(2),
            )
            .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeInvalidPolicy
        );
        assert_eq!(
            AuthorityExchangePolicy::production(
                AUTHORITY_EXCHANGE_GLOBAL_HARD_MAX + std::time::Duration::from_nanos(1),
            )
            .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeInvalidPolicy
        );
        let too_short = AuthorityExchangePolicy::new(
            AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND,
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(1),
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(
            too_short
                .cumulative_duration(1, AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT)
                .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeDeadlineLimit
        );
        assert_eq!(
            AuthorityExchangePolicy::new(
                AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND - 1,
                std::time::Duration::from_millis(1),
                std::time::Duration::from_millis(1),
                std::time::Duration::from_millis(2),
            )
            .unwrap_err(),
            ProtocolResourceError::AuthorityExchangeInvalidPolicy
        );
    }

    #[test]
    fn inline_authority_keeps_legacy_short_deadlines() {
        let inline = authority(1, 1, true);
        assert_eq!(
            manifest_authority_exchange_timeout(
                ProtocolLimits::for_protocol(HubProtocol::DeviceCatalog),
                &inline,
            ),
            std::time::Duration::from_secs(60)
        );
        assert_eq!(
            manifest_authority_exchange_timeout(
                ProtocolLimits::for_protocol(HubProtocol::Pairing),
                &inline,
            ),
            std::time::Duration::from_secs(120)
        );
    }

    #[test]
    fn authority_router_cap_is_finite_at_maximum_commitment() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::Pairing);
        let authority = authority(u32::MAX, u32::MAX, false);

        assert_eq!(limits.handler_timeout, Some(AUTHORITY_TRANSFER_HARD_MAX));
        assert!(
            manifest_authority_exchange_timeout(limits, &authority) <= AUTHORITY_TRANSFER_HARD_MAX
        );
    }

    #[test]
    fn room_join_limits_are_short_lived_and_stranger_bounded() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::RoomJoin);
        assert_eq!(limits.max_connections, 64);
        assert_eq!(limits.max_inbound_connections_per_endpoint, 2);
        assert_eq!(limits.max_bi_streams, 1);
        assert_eq!(limits.max_uni_streams, 0);
        assert_eq!(limits.connection_timeout, Duration::from_secs(30));
        assert_eq!(limits.handler_timeout, Some(Duration::from_secs(30)));
        assert_eq!(limits.frame_read_timeout, Duration::from_secs(30));
        assert_eq!(limits.frame_write_timeout, Duration::from_secs(30));
    }

    #[test]
    fn room_join_verified_account_book_limits_and_releases() {
        let sessions = RoomJoinAccountSessions::default();
        let account = AccountId::from_bytes([42; 32]);
        let permits = (0..ROOM_JOIN_INBOUND_SESSIONS_PER_ACCOUNT)
            .map(|_| sessions.try_acquire(account).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            sessions.try_acquire(account).unwrap_err(),
            ProtocolResourceError::RoomJoinAccountSessionLimit
        );
        drop(permits);
        sessions.try_acquire(account).unwrap();
    }

    #[test]
    fn direct_artifact_protocols_select_artifact_authority_outer_limits() {
        let friend_request = ProtocolLimits::for_protocol(HubProtocol::FriendRequest);
        assert_eq!(
            friend_request.handler_timeout,
            Some(ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX)
        );
        assert_eq!(
            friend_request.connection_timeout,
            std::time::Duration::from_secs(125)
        );
        assert_eq!(
            friend_request.frame_read_timeout,
            std::time::Duration::from_secs(15)
        );
        assert_eq!(
            friend_request.frame_write_timeout,
            std::time::Duration::from_secs(15)
        );

        let manifest_refresh = ProtocolLimits::for_protocol(HubProtocol::ManifestRefresh);
        assert_eq!(
            manifest_refresh.handler_timeout,
            Some(AUTHORITY_TRANSFER_HARD_MAX)
        );
        assert_eq!(
            manifest_refresh.connection_timeout,
            std::time::Duration::from_secs(60)
        );
        assert_eq!(
            manifest_refresh.frame_read_timeout,
            std::time::Duration::from_secs(15)
        );
        assert_eq!(
            manifest_refresh.frame_write_timeout,
            std::time::Duration::from_secs(15)
        );

        let friend_packet = ProtocolLimits::for_protocol(HubProtocol::FriendPacket);
        assert_eq!(
            friend_packet.handler_timeout,
            Some(ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX)
        );
        assert_eq!(
            friend_packet.connection_timeout,
            std::time::Duration::from_secs(60)
        );

        assert_eq!(
            ProtocolLimits::for_protocol(HubProtocol::Mailbox).handler_timeout,
            Some(ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX)
        );
        assert_eq!(
            ProtocolLimits::for_protocol(HubProtocol::Pairing).handler_timeout,
            Some(AUTHORITY_TRANSFER_HARD_MAX)
        );

        assert_eq!(
            ProtocolLimits::for_protocol(HubProtocol::DeviceCatalog).handler_timeout,
            Some(DEVICE_CATALOG_EXCHANGE_HARD_MAX)
        );
        assert_eq!(
            ProtocolLimits::for_protocol(HubProtocol::PeerGovernance).handler_timeout,
            Some(PEER_GOVERNANCE_EXCHANGE_HARD_MAX)
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolResourceError {
    #[error("protocol connection limit reached")]
    ConnectionLimit,
    #[error("protocol inbound connection limit reached for authenticated endpoint")]
    EndpointConnectionLimit,
    #[error("protocol stream limit reached")]
    StreamLimit,
    #[error("room-live inbound session limit reached for authenticated endpoint")]
    RoomLiveEndpointSessionLimit,
    #[error("room-live inbound session limit reached for authenticated account")]
    RoomLiveAccountSessionLimit,
    #[error("room-join inbound session limit reached for verified account")]
    RoomJoinAccountSessionLimit,
    #[error("admitted pairing pre-authorization session limit reached")]
    PairingPreAuthorizationSessionLimit,
    #[error("admitted pairing pre-authorization endpoint session limit reached")]
    PairingPreAuthorizationEndpointLimit,
    #[error("admitted pairing authority-page byte budget reached")]
    PairingPreAuthorizationByteLimit,
    #[error("shared authority-transfer byte budget reached")]
    AuthorityTransferByteLimit,
    #[error("authority exchange framed-byte limit reached")]
    AuthorityExchangeByteLimit,
    #[error("authority exchange deadline arithmetic overflow")]
    AuthorityExchangeArithmeticOverflow,
    #[error("authority exchange admitted bytes exceed the configured hard deadline")]
    AuthorityExchangeDeadlineLimit,
    #[error("authority exchange policy exceeds production ceilings")]
    AuthorityExchangeInvalidPolicy,
    #[error("mailbox fetch response byte budget reached")]
    MailboxFetchResponseByteLimit,
    #[error("post-ALPN protocol accept deadline elapsed")]
    AcceptTimeout,
    #[error("protocol connection deadline elapsed")]
    ConnectionTimeout,
}

/// Account-bound room-join admission. Call only after complete carrier and
/// device authority verification; untrusted hello claims never consume it.
#[derive(Clone, Debug)]
pub struct RoomJoinAccountSessions {
    inner: Arc<Mutex<HashMap<AccountId, usize>>>,
    max_per_account: usize,
}

impl RoomJoinAccountSessions {
    #[must_use]
    pub fn new(max_per_account: usize) -> Self {
        assert!(max_per_account > 0, "account session limit must be nonzero");
        Self {
            inner: Arc::new(Mutex::new(HashMap::new())),
            max_per_account,
        }
    }

    pub fn try_acquire(
        &self,
        account_id: AccountId,
    ) -> Result<RoomJoinAccountSessionPermit, ProtocolResourceError> {
        let mut sessions = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let count = sessions.entry(account_id).or_default();
        if *count >= self.max_per_account {
            return Err(ProtocolResourceError::RoomJoinAccountSessionLimit);
        }
        *count += 1;
        Ok(RoomJoinAccountSessionPermit {
            sessions: self.clone(),
            account_id,
        })
    }
}

impl Default for RoomJoinAccountSessions {
    fn default() -> Self {
        Self::new(ROOM_JOIN_INBOUND_SESSIONS_PER_ACCOUNT)
    }
}

#[derive(Debug)]
pub struct RoomJoinAccountSessionPermit {
    sessions: RoomJoinAccountSessions,
    account_id: AccountId,
}

impl Drop for RoomJoinAccountSessionPermit {
    fn drop(&mut self) {
        let mut sessions = self
            .sessions
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        decrement_count(&mut sessions, self.account_id);
    }
}

/// Resource-bounded outbound connector for one Hub ALPN.
#[derive(Clone, Debug)]
pub struct HubDialer {
    protocol: HubProtocol,
    runtime: ProtocolRuntime,
    connection_events: Option<HubConnectionEvents>,
    authority_transfer_resources: AuthorityTransferResources,
}

impl HubDialer {
    #[must_use]
    pub fn new(protocol: HubProtocol) -> Self {
        Self {
            protocol,
            runtime: ProtocolRuntime::new(ProtocolLimits::for_protocol(protocol)),
            connection_events: None,
            authority_transfer_resources: AuthorityTransferResources::default(),
        }
    }

    #[must_use]
    pub fn with_connection_events(mut self, connection_events: HubConnectionEvents) -> Self {
        self.connection_events = Some(connection_events);
        self
    }

    #[must_use]
    pub fn with_authority_transfer_resources(
        mut self,
        authority_transfer_resources: AuthorityTransferResources,
    ) -> Self {
        self.authority_transfer_resources = authority_transfer_resources;
        self
    }

    #[must_use]
    pub const fn limits(&self) -> ProtocolLimits {
        self.runtime.limits()
    }

    pub async fn connect(
        &self,
        endpoint: &Endpoint,
        destination: EndpointAddr,
    ) -> Result<HubConnection, HubConnectError> {
        let permit = self.runtime.try_acquire_connection()?;
        let connection = timeout(
            self.runtime.limits().post_alpn_accept_timeout,
            endpoint.connect(destination, self.protocol.alpn()),
        )
        .await
        .map_err(|_| HubConnectError::Timeout)??;
        connection.set_max_concurrent_bi_streams(iroh::endpoint::VarInt::from_u32(
            self.runtime
                .limits()
                .transport_max_bi_streams(self.protocol) as u32,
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
        Ok(HubConnection::new(
            connection,
            endpoint.id(),
            self.runtime.clone(),
            permit,
            self.authority_transfer_resources.clone(),
        ))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HubConnectError {
    #[error(transparent)]
    Resource(#[from] ProtocolResourceError),
    #[error("Hub protocol connect deadline elapsed")]
    Timeout,
    #[error("Iroh connection failed: {0}")]
    Connect(#[from] iroh::endpoint::ConnectError),
}

/// Restricted connection surface given to Hub protocol handlers.
#[derive(Debug)]
pub struct HubConnection {
    inner: Connection,
    local_id: EndpointId,
    runtime: ProtocolRuntime,
    authority_transfer_resources: AuthorityTransferResources,
    _permit: ConnectionPermit,
}

#[derive(Debug)]
pub(crate) enum ConnectionPermit {
    Outbound {
        _connection: OwnedSemaphorePermit,
    },
    Inbound {
        _connection: InboundConnectionPermit,
    },
}

impl From<OwnedSemaphorePermit> for ConnectionPermit {
    fn from(permit: OwnedSemaphorePermit) -> Self {
        Self::Outbound {
            _connection: permit,
        }
    }
}

impl From<InboundConnectionPermit> for ConnectionPermit {
    fn from(permit: InboundConnectionPermit) -> Self {
        Self::Inbound {
            _connection: permit,
        }
    }
}

impl HubConnection {
    pub(crate) fn new(
        inner: Connection,
        local_id: EndpointId,
        runtime: ProtocolRuntime,
        permit: impl Into<ConnectionPermit>,
        authority_transfer_resources: AuthorityTransferResources,
    ) -> Self {
        Self {
            inner,
            local_id,
            runtime,
            authority_transfer_resources,
            _permit: permit.into(),
        }
    }

    #[must_use]
    pub fn remote_id(&self) -> iroh::EndpointId {
        self.inner.remote_id()
    }

    /// Waits until the authenticated Iroh connection closes.
    pub async fn closed(&self) -> iroh::endpoint::ConnectionError {
        self.inner.closed().await
    }

    #[must_use]
    pub(crate) fn close_reason(&self) -> Option<iroh::endpoint::ConnectionError> {
        self.inner.close_reason()
    }

    #[must_use]
    pub const fn local_id(&self) -> iroh::EndpointId {
        self.local_id
    }

    #[must_use]
    pub(crate) fn authority_transfer_resources(&self) -> AuthorityTransferResources {
        self.authority_transfer_resources.clone()
    }

    #[must_use]
    pub fn selected_transport(&self) -> HubTransportObservation {
        let paths = self.inner.paths();
        let Some(path) = paths.iter().find(|path| path.is_selected()) else {
            return HubTransportObservation {
                path: HubTransportPath::Unknown,
                direct_ip: None,
            };
        };
        if path.is_ip() {
            let direct_ip = match path.remote_addr() {
                iroh::TransportAddr::Ip(address) => Some(address.ip()),
                _ => None,
            };
            HubTransportObservation {
                path: HubTransportPath::Direct,
                direct_ip,
            }
        } else if path.is_relay() {
            HubTransportObservation {
                path: HubTransportPath::Relay,
                direct_ip: None,
            }
        } else {
            HubTransportObservation {
                path: HubTransportPath::Unknown,
                direct_ip: None,
            }
        }
    }

    /// Current RTT estimate for the selected direct or relay path.
    #[must_use]
    pub fn selected_rtt(&self) -> Option<Duration> {
        self.inner
            .paths()
            .iter()
            .find(|path| path.is_selected())
            .and_then(|path| self.inner.rtt(path.id()))
    }

    /// Derives connection-bound secret material using Iroh's TLS exporter.
    pub fn export_keying_material(
        &self,
        output: &mut [u8],
        label: &[u8],
        context: &[u8],
    ) -> Result<(), iroh::endpoint::ExportKeyingMaterialError> {
        self.inner.export_keying_material(output, label, context)
    }

    /// Queues one unreliable datagram without waiting for old buffer space.
    pub fn send_datagram(&self, data: Vec<u8>) -> Result<(), iroh::endpoint::SendDatagramError> {
        self.inner.send_datagram(data.into())
    }

    /// Receives the next unreliable, unordered application datagram.
    pub fn read_datagram(&self) -> iroh::endpoint::ReadDatagram<'_> {
        self.inner.read_datagram()
    }

    /// Current path-MTU-constrained application datagram ceiling.
    #[must_use]
    pub fn max_datagram_size(&self) -> Option<usize> {
        self.inner.max_datagram_size()
    }

    /// Free bytes in the bounded outgoing datagram buffer.
    #[must_use]
    pub fn datagram_send_buffer_space(&self) -> usize {
        self.inner.datagram_send_buffer_space()
    }

    pub async fn accept_bi(&self) -> Result<HubBiStream, HubStreamError> {
        let (mut send, mut recv) = self
            .inner
            .accept_bi()
            .await
            .map_err(HubStreamError::Connection)?;
        let permit = match self.runtime.try_acquire_stream() {
            Ok(permit) => permit,
            Err(error) => {
                let _ = send.reset(stream_limit_code());
                let _ = recv.stop(stream_limit_code());
                return Err(error.into());
            }
        };
        Ok(HubBiStream {
            send,
            recv,
            _permit: permit,
        })
    }

    pub async fn open_bi(&self) -> Result<HubBiStream, HubStreamError> {
        let (mut send, mut recv) = self
            .inner
            .open_bi()
            .await
            .map_err(HubStreamError::Connection)?;
        let permit = match self.runtime.try_acquire_stream() {
            Ok(permit) => permit,
            Err(error) => {
                let _ = send.reset(stream_limit_code());
                let _ = recv.stop(stream_limit_code());
                return Err(error.into());
            }
        };
        Ok(HubBiStream {
            send,
            recv,
            _permit: permit,
        })
    }

    pub async fn accept_uni(&self) -> Result<HubRecvStream, HubStreamError> {
        let mut recv = self
            .inner
            .accept_uni()
            .await
            .map_err(HubStreamError::Connection)?;
        let permit = match self.runtime.try_acquire_stream() {
            Ok(permit) => permit,
            Err(error) => {
                let _ = recv.stop(stream_limit_code());
                return Err(error.into());
            }
        };
        Ok(HubRecvStream {
            recv,
            _permit: Arc::new(permit),
        })
    }

    pub async fn open_uni(&self) -> Result<HubSendStream, HubStreamError> {
        let mut send = self
            .inner
            .open_uni()
            .await
            .map_err(HubStreamError::Connection)?;
        let permit = match self.runtime.try_acquire_stream() {
            Ok(permit) => permit,
            Err(error) => {
                let _ = send.reset(stream_limit_code());
                return Err(error.into());
            }
        };
        Ok(HubSendStream {
            send,
            _permit: Arc::new(permit),
        })
    }

    pub fn close(&self, error_code: iroh::endpoint::VarInt, reason: &[u8]) {
        self.inner.close(error_code, reason);
    }
}

#[derive(Debug)]
pub struct HubSendStream {
    send: SendStream,
    _permit: Arc<OwnedSemaphorePermit>,
}

impl HubSendStream {
    pub fn send_mut(&mut self) -> &mut SendStream {
        &mut self.send
    }
}

#[derive(Debug)]
pub struct HubRecvStream {
    recv: RecvStream,
    _permit: Arc<OwnedSemaphorePermit>,
}

impl HubRecvStream {
    pub fn recv_mut(&mut self) -> &mut RecvStream {
        &mut self.recv
    }
}

#[derive(Debug)]
pub struct HubBiStream {
    send: SendStream,
    recv: RecvStream,
    _permit: OwnedSemaphorePermit,
}

impl HubBiStream {
    #[must_use]
    pub fn into_parts(self) -> (HubSendStream, HubRecvStream) {
        let permit = Arc::new(self._permit);
        (
            HubSendStream {
                send: self.send,
                _permit: permit.clone(),
            },
            HubRecvStream {
                recv: self.recv,
                _permit: permit,
            },
        )
    }

    pub fn send_mut(&mut self) -> &mut SendStream {
        &mut self.send
    }

    pub fn recv_mut(&mut self) -> &mut RecvStream {
        &mut self.recv
    }

    /// Half-closes the request direction before waiting for a response.
    pub fn finish_request(&mut self) -> Result<(), HubStreamError> {
        self.send.finish().map_err(HubStreamError::Finish)
    }

    /// Requires request EOF before application side effects run.
    pub async fn require_request_end(&mut self, deadline: Duration) -> Result<(), HubStreamError> {
        timeout(deadline, self.recv.read_to_end(0))
            .await
            .map_err(|_| HubStreamError::FinishTimeout)?
            .map_err(HubStreamError::FinishRead)?;
        Ok(())
    }

    /// Finishes a response after request EOF was already verified.
    pub async fn finish_response(&mut self, deadline: Duration) -> Result<(), HubStreamError> {
        self.send.finish().map_err(HubStreamError::Finish)?;
        self.await_response_ack(deadline).await
    }

    /// Finishes a response with clean EOF without waiting for QUIC transport acknowledgement.
    pub fn finish_response_clean_eof(&mut self) -> Result<(), HubStreamError> {
        self.send.finish().map_err(HubStreamError::Finish)
    }

    /// Requires response EOF after the request direction was half-closed.
    pub async fn require_response_end(&mut self, deadline: Duration) -> Result<(), HubStreamError> {
        timeout(deadline, self.recv.read_to_end(0))
            .await
            .map_err(|_| HubStreamError::FinishTimeout)?
            .map_err(HubStreamError::FinishRead)?;
        self.await_response_ack(deadline).await
    }

    /// Requires clean response EOF without waiting for QUIC transport acknowledgement.
    pub async fn require_response_clean_eof(
        &mut self,
        deadline: Duration,
    ) -> Result<(), HubStreamError> {
        timeout(deadline, self.recv.read_to_end(0))
            .await
            .map_err(|_| HubStreamError::FinishTimeout)?
            .map_err(HubStreamError::FinishRead)?;
        Ok(())
    }

    /// Finishes the local direction and requires the peer to finish its
    /// direction without sending another byte.
    pub async fn finish_session(&mut self, deadline: Duration) -> Result<(), HubStreamError> {
        self.send.finish().map_err(HubStreamError::Finish)?;
        timeout(deadline, self.recv.read_to_end(0))
            .await
            .map_err(|_| HubStreamError::FinishTimeout)?
            .map_err(HubStreamError::FinishRead)?;
        self.await_response_ack(deadline).await
    }

    async fn await_response_ack(&mut self, deadline: Duration) -> Result<(), HubStreamError> {
        let stopped = timeout(deadline, self.send.stopped())
            .await
            .map_err(|_| HubStreamError::AcknowledgementTimeout)?
            .map_err(HubStreamError::Acknowledgement)?;
        if stopped.is_some() {
            return Err(HubStreamError::PeerStoppedResponse);
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HubStreamError {
    #[error(transparent)]
    Resource(#[from] ProtocolResourceError),
    #[error("Iroh stream operation failed: {0}")]
    Connection(iroh::endpoint::ConnectionError),
    #[error("failed to finish Iroh send stream: {0}")]
    Finish(iroh::endpoint::ClosedStream),
    #[error("peer did not finish the Iroh stream before the deadline")]
    FinishTimeout,
    #[error("peer sent trailing bytes or failed while finishing the Iroh stream: {0}")]
    FinishRead(iroh::endpoint::ReadToEndError),
    #[error("peer did not acknowledge the complete Iroh response before the deadline")]
    AcknowledgementTimeout,
    #[error("failed while waiting for the peer to acknowledge the Iroh response: {0}")]
    Acknowledgement(iroh::endpoint::StoppedError),
    #[error("peer stopped the Iroh response stream before acknowledging it")]
    PeerStoppedResponse,
}

fn stream_limit_code() -> iroh::endpoint::VarInt {
    iroh::endpoint::VarInt::from_u32(0x101)
}
