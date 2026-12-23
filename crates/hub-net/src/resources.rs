use std::{
    collections::HashMap,
    future::Future,
    net::IpAddr,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use hub_core::{
    account_governance::MAX_ACCOUNT_GOVERNANCE_COMPACT_EVIDENCE_BODY_BYTES,
    frame::FRAME_HEADER_LEN,
    hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
    ids::IrohEndpointId as CoreEndpointId,
    limits::{
        ACCOUNT_DEVICE_NETWORK_CONCURRENCY, ARTIFACT_AUTHORITY_SESSION_BYTES,
        STREAM_CONNECTION_RECEIVE_WINDOW_BYTES, STREAM_MAX_UNI_STREAMS,
    },
    manifest_authority::{MAX_MANIFEST_AUTHORITY_PAGES, ManifestAuthorityCarrier},
};
use iroh::{Endpoint, EndpointAddr, EndpointId, Watcher};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast};
use tokio::time::{Instant, timeout};

use crate::HubProtocol;
use iroh::endpoint::{Connection, RecvStream, SendStream};

/// The bound on a stream's close: the peer's FIN, and its acknowledgement of ours.
pub(crate) const STREAM_FINISH_TIMEOUT: Duration = Duration::from_secs(2);

/// [`STREAM_FINISH_TIMEOUT`], or four round trips of `connection`'s path when that is longer:
/// a relayed path whose RTT spikes must not turn a delivered response into a failed one.
pub(crate) fn finish_timeout(connection: &HubConnection) -> Duration {
    finish_timeout_for_rtt(connection.selected_rtt())
}

fn finish_timeout_for_rtt(rtt: Option<Duration>) -> Duration {
    rtt.map_or(STREAM_FINISH_TIMEOUT, |rtt| {
        STREAM_FINISH_TIMEOUT.max(rtt.saturating_mul(4))
    })
}

const CONNECTION_EVENT_CAPACITY: usize = 64;
const DEFAULT_PAIRING_PRE_AUTHORIZED_SESSIONS: usize = 2;
const DEFAULT_PAIRING_PRE_AUTHORIZED_SESSIONS_PER_ENDPOINT: usize = 1;
const DEFAULT_PAIRING_PRE_AUTHORIZED_BYTES: usize = 128 * 1024 * 1024;
const DEFAULT_AUTHORITY_TRANSFER_BYTES: usize = ARTIFACT_AUTHORITY_SESSION_BYTES;
/// NET-1: what every inbound stranger together may hold of retained authority
/// bytes, in a pool apart from the known peers' [`DEFAULT_AUTHORITY_TRANSFER_BYTES`].
const STRANGER_AUTHORITY_BYTES: usize = ARTIFACT_AUTHORITY_SESSION_BYTES;
/// NET-1: what one stranger source (a direct /24 or /64 address, or every
/// relayed source together) may hold of [`STRANGER_AUTHORITY_BYTES`]: the
/// largest canonical closure an exchange carries
/// ([`hub_core::limits::ARTIFACT_AUTHORITY_COMBINED_CLOSURE_BYTES`]) with half
/// as much again for page framing and metadata, so one real stranger's largest
/// transfer still fits, and one place never holds every stranger's room.
const STRANGER_AUTHORITY_BYTES_PER_SOURCE: usize =
    hub_core::limits::ARTIFACT_AUTHORITY_COMBINED_CLOSURE_BYTES
        + hub_core::limits::ARTIFACT_AUTHORITY_COMBINED_CLOSURE_BYTES / 2;
const _: () = assert!(STRANGER_AUTHORITY_BYTES_PER_SOURCE < STRANGER_AUTHORITY_BYTES);
/// NET-1: what one relayed stranger (one endpoint id; relayed sources name no address) may
/// hold: a real stranger's authority is a few megabytes, and one slow relayed transfer must
/// not keep every other relayed stranger out for the whole exchange.
const STRANGER_AUTHORITY_BYTES_PER_RELAYED_SOURCE: usize = STRANGER_AUTHORITY_BYTES / 8;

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
/// production minimum rate, service allowance, and one frame allowance, including
/// a full supported contact population's profile pages.
pub const DEVICE_CATALOG_EXCHANGE_HARD_MAX: Duration = Duration::from_secs(36 * 60);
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

/// Flow control only: reading replenishes this window; it is not a request-size cap.
const FRIEND_PACKET_RECEIVE_WINDOW_BYTES: u32 = 256 * 1024;
/// A packet frame and all authority pages must also fit the whole exchange.
/// AccountGovernance selected-body/metadata constants bound individual pairing
/// pages, not the artifact authority carried by FriendPacket.
pub(crate) const FRIEND_PACKET_REQUEST_BYTES: usize = {
    let direction = FRAME_HEADER_LEN
        + hub_core::limits::PACKET_BODY_BYTES
        + ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT as usize;
    if direction < ARTIFACT_AUTHORITY_SESSION_BYTES {
        direction
    } else {
        ARTIFACT_AUTHORITY_SESSION_BYTES
    }
};
/// NET-4: what senders the router does not know hold of FriendPacket's sixteen
/// connections: half, two from one place and four relayed, so one stranger
/// slowly sending never holds every stranger's slot (their authority bytes
/// come from the router's strangers' pool, NET-1); contacts and own devices
/// keep the other half.
const FRIEND_PACKET_STRANGERS: StrangerConnections = StrangerConnections {
    total: 8,
    per_source: 2,
    relayed: 4,
};
/// A1: what peers known only as Space members hold of a protocol with no stranger share
/// (a device's mailbox): a quarter, two from one place and two relayed.
const SPACE_MEMBER_SHARE: StrangerConnections = StrangerConnections {
    total: 4,
    per_source: 2,
    relayed: 2,
};

/// Process-local limits for one registered protocol handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtocolLimits {
    pub max_connections: usize,
    pub max_inbound_connections_per_endpoint: usize,
    /// Inbound connections one direct source address may hold; `None` for no
    /// cap. A relayed connection names no address and counts only per endpoint.
    pub max_inbound_connections_per_ip: Option<usize>,
    /// Inbound connections one source address prefix may hold, and all
    /// relayed connections together (see `SourceAddressBudget`); `None` for
    /// no cap. Bounds what many fresh endpoint ids from one place can take.
    pub max_inbound_connections_per_source: Option<usize>,
    /// Maximum aggregate direct or relayed share when source-prefix admission is enabled.
    pub max_inbound_connections_per_path: Option<usize>,
    /// TH-32: the streams of this protocol open at once across all its
    /// connections. Each connection also holds at most
    /// [`Self::streams_per_connection`] of them, so one peer's streams never
    /// take another's: the total is always more than one endpoint's
    /// connections may hold.
    pub max_streams: usize,
    /// The bidirectional streams one connection may open at once.
    pub max_bi_streams: usize,
    /// The unidirectional streams one connection may open at once.
    pub max_uni_streams: usize,
    /// The connection-wide receive window a connection of this protocol
    /// keeps; `None` keeps the endpoint's.
    pub receive_window_bytes: Option<u32>,
    /// The share of the inbound connections that peers the router does not
    /// know (R-NET-1) may hold; `None` when they count like anyone else.
    pub stranger_connections: Option<StrangerConnections>,
    /// The share of the inbound connections that peers known only as Space
    /// members ([`PeerStanding::SpaceMember`]) may hold; `None` when they
    /// count like the account's own devices and contacts. One person with
    /// many accounts in a public Space is otherwise a crowd of known peers.
    pub space_member_connections: Option<StrangerConnections>,
    /// Own-device protocols (sync, catalog, governance, manifest refresh, pairing): a peer
    /// known only as a Space member has no business here and counts as a stranger.
    pub space_members_as_strangers: bool,
    /// A hosted service's source budgets charge an IPv6 source by its /48
    /// ([`SourceAddress::wide`]), so fresh /64s from one allocation are one source, and an
    /// IPv4 source by its address under its /24's looser ceiling ([`SourceAddress::host`]),
    /// so the users behind one carrier-grade NAT block are not one source.
    pub hosted_sources: bool,
    /// Whether a stranger or middle-group connection that finds its share full takes the place
    /// of the oldest one of its own kind (the same standing, and relayed or from the same
    /// address) instead of being refused, so silent connections never keep newcomers out.
    pub oldest_gives_way: bool,
    /// BE-01: the protocol grants [`Self::max_uni_streams`] and
    /// [`Self::receive_window_bytes`] only once its handshake authenticated
    /// the peer ([`HubConnection::handshake_succeeded`]); until then the
    /// connection keeps the endpoint's, which allow no unidirectional stream.
    pub streams_after_handshake: bool,
    pub post_alpn_accept_timeout: Duration,
    pub handler_timeout: Option<Duration>,
    pub connection_timeout: Duration,
    pub frame_read_timeout: Duration,
    pub frame_write_timeout: Duration,
}

/// How a router knows an inbound peer (R-NET-1): which share of a
/// protocol's connections it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerStanding {
    /// One of the account's devices or a contact's: no share caps it.
    Account,
    /// Known only as a member of one of the account's Spaces.
    SpaceMember,
    /// Not known at all.
    Stranger,
}

/// What the strangers -- peers a router's known peers do not name -- may
/// hold of one protocol's inbound connections together
/// ([`ProtocolLimits::stranger_connections`]), so throwaway endpoint ids
/// cannot keep the known peers out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrangerConnections {
    /// All strangers together.
    pub total: usize,
    /// Strangers from one source address prefix.
    pub per_source: usize,
    /// Relayed strangers together, which name no address.
    pub relayed: usize,
}

/// `/hub/bot-add/1`'s inbound connections at once.
const BOT_ADD_CONNECTIONS: usize = 32;
/// What strangers may hold of them; known peers (a bot's owners) keep the rest.
const BOT_ADD_STRANGERS: StrangerConnections = StrangerConnections {
    total: 24,
    per_source: 4,
    relayed: 12,
};

/// NET-2: what strangers -- peers the router's known peers do not name --
/// may hold of an eight-connection protocol a known peer also needs (own
/// devices' sync, catalog and governance, a friend's decision or history,
/// pairing): six in all, two from one source address prefix and three relayed,
/// so endpoint ids minted in one place, or a relayed flood, never hold the
/// slots an own device or a friend needs. Strangers with a real reason (a new
/// device pairing, a stranger's friend request, a restoring device) still find
/// room from any other place.
const EIGHT_SLOT_STRANGERS: StrangerConnections = StrangerConnections {
    total: 6,
    per_source: 2,
    relayed: 3,
};
/// [`EIGHT_SLOT_STRANGERS`] for FriendRecovery's sixteen connections.
const SIXTEEN_SLOT_STRANGERS: StrangerConnections = StrangerConnections {
    total: 12,
    per_source: 4,
    relayed: 6,
};

impl ProtocolLimits {
    #[must_use]
    pub const fn for_protocol(protocol: HubProtocol) -> Self {
        match protocol {
            HubProtocol::FriendRequest => Self::friends_with_strangers(
                Self::authority_transfer_with_hard_max(
                    8,
                    2,
                    1,
                    5,
                    125,
                    15,
                    15,
                    ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX,
                ),
                EIGHT_SLOT_STRANGERS,
            ),
            HubProtocol::FriendPacket => Self::friend_packet(),
            HubProtocol::DeviceSync => Self::own_devices_with_strangers(
                Self::new(8, 2, 2, 10, 65, 15, 15),
                EIGHT_SLOT_STRANGERS,
            ),
            HubProtocol::DmHistory | HubProtocol::DmHistoryShare => {
                Self::friends_with_strangers(Self::dm_history(), EIGHT_SLOT_STRANGERS)
            }
            HubProtocol::Pairing => Self::own_devices_with_strangers(
                Self::authority_transfer(8, 2, 2, 10, 120, 15, 15),
                EIGHT_SLOT_STRANGERS,
            ),
            HubProtocol::Mailbox => Self::with_space_members(
                Self::authority_transfer_with_hard_max(
                    16,
                    4,
                    4,
                    10,
                    60,
                    15,
                    15,
                    ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX,
                ),
                SPACE_MEMBER_SHARE,
            ),
            HubProtocol::FriendRecovery => Self::friends_with_strangers(
                Self::authority_transfer_with_hard_max(
                    16,
                    4,
                    4,
                    10,
                    60,
                    15,
                    15,
                    ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX,
                ),
                SIXTEEN_SLOT_STRANGERS,
            ),
            HubProtocol::DeviceCatalog => Self::own_devices_with_strangers(
                Self::authority_transfer_with_hard_max(
                    8,
                    2,
                    1,
                    10,
                    60,
                    15,
                    15,
                    DEVICE_CATALOG_EXCHANGE_HARD_MAX,
                ),
                EIGHT_SLOT_STRANGERS,
            ),
            HubProtocol::PeerGovernance => Self::own_devices_with_strangers(
                Self::authority_transfer_with_hard_max(
                    8,
                    2,
                    1,
                    10,
                    60,
                    15,
                    15,
                    PEER_GOVERNANCE_EXCHANGE_HARD_MAX,
                ),
                EIGHT_SLOT_STRANGERS,
            ),
            HubProtocol::ManifestRefresh => Self::own_devices_with_strangers(
                Self::authority_transfer(8, 2, 1, 10, 60, 15, 15),
                EIGHT_SLOT_STRANGERS,
            ),
            HubProtocol::LiveAudio => Self::live_audio(),
            HubProtocol::RestoreRendezvous => Self::restore_rendezvous(),
            HubProtocol::AccountRecoveryPaged => Self::friends_with_strangers(
                Self::authority_transfer(8, 2, 1, 5, 60, 15, 15),
                EIGHT_SLOT_STRANGERS,
            ),
            HubProtocol::ProfilePhoto => Self::profile_photo(),
            HubProtocol::AccountBackup => Self::account_backup(),
            HubProtocol::StickerPack => Self::sticker_pack(),
            HubProtocol::BotAdd => Self::bot_add(),
            HubProtocol::LinkPreview => Self::link_preview(),
        }
    }

    /// A device asking its mailbox host for a link preview. Devices never serve the protocol,
    /// so the inbound side is nominal; the receive window holds the largest answer twice.
    const fn link_preview() -> Self {
        let mut limits = Self::new(4, 1, 1, 5, 30, 15, 15);
        limits.receive_window_bytes = Some(
            (2 * (hub_core::link_preview::LINK_PREVIEW_RESPONSE_BODY_BYTES + FRAME_HEADER_LEN))
                as u32,
        );
        limits
    }

    /// A card or an add. Strangers -- every requester the bot does not know,
    /// which is anyone but its owners and friends -- share 24 of the 32
    /// slots, four from one place and twelve relayed, so throwaway ids cannot
    /// hold the slots a paired owner (a known peer, direct or relayed) needs.
    /// One connection per endpoint, and the request must arrive within 5 s
    /// of the handshake; only an admitted request lives up to the handler's
    /// 130 s (an add waits for the bot to join and sync the room).
    const fn bot_add() -> Self {
        let mut limits = Self::new(BOT_ADD_CONNECTIONS, 1, 1, 5, 130, 5, 15);
        limits.stranger_connections = Some(BOT_ADD_STRANGERS);
        limits.space_member_connections = Some(StrangerConnections {
            total: 4,
            per_source: 2,
            relayed: 2,
        });
        limits.receive_window_bytes = Some(
            (2 * (hub_core::bot_add::BOT_ADD_PREVIEW_RESPONSE_BYTES
                + hub_core::frame::FRAME_HEADER_LEN)) as u32,
        );
        limits
    }

    /// `limits` with strangers held to `share` (NET-2); known peers keep the rest.
    const fn with_strangers(mut limits: Self, share: StrangerConnections) -> Self {
        limits.stranger_connections = Some(share);
        limits
    }

    /// 0.0.3 review A1: [`Self::with_strangers`] for a protocol of the account's own devices and
    /// its friends (friend packets and requests, DM history, recovery, calls). A peer known
    /// only as a member of some Space -- one person with many free accounts in a public Space
    /// -- shares the strangers' places there, so friends keep their reserve.
    const fn friends_with_strangers(limits: Self, share: StrangerConnections) -> Self {
        let mut limits = Self::with_strangers(limits, share);
        limits.space_members_as_strangers = true;
        limits
    }

    /// `limits` with peers known only as Space members held to `share` (A1); everyone else
    /// counts as before.
    const fn with_space_members(mut limits: Self, share: StrangerConnections) -> Self {
        limits.space_member_connections = Some(share);
        limits
    }

    /// [`Self::with_strangers`] for a protocol only the account's own devices (and new devices
    /// pairing) use: Space members count as strangers there.
    const fn own_devices_with_strangers(limits: Self, share: StrangerConnections) -> Self {
        let mut limits = Self::with_strangers(limits, share);
        limits.space_members_as_strangers = true;
        limits
    }

    const fn friend_packet() -> Self {
        let mut limits = Self::authority_transfer_with_hard_max(
            16,
            4,
            ACCOUNT_DEVICE_NETWORK_CONCURRENCY,
            10,
            60,
            15,
            15,
            ARTIFACT_AUTHORITY_EXCHANGE_HARD_MAX,
        );
        limits.stranger_connections = Some(FRIEND_PACKET_STRANGERS);
        // A1: a Space-only member is no friend here; it shares the strangers' places.
        limits.space_members_as_strangers = true;
        limits.receive_window_bytes = Some(FRIEND_PACKET_RECEIVE_WINDOW_BYTES);
        limits
    }

    /// One friend's hint per connection, one connection per source address prefix and one for
    /// every relayed source together, so a flood from one place cannot hold the restoring
    /// device's few slots.
    const fn restore_rendezvous() -> Self {
        let mut limits = Self::new(8, 2, 1, 5, 20, 10, 10);
        limits.max_inbound_connections_per_source = Some(1);
        limits
    }

    /// One short request per stream; a backup file of at most 16 MiB follows in chunk frames.
    /// The connection lives as long as the largest file takes at each chunk's own 20-second
    /// deadline (32 chunks), with room for the control frames; a stalled chunk still ends it
    /// after 20 seconds. A backup buddy is a friend, whom the router knows: strangers hold at
    /// most half the eight connections, four from one place or relayed, and never a friend's.
    const fn account_backup() -> Self {
        let connection_seconds =
            60 + hub_core::account_backup_buddy::MAX_BACKUP_FILE_CHUNKS as u64 * 20;
        let mut limits = Self::new(8, 1, 1, 5, connection_seconds, 20, 20);
        limits.stranger_connections = Some(StrangerConnections {
            total: 4,
            per_source: 4,
            relayed: 4,
        });
        limits.space_member_connections = Some(StrangerConnections {
            total: 2,
            per_source: 2,
            relayed: 2,
        });
        limits.receive_window_bytes = Some(
            (2 * (hub_core::account_backup_buddy::BACKUP_FILE_CHUNK_BODY_BYTES + FRAME_HEADER_LEN))
                as u32,
        );
        limits
    }

    /// One connection per endpoint. Strangers hold at most six of the eight
    /// connections, half of all for one source address prefix or for every
    /// relayed source together, so endpoint ids minted in one place cannot
    /// hold every slot, and a friend (a known peer) never competes with them.
    const fn profile_photo() -> Self {
        let mut limits = Self::new(8, 1, 1, 3, 10, 3, 3);
        limits.stranger_connections = Some(StrangerConnections {
            total: 6,
            per_source: 4,
            relayed: 4,
        });
        limits.space_member_connections = Some(StrangerConnections {
            total: 1,
            per_source: 1,
            relayed: 1,
        });
        limits.receive_window_bytes = Some(
            (2 * (hub_core::profile_photo::PROFILE_PHOTO_RESPONSE_BODY_BYTES + FRAME_HEADER_LEN))
                as u32,
        );
        limits
    }

    /// Stickers: one item request a stream, a few connections a peer.
    /// Strangers hold at most twelve of the sixteen connections, four from
    /// one place or relayed; friends (known peers) never compete with them.
    const fn sticker_pack() -> Self {
        let mut limits = Self::new(16, 2, 2, 5, 30, 10, 15);
        limits.stranger_connections = Some(StrangerConnections {
            total: 12,
            per_source: 4,
            relayed: 4,
        });
        limits.space_member_connections = Some(StrangerConnections {
            total: 2,
            per_source: 2,
            relayed: 2,
        });
        limits.receive_window_bytes = Some(
            (2 * (hub_core::sticker_pack::STICKER_PACK_RESPONSE_BODY_BYTES + FRAME_HEADER_LEN))
                as u32,
        );
        limits
    }

    const fn dm_history() -> Self {
        let mut limits = Self::new(8, 1, 1, 10, 65, 60, 15);
        limits.receive_window_bytes =
            Some((2 * (hub_core::limits::DM_HISTORY_PAGE_BODY_BYTES + FRAME_HEADER_LEN)) as u32);
        limits
    }

    /// The streams one connection of this protocol may hold at once: all
    /// QUIC grants it (TH-32).
    #[must_use]
    pub const fn streams_per_connection(&self) -> usize {
        self.max_bi_streams + self.max_uni_streams
    }

    /// A request protocol: each connection holds `streams_per_connection`
    /// bidirectional streams at once, and the protocol's total is what all
    /// its connections may hold, so a stream is refused only past its
    /// connection's own share (TH-32).
    const fn new(
        max_connections: usize,
        max_inbound_connections_per_endpoint: usize,
        streams_per_connection: usize,
        handshake_seconds: u64,
        connection_seconds: u64,
        read_seconds: u64,
        write_seconds: u64,
    ) -> Self {
        Self {
            max_connections,
            max_inbound_connections_per_endpoint,
            max_inbound_connections_per_ip: None,
            max_inbound_connections_per_source: None,
            max_inbound_connections_per_path: None,
            max_streams: max_connections * streams_per_connection,
            max_bi_streams: streams_per_connection,
            max_uni_streams: 0,
            receive_window_bytes: None,
            stranger_connections: None,
            space_member_connections: None,
            space_members_as_strangers: false,
            hosted_sources: false,
            oldest_gives_way: false,
            streams_after_handshake: false,
            post_alpn_accept_timeout: Duration::from_secs(handshake_seconds),
            handler_timeout: Some(Duration::from_secs(connection_seconds)),
            connection_timeout: Duration::from_secs(connection_seconds),
            frame_read_timeout: Duration::from_secs(read_seconds),
            frame_write_timeout: Duration::from_secs(write_seconds),
        }
    }

    /// A long-lived protocol, which names its streams' total itself
    /// (`max_streams`) and sets its per-connection streams after.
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
            1,
            handshake_seconds,
            connection_seconds,
            read_seconds,
            write_seconds,
        );
        limits.max_streams = max_streams;
        limits.max_bi_streams = max_streams;
        limits.handler_timeout = None;
        limits
    }

    const fn authority_transfer(
        max_connections: usize,
        max_inbound_connections_per_endpoint: usize,
        streams_per_connection: usize,
        handshake_seconds: u64,
        connection_seconds: u64,
        read_seconds: u64,
        write_seconds: u64,
    ) -> Self {
        Self::authority_transfer_with_hard_max(
            max_connections,
            max_inbound_connections_per_endpoint,
            streams_per_connection,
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
        streams_per_connection: usize,
        handshake_seconds: u64,
        connection_seconds: u64,
        read_seconds: u64,
        write_seconds: u64,
        hard_max: Duration,
    ) -> Self {
        let mut limits = Self::new(
            max_connections,
            max_inbound_connections_per_endpoint,
            streams_per_connection,
            handshake_seconds,
            connection_seconds,
            read_seconds,
            write_seconds,
        );
        limits.handler_timeout = Some(hard_max);
        limits
    }

    /// The hosted mailbox service's inbound side, which serves every account
    /// that names it rather than one device's peers: thousands of reused
    /// connections, four requests at a time on each, a 2 s handshake
    /// deadline so a peer that stalls after ALPN frees its slot quickly, and
    /// caps per endpoint and per source address. A connection lives while it
    /// carries requests; the mailbox handler closes it once idle. Clients
    /// keep [`Self::for_protocol`]'s mailbox limits.
    #[must_use]
    pub const fn mailbox_service() -> Self {
        // Every connection may hold its four streams: streams are never the bottleneck
        // before connections are (MB-7).
        let mut limits = Self::new_long_lived(12_288, 8, 12_288 * 4, 2, 60, 15, 15);
        limits.max_inbound_connections_per_ip = Some(256);
        limits.max_inbound_connections_per_source = Some(256);
        limits.max_inbound_connections_per_path = Some(10_240);
        limits.max_bi_streams = 4;
        // MB-7: endpoints that have not authenticated on this mailbox lately hold at most a
        // quarter of the connections, 64 from one IPv4 address or IPv6 /48 (256 from one
        // IPv4 /24) and 2,048 relayed, so each path share keeps room too. Accounts too
        // young to be established have their own share once they signed in (named as the
        // middle group), so fresh ids never keep a new user out; the established ones keep
        // the rest, which neither reaches. The mailbox handler names both groups and holds
        // each account to a few connections.
        limits.oldest_gives_way = true;
        limits.hosted_sources = true;
        limits.stranger_connections = Some(StrangerConnections {
            total: 3_072,
            per_source: 64,
            relayed: 2_048,
        });
        limits.space_member_connections = Some(StrangerConnections {
            total: 8_192,
            per_source: 256,
            relayed: 7_168,
        });
        limits
    }

    /// The hosted mailbox's link preview service, which every account using the mailbox may
    /// dial: one short request per connection, many connections in all, a small share for one
    /// endpoint, source address prefix or path, a 2 s handshake deadline and 5 s for the
    /// request, so a peer that stalls frees its slot quickly. Endpoints that have not
    /// authenticated on the mailbox hold at most half the connections. The handler answers
    /// within its own 15 s; the service's per-endpoint budget and concurrency cap bound the
    /// work behind them. Clients keep [`Self::for_protocol`]'s limits.
    #[must_use]
    pub const fn link_preview_service() -> Self {
        let mut limits = Self::new(1_024, 2, 1, 2, 45, 5, 10);
        limits.max_inbound_connections_per_ip = Some(16);
        limits.max_inbound_connections_per_source = Some(32);
        limits.max_inbound_connections_per_path = Some(768);
        limits.hosted_sources = true;
        limits.stranger_connections = Some(StrangerConnections {
            total: 512,
            per_source: 16,
            relayed: 256,
        });
        limits.space_members_as_strangers = true;
        limits.receive_window_bytes = Some(
            (2 * (hub_core::link_preview::LINK_PREVIEW_REQUEST_BODY_BYTES + FRAME_HEADER_LEN))
                as u32,
        );
        limits
    }

    /// One control stream per call, and (T13) up to
    /// [`STREAM_MAX_UNI_STREAMS`] frame streams of a share's video and
    /// sound each way while a screen share runs, all of a connection's
    /// streams buffering at most [`STREAM_CONNECTION_RECEIVE_WINDOW_BYTES`]
    /// unread. BE-01: the frame streams and that window come only after the
    /// call's handshake, and strangers -- a call comes from a contact, whom
    /// the router knows -- hold at most four of the sixteen connections, two
    /// from one place and two relayed.
    const fn live_audio() -> Self {
        let max_uni_streams = STREAM_MAX_UNI_STREAMS as usize;
        let mut limits = Self::new_long_lived(16, 2, 16 + 2 * max_uni_streams, 10, 7_200, 10, 10);
        limits.max_bi_streams = 1;
        limits.max_uni_streams = max_uni_streams;
        limits.receive_window_bytes = Some(STREAM_CONNECTION_RECEIVE_WINDOW_BYTES);
        limits.stranger_connections = Some(StrangerConnections {
            total: 4,
            per_source: 2,
            relayed: 2,
        });
        // A1: DM calls are for friends; a Space-only member shares the strangers' places.
        limits.space_members_as_strangers = true;
        limits.streams_after_handshake = true;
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
    inbound_ips: Arc<Mutex<HashMap<IpAddr, usize>>>,
    inbound_sources: Option<Arc<SourceAddressBudget>>,
    /// The strangers' share and its per-source budget, when the protocol
    /// sets one.
    strangers: Option<(Arc<Semaphore>, Arc<SourceAddressBudget>)>,
    space_members: Option<(Arc<Semaphore>, Arc<SourceAddressBudget>)>,
    /// The protocol's streams across all its connections; each connection
    /// also holds its own share ([`ConnectionStreams`], TH-32).
    streams: Arc<Semaphore>,
}

/// One connection's own stream permits (TH-32): as many as QUIC grants the
/// connection ([`ProtocolLimits::streams_per_connection`]). A stream takes
/// one of these and one of its protocol's total, so a peer holding every
/// stream of its connections leaves the other connections theirs.
#[derive(Clone, Debug)]
pub struct ConnectionStreams(Arc<Semaphore>);

/// One open stream's place in its connection's share and in its protocol's
/// total, both returned when the stream drops.
#[derive(Debug)]
pub struct StreamPermit {
    _connection: OwnedSemaphorePermit,
    _protocol: OwnedSemaphorePermit,
}

/// One share's total and its per-source and relayed split, with a hosted service's keys
/// when `hosted`.
fn share_budget(
    share: StrangerConnections,
    hosted: bool,
) -> (Arc<Semaphore>, Arc<SourceAddressBudget>) {
    (
        Arc::new(Semaphore::new(share.total)),
        SourceAddressBudget::new_keyed(
            share.per_source,
            share.relayed,
            share.total,
            hosted,
            hosted,
        ),
    )
}

impl ProtocolRuntime {
    #[must_use]
    pub fn new(limits: ProtocolLimits) -> Self {
        Self {
            limits,
            connections: Arc::new(Semaphore::new(limits.max_connections)),
            inbound_connections: Arc::new(Mutex::new(HashMap::new())),
            inbound_ips: Arc::new(Mutex::new(HashMap::new())),
            inbound_sources: limits.max_inbound_connections_per_source.map(|limit| {
                SourceAddressBudget::new_keyed(
                    limit,
                    limits.max_inbound_connections_per_path.unwrap_or(limit),
                    limits
                        .max_inbound_connections_per_path
                        .unwrap_or(limits.max_connections),
                    limits.hosted_sources,
                    false,
                )
            }),
            strangers: limits
                .stranger_connections
                .map(|share| share_budget(share, limits.hosted_sources)),
            space_members: limits
                .space_member_connections
                .map(|share| share_budget(share, limits.hosted_sources)),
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

    /// Acquires bounded inbound capacity after Iroh authenticated
    /// `endpoint_id`, reached directly from `direct_ip` or relayed (`None`);
    /// a peer the router does not know (`known` false) also takes a place in
    /// the strangers' share, when the protocol sets one.
    pub fn try_acquire_inbound_connection(
        &self,
        endpoint_id: EndpointId,
        direct_ip: Option<IpAddr>,
        known: bool,
    ) -> Result<InboundConnectionPermit, ProtocolResourceError> {
        self.try_acquire_inbound_connection_as(
            endpoint_id,
            direct_ip,
            if known {
                PeerStanding::Account
            } else {
                PeerStanding::Stranger
            },
        )
    }

    /// [`Self::try_acquire_inbound_connection`] for a peer of `standing`: a
    /// Space member takes a place in the Space members' share when the
    /// protocol sets one, and counts as known otherwise.
    pub fn try_acquire_inbound_connection_as(
        &self,
        endpoint_id: EndpointId,
        direct_ip: Option<IpAddr>,
        standing: PeerStanding,
    ) -> Result<InboundConnectionPermit, ProtocolResourceError> {
        let standing =
            if self.limits.space_members_as_strangers && standing == PeerStanding::SpaceMember {
                PeerStanding::Stranger
            } else {
                standing
            };
        let known = standing != PeerStanding::Stranger;
        let mut counts = self
            .inbound_connections
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if counts.get(&endpoint_id).copied().unwrap_or_default()
            >= self.limits.max_inbound_connections_per_endpoint
        {
            return Err(ProtocolResourceError::EndpointConnectionLimit);
        }
        let stranger = match (&self.strangers, known) {
            (Some((total, sources)), false) => {
                let place = Arc::clone(total)
                    .try_acquire_owned()
                    .map_err(|_| ProtocolResourceError::StrangerConnectionLimit)?;
                let source = sources
                    .try_acquire(direct_ip)
                    .ok_or(ProtocolResourceError::StrangerConnectionLimit)?;
                Some((place, source))
            }
            _ => None,
        };
        let space_member = match (&self.space_members, standing) {
            (Some((total, sources)), PeerStanding::SpaceMember) => {
                let place = Arc::clone(total)
                    .try_acquire_owned()
                    .map_err(|_| ProtocolResourceError::SpaceMemberConnectionLimit)?;
                let source = sources
                    .try_acquire(direct_ip)
                    .ok_or(ProtocolResourceError::SpaceMemberConnectionLimit)?;
                Some((place, source))
            }
            _ => None,
        };
        let source = match &self.inbound_sources {
            Some(budget) => Some(
                budget
                    .try_acquire(direct_ip)
                    .ok_or(ProtocolResourceError::SourceConnectionLimit)?,
            ),
            None => None,
        };
        // Refused strangers never temporarily hold a reserved global slot,
        // including while contending for the inbound-accounting lock.
        let connection = self.try_acquire_connection()?;
        let ip = match (direct_ip, self.limits.max_inbound_connections_per_ip) {
            (Some(ip), Some(limit)) => {
                let mut ips = self
                    .inbound_ips
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if ips.get(&ip).copied().unwrap_or_default() >= limit {
                    return Err(ProtocolResourceError::IpConnectionLimit);
                }
                *ips.entry(ip).or_default() += 1;
                Some(ip)
            }
            _ => None,
        };
        *counts.entry(endpoint_id).or_default() += 1;
        drop(counts);
        Ok(InboundConnectionPermit {
            _connection: connection,
            endpoint_id,
            inbound_connections: self.inbound_connections.clone(),
            ip,
            inbound_ips: self.inbound_ips.clone(),
            _source: source,
            _stranger: stranger,
            _space_member: space_member,
            known,
        })
    }

    /// The stream permits of one new connection (TH-32).
    #[must_use]
    pub fn connection_streams(&self) -> ConnectionStreams {
        ConnectionStreams(Arc::new(Semaphore::new(
            self.limits.streams_per_connection(),
        )))
    }

    /// A place for one stream of `connection`: in the connection's own share
    /// first, then in the protocol's total.
    pub fn try_acquire_stream(
        &self,
        connection: &ConnectionStreams,
    ) -> Result<StreamPermit, ProtocolResourceError> {
        let own = Arc::clone(&connection.0)
            .try_acquire_owned()
            .map_err(|_| ProtocolResourceError::StreamLimit)?;
        let total = Arc::clone(&self.streams)
            .try_acquire_owned()
            .map_err(|_| ProtocolResourceError::StreamLimit)?;
        Ok(StreamPermit {
            _connection: own,
            _protocol: total,
        })
    }
}

/// RAII admission for one authenticated inbound connection.
#[derive(Debug)]
pub struct InboundConnectionPermit {
    _connection: OwnedSemaphorePermit,
    endpoint_id: EndpointId,
    inbound_connections: Arc<Mutex<HashMap<EndpointId, usize>>>,
    ip: Option<IpAddr>,
    inbound_ips: Arc<Mutex<HashMap<IpAddr, usize>>>,
    _source: Option<SourceAddressPermit>,
    _stranger: Option<(OwnedSemaphorePermit, SourceAddressPermit)>,
    _space_member: Option<(OwnedSemaphorePermit, SourceAddressPermit)>,
    known: bool,
}

impl Drop for InboundConnectionPermit {
    fn drop(&mut self) {
        let mut counts = self
            .inbound_connections
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        decrement_count(&mut counts, self.endpoint_id);
        drop(counts);
        if let Some(ip) = self.ip {
            let mut ips = self
                .inbound_ips
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            decrement_count(&mut ips, ip);
        }
    }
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
///
/// A service's router (the mailbox) also splits it by source
/// ([`Self::with_source_share`], net-room-mailbox #6): a frame's bytes are
/// reserved when its header declares them, before its body arrives, so
/// without a share one slow uploader holding many streams could keep the
/// whole budget and refuse every other client's authority.
#[derive(Clone, Debug)]
pub struct AuthorityTransferResources {
    bytes: Arc<Semaphore>,
    share: Option<Arc<SourceShare>>,
    /// NET-1: the pool inbound strangers (peers the router's known peers do
    /// not name) draw from instead, split by source; `None` when strangers
    /// count against `bytes` like anyone else.
    strangers: Option<Arc<AuthorityTransferResources>>,
}

/// What one source, and all relayed sources together, may hold of a router's
/// authority-transfer bytes.
#[derive(Debug)]
struct SourceShare {
    per_source: usize,
    /// What one relayed source (one endpoint id) may hold; relayed sources share
    /// `relayed_total` as well.
    relayed_per_source: usize,
    relayed_total: usize,
    held: Mutex<HeldBySource>,
}

#[derive(Debug, Default)]
struct HeldBySource {
    by_source: HashMap<TransferSource, usize>,
    relayed: usize,
}

/// Who a transfer's bytes count against: a direct peer by its address (an
/// IPv6 one by its /64, as one host holds a whole /64), a relayed one, which
/// names no address, by its endpoint id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TransferSource {
    Direct(IpAddr),
    Relayed(EndpointId),
}

impl TransferSource {
    pub(crate) fn of(direct_ip: Option<IpAddr>, remote: EndpointId) -> Self {
        match direct_ip.map(|ip| ip.to_canonical()) {
            Some(IpAddr::V6(ip)) => {
                let prefix = u128::from(ip) & !((1_u128 << 64) - 1);
                Self::Direct(IpAddr::V6(prefix.into()))
            }
            Some(IpAddr::V4(ip)) => {
                // One host holds a whole /24 as cheaply as one address.
                Self::Direct(IpAddr::V4((u32::from(ip) & 0xffff_ff00).into()))
            }
            None => Self::Relayed(remote),
        }
    }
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
            share: None,
            strangers: None,
        }
    }

    /// NET-1: `max_bytes` for known peers, with strangers kept to a pool of
    /// their own, of which one source (or every relayed source together)
    /// holds at most [`STRANGER_AUTHORITY_BYTES_PER_SOURCE`]. However many
    /// endpoint ids strangers mint, an own device's or a friend's authority
    /// transfer never waits on them, and one place never holds every
    /// stranger's room.
    #[must_use]
    pub fn with_stranger_pool(max_bytes: usize) -> Self {
        Self {
            strangers: Some(Arc::new(Self::with_stranger_share(
                STRANGER_AUTHORITY_BYTES,
                STRANGER_AUTHORITY_BYTES_PER_SOURCE,
                STRANGER_AUTHORITY_BYTES_PER_RELAYED_SOURCE,
                STRANGER_AUTHORITY_BYTES_PER_SOURCE,
            ))),
            ..Self::new(max_bytes)
        }
    }

    /// `max_bytes` of which one source holds at most `per_source` and all
    /// relayed sources together at most `relayed_total`, so direct clients
    /// always keep the rest.
    #[must_use]
    pub fn with_source_share(max_bytes: usize, per_source: usize, relayed_total: usize) -> Self {
        assert!(
            per_source > 0 && per_source <= max_bytes && relayed_total <= max_bytes,
            "invalid authority transfer share"
        );
        Self {
            share: Some(Arc::new(SourceShare {
                per_source,
                relayed_per_source: per_source,
                relayed_total,
                held: Mutex::new(HeldBySource::default()),
            })),
            ..Self::new(max_bytes)
        }
    }

    /// [`Self::with_source_share`] with one relayed source (an endpoint id) held to
    /// `relayed_per_source`, so one slow relayed transfer never holds every relayed
    /// stranger's room.
    fn with_stranger_share(
        max_bytes: usize,
        per_source: usize,
        relayed_per_source: usize,
        relayed_total: usize,
    ) -> Self {
        let resources = Self::with_source_share(max_bytes, per_source, relayed_total);
        Self {
            share: Some(Arc::new(SourceShare {
                per_source,
                relayed_per_source,
                relayed_total,
                held: Mutex::new(HeldBySource::default()),
            })),
            ..resources
        }
    }

    /// A transfer counted against the router's whole budget only.
    #[must_use]
    pub fn begin_transfer(&self) -> AuthorityTransferPermit {
        AuthorityTransferPermit {
            resources: self.clone(),
            retained_bytes: 0,
            retained_limit: ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT,
            source: None,
            _bytes: Vec::new(),
        }
    }

    /// A transfer from `source`, also counted against its share when the
    /// router has one.
    #[must_use]
    pub(crate) fn begin_transfer_from(
        &self,
        source: impl FnOnce() -> TransferSource,
    ) -> AuthorityTransferPermit {
        AuthorityTransferPermit {
            resources: self.clone(),
            retained_bytes: 0,
            retained_limit: ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT,
            source: self.share.is_some().then(source),
            _bytes: Vec::new(),
        }
    }

    /// A transfer from the stranger `source`: counted against the strangers'
    /// pool and its per-source share when there is one (NET-1).
    #[must_use]
    pub(crate) fn begin_stranger_transfer_from(
        &self,
        source: TransferSource,
    ) -> AuthorityTransferPermit {
        match &self.strangers {
            Some(strangers) => strangers.begin_transfer_from(|| source),
            None => self.begin_transfer_from(|| source),
        }
    }

    #[cfg(test)]
    pub(crate) fn available_bytes(&self) -> usize {
        self.bytes.available_permits()
    }
}

impl Default for AuthorityTransferResources {
    fn default() -> Self {
        Self::with_stranger_pool(DEFAULT_AUTHORITY_TRANSFER_BYTES)
    }
}

/// RAII retained-byte lease for one inbound authority transfer.
#[derive(Debug)]
pub struct AuthorityTransferPermit {
    resources: AuthorityTransferResources,
    retained_bytes: usize,
    retained_limit: u64,
    /// The source the bytes count against, when the router shares by source.
    source: Option<TransferSource>,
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
            .filter(|total| *total <= self.retained_limit)
            .is_none()
        {
            return Err(ProtocolResourceError::AuthorityTransferByteLimit);
        }
        let permits = u32::try_from(bytes)
            .ok()
            .filter(|permits| *permits > 0)
            .ok_or(ProtocolResourceError::AuthorityTransferByteLimit)?;
        let mut held = match (&self.resources.share, self.source) {
            (Some(share), Some(source)) => {
                let held = share
                    .held
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let source_after = held
                    .by_source
                    .get(&source)
                    .copied()
                    .unwrap_or_default()
                    .checked_add(bytes);
                let relayed_after = match source {
                    TransferSource::Relayed(_) => held.relayed.checked_add(bytes),
                    TransferSource::Direct(_) => Some(0),
                };
                let source_limit = match source {
                    TransferSource::Relayed(_) => share.relayed_per_source,
                    TransferSource::Direct(_) => share.per_source,
                };
                if source_after.is_none_or(|after| after > source_limit)
                    || relayed_after.is_none_or(|after| after > share.relayed_total)
                {
                    return Err(ProtocolResourceError::AuthorityTransferByteLimit);
                }
                Some((held, source))
            }
            _ => None,
        };
        let permit = self
            .resources
            .bytes
            .clone()
            .try_acquire_many_owned(permits)
            .map_err(|_| ProtocolResourceError::AuthorityTransferByteLimit)?;
        if let Some((held, source)) = held.as_mut() {
            *held.by_source.entry(*source).or_default() += bytes;
            if matches!(source, TransferSource::Relayed(_)) {
                held.relayed += bytes;
            }
        }
        self._bytes.push(permit);
        self.retained_bytes = retained_bytes;
        Ok(())
    }
}

impl Drop for AuthorityTransferPermit {
    fn drop(&mut self) {
        let (Some(share), Some(source)) = (&self.resources.share, self.source) else {
            return;
        };
        if self.retained_bytes == 0 {
            return;
        }
        let mut held = share
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let std::collections::hash_map::Entry::Occupied(mut entry) = held.by_source.entry(source)
        {
            *entry.get_mut() = entry.get().saturating_sub(self.retained_bytes);
            if *entry.get() == 0 {
                entry.remove();
            }
        }
        if matches!(source, TransferSource::Relayed(_)) {
            held.relayed = held.relayed.saturating_sub(self.retained_bytes);
        }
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

fn decrement_count<K: Eq + std::hash::Hash + Copy>(counts: &mut HashMap<K, usize>, key: K) {
    let remove = match counts.get_mut(&key) {
        Some(count) => {
            debug_assert!(*count > 0, "admission count underflow");
            *count = count.saturating_sub(1);
            *count == 0
        }
        None => {
            debug_assert!(false, "admission permit missing its count");
            false
        }
    };
    if remove {
        counts.remove(&key);
    }
}

/// Where an inbound connection comes from, for budgets a fresh endpoint id
/// (free to mint) must not reset: the /24 of a direct IPv4 source (also when
/// IPv4-mapped), what one household or office holds; the /64 of a direct IPv6
/// source, the smallest block one host or subnet is assigned; or one bucket
/// every relayed source shares, since a relayed connection names no address.
/// A source holding a wider IPv6 block still spreads over many /64 buckets.
///
/// A hosted service keys a direct IPv4 source by its address instead
/// ([`Self::host`]): a carrier-grade NAT puts many unrelated users in one /24,
/// so the /24 is only a looser ceiling there ([`Self::block`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SourceAddress {
    /// A canonical direct IPv4 /24, including mapped IPv4 addresses.
    V4([u8; 3]),
    /// One canonical direct IPv4 address (/32), including mapped IPv4 addresses.
    V4Host([u8; 4]),
    /// A direct IPv6 /64.
    V6([u8; 8]),
    /// Connections without an authenticated direct address share one bucket.
    Relayed,
}

impl SourceAddress {
    /// Groups transport observations without treating fresh endpoint keys as fresh sources.
    pub fn of(direct_ip: Option<IpAddr>) -> Self {
        match direct_ip.map(|ip| ip.to_canonical()) {
            Some(IpAddr::V4(ip)) => {
                let [a, b, c, _] = ip.octets();
                Self::V4([a, b, c])
            }
            Some(IpAddr::V6(ip)) => {
                let [a, b, c, d, e, f, g, h, ..] = ip.octets();
                Self::V6([a, b, c, d, e, f, g, h])
            }
            None => Self::Relayed,
        }
    }

    /// [`Self::of`] with a direct IPv4 source kept whole (/32): what a hosted service's
    /// per-source budgets key by, each under the looser ceiling of its [`Self::block`].
    pub fn host(direct_ip: Option<IpAddr>) -> Self {
        match direct_ip.map(|ip| ip.to_canonical()) {
            Some(IpAddr::V4(ip)) => Self::V4Host(ip.octets()),
            other => Self::of(other),
        }
    }

    /// The wider source a hosted service charges: an IPv6 source's /48 (a spray of fresh
    /// /64s from one allocation is one source); an IPv4 source and the relayed bucket
    /// unchanged. One key for every hosted per-source budget (the mailbox's rate limiter,
    /// its receive and response lanes and its stranger connections), never re-derived.
    #[must_use]
    pub const fn wide(self) -> Self {
        match self {
            Self::V6([a, b, c, d, e, f, _, _]) => Self::V6([a, b, c, d, e, f, 0, 0]),
            other => other,
        }
    }

    /// The block a hosted per-source budget also caps, more loosely: an IPv4 address's /24.
    /// Every other source is its own block.
    #[must_use]
    pub const fn block(self) -> Self {
        match self {
            Self::V4Host([a, b, c, _]) => Self::V4([a, b, c]),
            other => other,
        }
    }
}

/// How many sources' shares the IPv4 addresses of one /24 hold together in a hosted
/// service's per-source connection budgets.
pub const HOSTED_BLOCK_SOURCES: usize = 4;

/// Concurrent admissions per [`SourceAddress`], beside a per-endpoint
/// budget: one direct source prefix holds at most `per_address` at once,
/// every relayed source together at most `relayed`. A count lives only while
/// a permit does, and callers keep each permit only beside a permit of their
/// own global capacity, so the map holds no more entries than that capacity
/// (plus the attempts in flight) and nothing needs evicting.
#[derive(Debug)]
pub(crate) struct SourceAddressBudget {
    per_address: usize,
    relayed: usize,
    direct: usize,
    /// A hosted service's keys: an IPv4 address by itself under its /24's looser ceiling
    /// ([`SourceAddress::host`], [`HOSTED_BLOCK_SOURCES`]) and an IPv6 source by its /48
    /// ([`SourceAddress::wide`]).
    hosted: bool,
    /// Charges an IPv6 source by its /48 rather than its /64 ([`SourceAddress::wide`]).
    wide: bool,
    counts: Mutex<SourceCounts>,
}
#[derive(Debug, Default)]
struct SourceCounts {
    direct: usize,
    buckets: HashMap<SourceAddress, usize>,
}

impl SourceAddressBudget {
    pub(crate) fn new(per_address: usize, relayed: usize, direct: usize) -> Arc<Self> {
        Self::new_keyed(per_address, relayed, direct, false, false)
    }

    /// [`Self::new`] with a hosted service's keys when `hosted`.
    pub(crate) fn new_keyed(
        per_address: usize,
        relayed: usize,
        direct: usize,
        hosted: bool,
        wide: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            per_address,
            relayed,
            direct,
            hosted,
            wide,
            counts: Mutex::new(SourceCounts::default()),
        })
    }

    /// One admission for the source `direct_ip` names (`None`: relayed), or
    /// `None` while that source's budget is spent.
    pub(crate) fn try_acquire(
        self: &Arc<Self>,
        direct_ip: Option<IpAddr>,
    ) -> Option<SourceAddressPermit> {
        let source = if self.hosted {
            SourceAddress::host(direct_ip)
        } else {
            SourceAddress::of(direct_ip)
        };
        let source = if self.wide { source.wide() } else { source };
        let limit = match source {
            SourceAddress::Relayed => self.relayed,
            SourceAddress::V4(_) | SourceAddress::V4Host(_) | SourceAddress::V6(_) => {
                self.per_address
            }
        };
        let block = source.block();
        let mut counts = self
            .counts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let direct = source != SourceAddress::Relayed;
        if counts.buckets.get(&source).copied().unwrap_or_default() >= limit
            || (block != source
                && counts.buckets.get(&block).copied().unwrap_or_default()
                    >= limit.saturating_mul(HOSTED_BLOCK_SOURCES))
            || direct && counts.direct >= self.direct
        {
            return None;
        }
        counts.direct += usize::from(direct);
        *counts.buckets.entry(source).or_default() += 1;
        if block != source {
            *counts.buckets.entry(block).or_default() += 1;
        }
        Some(SourceAddressPermit {
            budget: Arc::clone(self),
            source,
        })
    }

    #[cfg(test)]
    fn tracked_sources(&self) -> usize {
        self.counts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .buckets
            .len()
    }
}

/// RAII admission against a [`SourceAddressBudget`].
#[derive(Debug)]
pub(crate) struct SourceAddressPermit {
    budget: Arc<SourceAddressBudget>,
    source: SourceAddress,
}

impl Drop for SourceAddressPermit {
    fn drop(&mut self) {
        let mut counts = self
            .budget
            .counts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.source != SourceAddress::Relayed {
            counts.direct = counts.direct.saturating_sub(1);
        }
        decrement_count(&mut counts.buckets, self.source);
        let block = self.source.block();
        if block != self.source {
            decrement_count(&mut counts.buckets, block);
        }
    }
}

#[cfg(test)]
mod source_address_budget_tests {
    use std::net::IpAddr;

    use super::{ProtocolLimits, ProtocolResourceError, ProtocolRuntime, SourceAddressBudget};
    use crate::HubProtocol;
    mod mailbox;

    fn ip(text: &str) -> Option<IpAddr> {
        Some(text.parse().unwrap())
    }

    #[test]
    fn many_endpoints_from_one_address_cannot_take_every_slot() {
        let budget = SourceAddressBudget::new(2, 2, usize::MAX);
        let held = [
            budget.try_acquire(ip("198.51.100.7")).unwrap(),
            // Another host in the same /24 is the same source.
            budget.try_acquire(ip("198.51.100.200")).unwrap(),
        ];
        assert!(budget.try_acquire(ip("198.51.100.7")).is_none());
        assert!(
            budget.try_acquire(ip("::ffff:198.51.100.9")).is_none(),
            "an IPv4-mapped address counts as its IPv4 source"
        );
        let other = budget
            .try_acquire(ip("203.0.113.7"))
            .expect("a different address still gets slots");
        drop(held);
        assert!(budget.try_acquire(ip("198.51.100.7")).is_some());
        drop(other);
        assert_eq!(
            budget.tracked_sources(),
            0,
            "released sources are forgotten"
        );
    }

    #[test]
    fn ipv6_sources_share_one_budget_per_64() {
        let budget = SourceAddressBudget::new(1, 1, usize::MAX);
        let _held = budget.try_acquire(ip("2001:db8:1:2::1")).unwrap();
        assert!(budget.try_acquire(ip("2001:db8:1:2:ffff::9")).is_none());
        assert!(budget.try_acquire(ip("2001:db8:1:3::1")).is_some());
    }

    #[test]
    fn relayed_sources_share_one_bucket_apart_from_direct_ones() {
        let budget = SourceAddressBudget::new(1, 2, usize::MAX);
        let _relayed = [
            budget.try_acquire(None).unwrap(),
            budget.try_acquire(None).unwrap(),
        ];
        assert!(budget.try_acquire(None).is_none());
        assert!(
            budget.try_acquire(ip("198.51.100.7")).is_some(),
            "a full relayed bucket leaves direct sources their own slots"
        );
    }

    /// BE-01 follow-up: strangers hold at most their share of the live-audio
    /// connections -- two from one place, two relayed, four in all -- and
    /// known peers keep the rest.
    #[test]
    fn live_audio_strangers_keep_to_their_share_and_known_peers_keep_the_rest() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::LiveAudio);
        assert!(limits.streams_after_handshake);
        let runtime = ProtocolRuntime::new(limits);
        let peer = |marker: u8| iroh::SecretKey::from_bytes(&[marker; 32]).public();
        let stranger = |marker: u8, source: Option<IpAddr>| {
            runtime.try_acquire_inbound_connection(peer(marker), source, false)
        };
        let first = stranger(1, ip("198.51.100.7")).unwrap();
        let _second = stranger(2, ip("198.51.100.7")).unwrap();
        assert_eq!(
            stranger(3, ip("198.51.100.7")).unwrap_err(),
            ProtocolResourceError::StrangerConnectionLimit
        );
        let _relayed = (stranger(4, None).unwrap(), stranger(5, None).unwrap());
        assert_eq!(
            stranger(6, None).unwrap_err(),
            ProtocolResourceError::StrangerConnectionLimit
        );
        assert_eq!(
            stranger(7, ip("203.0.113.7")).unwrap_err(),
            ProtocolResourceError::StrangerConnectionLimit,
            "four strangers fill their share"
        );
        let known = (0..limits.max_connections - 4)
            .map(|index| {
                runtime
                    .try_acquire_inbound_connection(peer(20 + index as u8), None, true)
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            runtime
                .try_acquire_inbound_connection(peer(60), None, true)
                .unwrap_err(),
            ProtocolResourceError::ConnectionLimit
        );
        drop(first);
        assert!(stranger(7, ip("203.0.113.7")).is_ok());
        drop(known);
    }

    #[test]
    fn restore_rendezvous_admits_one_connection_per_source() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous);
        assert_eq!(limits.max_inbound_connections_per_source, Some(1));
        let runtime = ProtocolRuntime::new(limits);
        let peer = |marker: u8| iroh::SecretKey::from_bytes(&[marker; 32]).public();
        let held = runtime
            .try_acquire_inbound_connection(peer(10), ip("198.51.100.7"), true)
            .unwrap();
        assert_eq!(
            runtime
                .try_acquire_inbound_connection(peer(11), ip("198.51.100.8"), true)
                .unwrap_err(),
            ProtocolResourceError::SourceConnectionLimit,
            "a second endpoint id from the same place waits"
        );
        let relayed = runtime
            .try_acquire_inbound_connection(peer(12), None, true)
            .unwrap();
        assert_eq!(
            runtime
                .try_acquire_inbound_connection(peer(13), None, true)
                .unwrap_err(),
            ProtocolResourceError::SourceConnectionLimit
        );
        assert!(
            runtime
                .try_acquire_inbound_connection(peer(14), ip("203.0.113.7"), true)
                .is_ok()
        );
        drop((held, relayed));
        assert!(
            runtime
                .try_acquire_inbound_connection(peer(11), ip("198.51.100.8"), true)
                .is_ok(),
            "a released slot admits the next one"
        );
        assert_eq!(
            ProtocolLimits::for_protocol(HubProtocol::AccountRecoveryPaged)
                .max_inbound_connections_per_source,
            None
        );
    }

    /// Strangers cycling relayed or direct ids hold only their share of
    /// `protocol`'s connections; a friend (a known peer) connecting through a
    /// relay or directly is still admitted, and a full relayed share leaves
    /// direct strangers theirs.
    fn strangers_never_lock_out_a_relayed_friend(protocol: HubProtocol) {
        let limits = ProtocolLimits::for_protocol(protocol);
        assert_eq!(
            limits.max_inbound_connections_per_source, None,
            "{protocol:?}"
        );
        let strangers = limits.stranger_connections.expect("a stranger share");
        assert!(strangers.total < limits.max_connections);
        let runtime = ProtocolRuntime::new(limits);
        let peer = |marker: u8| iroh::SecretKey::from_bytes(&[marker; 32]).public();
        let relayed: Vec<_> = (1..=100)
            .map_while(|marker| {
                runtime
                    .try_acquire_inbound_connection(peer(marker), None, false)
                    .ok()
            })
            .collect();
        assert_eq!(relayed.len(), strangers.relayed, "{protocol:?}");
        let one_place: Vec<_> = (101..=150)
            .map_while(|marker| {
                runtime
                    .try_acquire_inbound_connection(peer(marker), ip("198.51.100.7"), false)
                    .ok()
            })
            .collect();
        assert_eq!(
            one_place.len(),
            strangers
                .per_source
                .min(strangers.total - strangers.relayed),
            "{protocol:?}"
        );
        let elsewhere: Vec<_> = (0..40u8)
            .filter_map(|block| {
                runtime
                    .try_acquire_inbound_connection(
                        peer(151 + block),
                        Some(std::net::IpAddr::from([203, 0, block, 7])),
                        false,
                    )
                    .ok()
            })
            .collect();
        assert_eq!(
            relayed.len() + one_place.len() + elsewhere.len(),
            strangers.total,
            "{protocol:?}: strangers stop at their share"
        );
        // Space members (one person's many accounts in a public Space) take
        // only their own share, never a contact's place.
        // A protocol with no Space members' share counts them as known.
        let space: Vec<_> = match limits.space_member_connections {
            Some(members) => {
                let space: Vec<_> = (0..20u8)
                    .map_while(|index| {
                        runtime
                            .try_acquire_inbound_connection_as(
                                peer(220 + index),
                                None,
                                super::PeerStanding::SpaceMember,
                            )
                            .ok()
                    })
                    .collect();
                assert_eq!(
                    space.len(),
                    members.relayed.min(members.total),
                    "{protocol:?}"
                );
                space
            }
            None => Vec::new(),
        };
        let friends: Vec<_> = (0..limits.max_connections - strangers.total - space.len())
            .map(|index| {
                let source = if index % 2 == 0 {
                    None
                } else {
                    ip("198.51.100.9")
                };
                runtime
                    .try_acquire_inbound_connection(peer(200 + index as u8), source, true)
                    .expect("a friend is admitted while strangers flood")
            })
            .collect();
        drop((relayed, one_place, elsewhere, space, friends));
    }

    #[test]
    fn bot_add_space_members_never_lock_out_a_relayed_owner() {
        strangers_never_lock_out_a_relayed_friend(HubProtocol::BotAdd);
    }

    #[test]
    fn profile_photo_strangers_never_lock_out_a_relayed_friend() {
        strangers_never_lock_out_a_relayed_friend(HubProtocol::ProfilePhoto);
    }

    #[test]
    fn sticker_pack_strangers_never_lock_out_a_relayed_friend() {
        strangers_never_lock_out_a_relayed_friend(HubProtocol::StickerPack);
    }

    #[test]
    fn account_backup_strangers_never_lock_out_a_relayed_friend() {
        strangers_never_lock_out_a_relayed_friend(HubProtocol::AccountBackup);
    }

    /// Own-device protocols count a Space member as a stranger: a crowd of one person's
    /// accounts in a public Space never takes an own device's slot.
    #[test]
    fn space_members_are_strangers_on_own_device_protocols() {
        for protocol in [
            HubProtocol::DeviceSync,
            HubProtocol::DeviceCatalog,
            HubProtocol::PeerGovernance,
            HubProtocol::ManifestRefresh,
            HubProtocol::Pairing,
            // 0.0.3 review A1: the friends' protocols too.
            HubProtocol::FriendPacket,
            HubProtocol::FriendRequest,
            HubProtocol::DmHistory,
            HubProtocol::DmHistoryShare,
            HubProtocol::FriendRecovery,
            HubProtocol::AccountRecoveryPaged,
            HubProtocol::LiveAudio,
        ] {
            let limits = ProtocolLimits::for_protocol(protocol);
            assert!(limits.space_members_as_strangers, "{protocol:?}");
            let strangers = limits.stranger_connections.expect("a stranger share");
            let runtime = ProtocolRuntime::new(limits);
            let peer = |marker: u8| iroh::SecretKey::from_bytes(&[marker; 32]).public();
            let members: Vec<_> = (1..=100)
                .filter_map(|marker| {
                    runtime
                        .try_acquire_inbound_connection_as(
                            peer(marker),
                            Some(std::net::IpAddr::from([203, 0, marker, 7])),
                            super::PeerStanding::SpaceMember,
                        )
                        .ok()
                })
                .collect();
            assert_eq!(members.len(), strangers.total, "{protocol:?}");
            let own = (0..limits.max_connections - strangers.total)
                .map(|index| {
                    runtime
                        .try_acquire_inbound_connection(peer(200 + index as u8), None, true)
                        .expect("an own device is admitted")
                })
                .collect::<Vec<_>>();
            drop((members, own));
        }
    }

    /// 0.0.3 review A1: a device's mailbox has no stranger share; Space-only members hold
    /// their own quarter and the account's own devices and friends keep the rest.
    /// 0.0.3 review L3: a dial gets its own deadline, at least 15 s, not the 5-10 s accept
    /// timeout of its protocol.
    #[test]
    fn a_dial_gets_its_own_deadline_beyond_the_accept_timeout() {
        for protocol in [
            HubProtocol::FriendPacket,
            HubProtocol::Mailbox,
            HubProtocol::DmHistory,
            HubProtocol::LinkPreview,
        ] {
            let limits = ProtocolLimits::for_protocol(protocol);
            assert!(
                super::dial_deadline(&limits) >= super::DIAL_DEADLINE,
                "{protocol:?}"
            );
            assert!(super::dial_deadline(&limits) >= limits.post_alpn_accept_timeout);
        }
    }

    #[test]
    fn space_members_hold_only_their_share_of_a_device_mailbox() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::Mailbox);
        let share = limits
            .space_member_connections
            .expect("a Space member share");
        let runtime = ProtocolRuntime::new(limits);
        let peer = |marker: u8| iroh::SecretKey::from_bytes(&[marker; 32]).public();
        let members: Vec<_> = (1..=100)
            .filter_map(|marker| {
                runtime
                    .try_acquire_inbound_connection_as(
                        peer(marker),
                        Some(std::net::IpAddr::from([203, 0, marker, 7])),
                        super::PeerStanding::SpaceMember,
                    )
                    .ok()
            })
            .collect();
        assert_eq!(members.len(), share.total);
        let friends = (0..limits.max_connections - share.total)
            .map(|index| {
                runtime
                    .try_acquire_inbound_connection(peer(200 + index as u8), None, true)
                    .expect("a friend is admitted")
            })
            .collect::<Vec<_>>();
        drop((members, friends));
    }

    /// NET-2: on every protocol an own device or a friend needs, strangers
    /// dialing with fresh endpoint ids hold only their share; known peers are
    /// still admitted while the share is full.
    #[test]
    fn known_peers_never_compete_with_strangers_on_device_and_friend_protocols() {
        for protocol in [
            HubProtocol::Pairing,
            HubProtocol::FriendRequest,
            HubProtocol::DeviceSync,
            HubProtocol::DmHistory,
            HubProtocol::DmHistoryShare,
            HubProtocol::DeviceCatalog,
            HubProtocol::PeerGovernance,
            HubProtocol::ManifestRefresh,
            HubProtocol::AccountRecoveryPaged,
            HubProtocol::FriendRecovery,
        ] {
            strangers_never_lock_out_a_relayed_friend(protocol);
        }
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
        TransferSource,
    };

    #[test]
    fn unknown_friend_packet_admits_full_protocol_budget_and_refuses_one_byte_over() {
        use hub_core::{
            account_governance::{
                MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES,
                MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES,
            },
            frame::FRAME_HEADER_LEN,
            limits::{ARTIFACT_AUTHORITY_PAGE_BODY_BYTES, PACKET_BODY_BYTES},
            message::MessageType,
        };
        for (kind, maximum) in [
            (MessageType::Packet, PACKET_BODY_BYTES),
            (
                MessageType::ArtifactAuthority,
                ARTIFACT_AUTHORITY_PAGE_BODY_BYTES,
            ),
        ] {
            assert!(hub_core::frame::FrameHeader::new(kind, maximum).is_ok());
            assert!(hub_core::frame::FrameHeader::new(kind, maximum + 1).is_err());
        }
        let ip = "192.0.2.1".parse().unwrap();
        let resources = AuthorityTransferResources::default();
        let mut authority = resources.begin_stranger_transfer_from(TransferSource::Direct(ip));
        // The conservative selected-body + metadata sum also fits, including framing.
        let selected_and_metadata = MAX_ACCOUNT_GOVERNANCE_SELECTED_BODY_BYTES
            + MAX_ACCOUNT_GOVERNANCE_PAGE_METADATA_BYTES
            + FRAME_HEADER_LEN;
        authority
            .reserve_frame_bytes(selected_and_metadata)
            .unwrap();
        let mut request =
            crate::AuthorityExchangeFrameBudget::new(super::FRIEND_PACKET_REQUEST_BYTES);
        request
            .reserve_frame_bytes(FRAME_HEADER_LEN + PACKET_BODY_BYTES)
            .unwrap();
        request.reserve_frame_bytes(selected_and_metadata).unwrap();
        // A stranger also gets the largest closure an exchange carries, with
        // its paging, up to its source's share of the strangers' pool.
        authority
            .reserve_frame_bytes(super::STRANGER_AUTHORITY_BYTES_PER_SOURCE - selected_and_metadata)
            .unwrap();
        assert!(matches!(
            authority.reserve_frame_bytes(1),
            Err(ProtocolResourceError::AuthorityTransferByteLimit)
        ));
        request
            .reserve_frame_bytes(super::FRIEND_PACKET_REQUEST_BYTES - request.used_bytes())
            .unwrap();
        assert!(matches!(
            request.reserve_frame_bytes(1),
            Err(ProtocolResourceError::AuthorityExchangeByteLimit)
        ));
    }

    /// NET-1: strangers dialing any authority protocol with ids they mint
    /// hold only the strangers' pool -- one place at most its share of it --
    /// and never the bytes an own device's or a friend's transfer needs.
    #[test]
    fn full_stranger_pool_cannot_consume_known_capacity_and_releases_its_bytes() {
        let resources = AuthorityTransferResources::default();
        let one_place = TransferSource::Direct("192.0.2.1".parse().unwrap());
        let mut held = resources.begin_stranger_transfer_from(one_place);
        held.reserve_frame_bytes(super::STRANGER_AUTHORITY_BYTES_PER_SOURCE)
            .unwrap();
        assert!(
            resources
                .begin_stranger_transfer_from(one_place)
                .reserve_frame_bytes(1)
                .is_err(),
            "one place holds at most its share"
        );
        let elsewhere = TransferSource::Direct("203.0.113.7".parse().unwrap());
        let room = super::STRANGER_AUTHORITY_BYTES - super::STRANGER_AUTHORITY_BYTES_PER_SOURCE;
        let mut other = resources.begin_stranger_transfer_from(elsewhere);
        other.reserve_frame_bytes(room).unwrap();
        assert!(
            resources
                .begin_stranger_transfer_from(TransferSource::Direct(
                    "198.51.100.7".parse().unwrap()
                ))
                .reserve_frame_bytes(1)
                .is_err(),
            "strangers stop at their pool"
        );
        // A known peer's largest transfer still fits while strangers fill theirs.
        resources
            .begin_transfer()
            .reserve_frame_bytes(ARTIFACT_AUTHORITY_DIRECTION_BYTE_LIMIT as usize)
            .unwrap();
        drop((held, other));
        assert!(
            resources
                .begin_stranger_transfer_from(one_place)
                .reserve_frame_bytes(super::STRANGER_AUTHORITY_BYTES_PER_SOURCE)
                .is_ok()
        );
    }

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

    /// net-room-mailbox #6: with a share, one source holds at most its share
    /// and relayed sources together at most theirs, while other sources still
    /// reserve; dropping a transfer gives both back. An IPv6 source is its /64.
    #[test]
    fn a_shared_budget_bounds_each_source_and_all_relayed_ones() {
        let resources = AuthorityTransferResources::with_source_share(100, 30, 40);
        let direct = |ip: &str| TransferSource::of(Some(ip.parse().unwrap()), endpoint(1));
        let relayed = |marker: u8| TransferSource::of(None, endpoint(marker));

        let mut first = resources.begin_transfer_from(|| direct("198.51.100.7"));
        first.reserve_frame_bytes(20).unwrap();
        let mut second = resources.begin_transfer_from(|| direct("198.51.100.7"));
        assert!(matches!(
            second.reserve_frame_bytes(11),
            Err(ProtocolResourceError::AuthorityTransferByteLimit)
        ));
        second.reserve_frame_bytes(10).unwrap();
        // The same /24 is the same source.
        assert!(matches!(
            resources
                .begin_transfer_from(|| direct("198.51.100.8"))
                .reserve_frame_bytes(1),
            Err(ProtocolResourceError::AuthorityTransferByteLimit)
        ));
        let mut other = resources.begin_transfer_from(|| direct("203.0.113.8"));
        other.reserve_frame_bytes(30).unwrap();

        let mut same_host = resources.begin_transfer_from(|| direct("2001:db8::1"));
        same_host.reserve_frame_bytes(25).unwrap();
        let mut same_prefix = resources.begin_transfer_from(|| direct("2001:db8::ffff"));
        assert!(matches!(
            same_prefix.reserve_frame_bytes(6),
            Err(ProtocolResourceError::AuthorityTransferByteLimit)
        ));
        drop(same_prefix);
        drop(same_host);

        let mut fresh_a = resources.begin_transfer_from(|| relayed(2));
        fresh_a.reserve_frame_bytes(25).unwrap();
        let mut fresh_b = resources.begin_transfer_from(|| relayed(3));
        assert!(matches!(
            fresh_b.reserve_frame_bytes(16),
            Err(ProtocolResourceError::AuthorityTransferByteLimit)
        ));
        fresh_b.reserve_frame_bytes(15).unwrap();

        drop(first);
        drop(fresh_a);
        let mut again = resources.begin_transfer_from(|| direct("198.51.100.7"));
        again.reserve_frame_bytes(20).unwrap();
        let mut fresh_c = resources.begin_transfer_from(|| relayed(4));
        fresh_c.reserve_frame_bytes(25).unwrap();
    }

    /// NET-1: in the strangers' pool one relayed stranger (one endpoint id) holds at most its
    /// own small share, so others relayed still find room while one transfer stalls; one
    /// direct /24 holds at most its share.
    #[test]
    fn one_relayed_stranger_never_holds_every_relayed_strangers_room() {
        let resources = AuthorityTransferResources::default();
        let relayed = |marker: u8| TransferSource::of(None, endpoint(marker));
        let mut slow = resources.begin_stranger_transfer_from(relayed(2));
        slow.reserve_frame_bytes(super::STRANGER_AUTHORITY_BYTES_PER_RELAYED_SOURCE)
            .unwrap();
        assert!(
            slow.reserve_frame_bytes(1).is_err(),
            "one relayed stranger stops at its share"
        );
        let mut other = resources.begin_stranger_transfer_from(relayed(3));
        other
            .reserve_frame_bytes(super::STRANGER_AUTHORITY_BYTES_PER_RELAYED_SOURCE)
            .unwrap();
        let direct = |ip: &str| TransferSource::of(Some(ip.parse().unwrap()), endpoint(9));
        let mut place = resources.begin_stranger_transfer_from(direct("198.51.100.7"));
        place
            .reserve_frame_bytes(super::STRANGER_AUTHORITY_BYTES_PER_SOURCE - 1)
            .unwrap();
        assert!(
            resources
                .begin_stranger_transfer_from(direct("198.51.100.200"))
                .reserve_frame_bytes(2)
                .is_err(),
            "one /24 is one source"
        );
    }

    /// Without a share, a source is never even looked up.
    #[test]
    fn an_unshared_budget_ignores_sources() {
        let resources = AuthorityTransferResources::new(8);
        let mut transfer = resources.begin_transfer_from(|| unreachable!("no share"));
        transfer.reserve_frame_bytes(8).unwrap();
    }

    fn endpoint(marker: u8) -> iroh::EndpointId {
        iroh::SecretKey::from_bytes(&[marker; 32]).public()
    }
}

#[cfg(test)]
mod finish_timeout_tests {
    use std::time::Duration;

    use super::{STREAM_FINISH_TIMEOUT, finish_timeout_for_rtt};

    #[test]
    fn the_finish_bound_keeps_its_floor_and_grows_with_a_slow_path() {
        assert_eq!(finish_timeout_for_rtt(None), STREAM_FINISH_TIMEOUT);
        assert_eq!(
            finish_timeout_for_rtt(Some(Duration::from_millis(80))),
            STREAM_FINISH_TIMEOUT
        );
        assert_eq!(
            finish_timeout_for_rtt(Some(Duration::from_millis(900))),
            Duration::from_millis(3_600)
        );
        assert_eq!(
            finish_timeout_for_rtt(Some(Duration::MAX)),
            Duration::MAX,
            "saturates"
        );
    }
}

#[cfg(test)]
mod authority_transfer_tests {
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
                    ext: Default::default(),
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
        let recovery_bytes = 2 * crate::ACCOUNT_RECOVERY_PAGED_DIRECTION_BYTES as u64;
        let recovery_duration = policy
            .admitted_exchange_duration(recovery_bytes, recovery_bytes)
            .unwrap();
        assert_eq!(recovery_duration, std::time::Duration::from_secs(1085));
        assert!(
            recovery_duration
                <= ProtocolLimits::for_protocol(HubProtocol::AccountRecoveryPaged)
                    .handler_timeout
                    .unwrap()
        );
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
    fn inline_authority_uses_the_protocol_connection_timeout() {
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

    /// Idle bot-add connections cannot lock an owner out: the table is wide,
    /// one endpoint holds one slot, and a connection that sends no request is
    /// dropped within seconds.
    #[test]
    fn bot_add_slots_cannot_be_held_idle() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::BotAdd);
        assert!(limits.max_connections >= 32);
        assert_eq!(limits.max_inbound_connections_per_endpoint, 1);
        assert!(limits.frame_read_timeout <= std::time::Duration::from_secs(5));
        assert!(limits.post_alpn_accept_timeout <= std::time::Duration::from_secs(5));
        assert_eq!(
            limits.handler_timeout,
            Some(std::time::Duration::from_secs(130))
        );
    }

    /// Relayed or direct strangers, however many ids they mint, never take the
    /// slots a paired owner needs: an owner connecting through a relay is
    /// still admitted, and relayed and direct strangers each keep a share.
    #[test]
    fn bot_add_strangers_never_lock_out_a_relayed_owner() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::BotAdd);
        let runtime = super::ProtocolRuntime::new(limits);
        let peer = |marker: u8| iroh::SecretKey::from_bytes(&[marker; 32]).public();
        let relayed: Vec<_> = (1..=100)
            .map_while(|marker| {
                runtime
                    .try_acquire_inbound_connection(peer(marker), None, false)
                    .ok()
            })
            .collect();
        assert_eq!(relayed.len(), 12, "relayed strangers keep to their share");
        let direct: Vec<_> = (0..=255u8)
            .filter_map(|block| {
                runtime
                    .try_acquire_inbound_connection(
                        peer(block.wrapping_add(110)),
                        Some(std::net::IpAddr::from([203, 0, block, 7])),
                        false,
                    )
                    .ok()
            })
            .take(40)
            .collect();
        assert_eq!(
            direct.len(),
            12,
            "direct strangers fill the rest of the strangers' share"
        );
        for owner in 0..8u8 {
            assert!(
                runtime
                    .try_acquire_inbound_connection(peer(owner.wrapping_add(240)), None, true)
                    .is_ok(),
                "a known owner through a relay is admitted"
            );
        }
        drop((relayed, direct));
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

    /// TH-32: no protocol's stream total fits in what one endpoint's
    /// connections may hold, so one peer holding all its streams never
    /// leaves another connection without one.
    #[test]
    fn one_endpoint_never_holds_a_protocols_whole_stream_total() {
        let limits = crate::HubProtocol::ALL
            .into_iter()
            .map(ProtocolLimits::for_protocol)
            .chain([
                ProtocolLimits::mailbox_service(),
                ProtocolLimits::link_preview_service(),
            ]);
        for limits in limits {
            let one_endpoint =
                limits.max_inbound_connections_per_endpoint * limits.streams_per_connection();
            assert!(limits.max_streams > one_endpoint, "{limits:?}");
            assert!(
                limits.max_streams - one_endpoint >= limits.max_bi_streams,
                "{limits:?}"
            );
        }
    }

    #[test]
    fn dm_history_keeps_one_stream_and_room_for_bounded_pages_and_idle_close() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::DmHistory);
        assert_eq!(limits.max_bi_streams, 1);
        assert_eq!(limits.max_uni_streams, 0);
        assert_eq!(limits.max_inbound_connections_per_endpoint, 1);
        assert!(
            limits.receive_window_bytes.unwrap() as usize
                >= 2 * (hub_core::limits::DM_HISTORY_PAGE_BODY_BYTES
                    + hub_core::frame::FRAME_HEADER_LEN)
        );
        assert!(limits.frame_read_timeout >= std::time::Duration::from_secs(60));
        assert!(limits.handler_timeout.unwrap() > limits.frame_read_timeout);
    }

    #[test]
    fn profile_photos_bound_one_endpoint_and_one_short_lived_frame_stream() {
        let limits = ProtocolLimits::for_protocol(HubProtocol::ProfilePhoto);
        assert_eq!(limits.max_inbound_connections_per_endpoint, 1);
        assert_eq!(limits.max_bi_streams, 1);
        assert_eq!(limits.max_uni_streams, 0);
        assert_eq!(limits.frame_read_timeout, std::time::Duration::from_secs(3));
        assert_eq!(
            limits.frame_write_timeout,
            std::time::Duration::from_secs(3)
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolResourceError {
    #[error("protocol connection limit reached")]
    ConnectionLimit,
    #[error("protocol inbound connection limit reached for authenticated endpoint")]
    EndpointConnectionLimit,
    #[error("protocol inbound connection limit reached for one source address")]
    IpConnectionLimit,
    #[error("protocol inbound connection limit reached for one source prefix or relayed sources")]
    SourceConnectionLimit,
    #[error("protocol inbound connection limit reached for peers the router does not know")]
    StrangerConnectionLimit,
    #[error("protocol inbound connection limit reached for peers known only as Space members")]
    SpaceMemberConnectionLimit,
    #[error("protocol stream limit reached")]
    StreamLimit,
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
    #[error("declared frame byte budget reached")]
    FrameByteLimit,
    #[error("post-ALPN protocol accept deadline elapsed")]
    AcceptTimeout,
    #[error("protocol connection deadline elapsed")]
    ConnectionTimeout,
}

/// The path `connection` currently uses, and the remote address when it is a
/// direct one.
pub(crate) fn selected_transport(connection: &Connection) -> HubTransportObservation {
    let paths = connection.paths();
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

/// Resource-bounded outbound connector for one Hub ALPN.
/// 0.0.3 review L3: how long one dial may take, end to end: address lookup, the peer's home
/// relay (possibly in another region), hole punching and TLS. A protocol's accept timeout
/// (5-10 s) is for the accepting side; a cold relayed dial cancelled at it showed up at the
/// peer as "aborted by peer" and was dialed again.
pub const DIAL_DEADLINE: Duration = Duration::from_secs(15);

/// How long [`HubDialer::connect`] waits for a dial under `limits`.
#[must_use]
pub const fn dial_deadline(limits: &ProtocolLimits) -> Duration {
    if limits.post_alpn_accept_timeout.as_millis() > DIAL_DEADLINE.as_millis() {
        limits.post_alpn_accept_timeout
    } else {
        DIAL_DEADLINE
    }
}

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
            dial_deadline(&self.runtime.limits()),
            crate::peer_protocol::connect_alpn(endpoint, destination, self.protocol.alpn()),
        )
        .await
        .map_err(|_| HubConnectError::Timeout)??;
        apply_connection_limits(&connection, self.runtime.limits());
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
    /// The peer refused this protocol in the handshake (D7): not a network
    /// error. A confirmed refusal blocks dials for a while, and a retry then
    /// answers this again without dialing (see `PeerLacksProtocol::retry_after`).
    #[error(transparent)]
    PeerLacksProtocol(#[from] crate::PeerLacksProtocol),
    /// Every pooled blob connection is in use, so no connection was taken
    /// from another fetch.
    #[error("every pooled blob connection is in use")]
    PoolFull,
}

impl HubConnectError {
    /// The peer's build lacks the dialed protocol (D7).
    #[must_use]
    pub const fn peer_lacks_protocol(&self) -> Option<&crate::PeerLacksProtocol> {
        match self {
            Self::PeerLacksProtocol(refusal) => Some(refusal),
            _ => None,
        }
    }
}

impl From<crate::AlpnConnectError> for HubConnectError {
    fn from(error: crate::AlpnConnectError) -> Self {
        match error {
            crate::AlpnConnectError::PeerLacksProtocol(refusal) => Self::PeerLacksProtocol(refusal),
            crate::AlpnConnectError::Connect(error) => Self::Connect(error),
            crate::AlpnConnectError::PoolFull => Self::PoolFull,
        }
    }
}

/// Sets `connection`'s stream limits and receive window from `limits`:
/// all of them, or only its bidirectional streams for a protocol that grants
/// the rest once its handshake succeeded.
pub(crate) fn apply_connection_limits(connection: &Connection, limits: ProtocolLimits) {
    connection.set_max_concurrent_bi_streams(iroh::endpoint::VarInt::from_u32(
        limits.max_bi_streams as u32,
    ));
    if !limits.streams_after_handshake {
        grant_streams(connection, limits);
    }
}

fn grant_streams(connection: &Connection, limits: ProtocolLimits) {
    connection.set_max_concurrent_uni_streams(iroh::endpoint::VarInt::from_u32(
        limits.max_uni_streams as u32,
    ));
    if let Some(window) = limits.receive_window_bytes {
        connection.set_receive_window(iroh::endpoint::VarInt::from_u32(window));
    }
}

/// Restricted connection surface given to Hub protocol handlers.
#[derive(Debug)]
pub struct HubConnection {
    inner: Connection,
    local_id: EndpointId,
    runtime: ProtocolRuntime,
    /// This connection's own stream permits (TH-32).
    streams: ConnectionStreams,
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
            streams: runtime.connection_streams(),
            runtime,
            authority_transfer_resources,
            _permit: permit.into(),
        }
    }

    #[must_use]
    pub fn remote_id(&self) -> iroh::EndpointId {
        self.inner.remote_id()
    }

    /// BE-01: the protocol's handshake authenticated the peer. A protocol
    /// that grants its unidirectional streams and receive window only then
    /// ([`ProtocolLimits::streams_after_handshake`]) grants them now.
    pub fn handshake_succeeded(&self) {
        let limits = self.runtime.limits();
        if limits.streams_after_handshake {
            grant_streams(&self.inner, limits);
        }
    }

    /// Waits until the authenticated Iroh connection closes.
    pub async fn closed(&self) -> iroh::endpoint::ConnectionError {
        self.inner.closed().await
    }

    #[must_use]
    pub const fn local_id(&self) -> iroh::EndpointId {
        self.local_id
    }

    /// The limits the connection was admitted or dialed under.
    #[must_use]
    pub const fn limits(&self) -> ProtocolLimits {
        self.runtime.limits()
    }

    /// An authority transfer on this connection, counted against its source's
    /// share when the router splits its budget by source.
    #[must_use]
    pub(crate) fn begin_authority_transfer(&self) -> AuthorityTransferPermit {
        let source = || TransferSource::of(self.selected_transport().direct_ip, self.remote_id());
        if self.unknown_inbound() {
            // NET-1: strangers draw on their own pool, never the known peers'.
            self.authority_transfer_resources
                .begin_stranger_transfer_from(source())
        } else {
            self.authority_transfer_resources
                .begin_transfer_from(source)
        }
    }

    #[must_use]
    pub fn selected_transport(&self) -> HubTransportObservation {
        selected_transport(&self.inner)
    }

    pub(crate) fn unknown_inbound(&self) -> bool {
        matches!(&self._permit, ConnectionPermit::Inbound { _connection } if !_connection.known)
    }

    /// Whether the connection closed, from either side or by idling out.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.inner.close_reason().is_some()
    }

    /// Why the connection closed, once it did: timed out, reset, closed by the peer (with its
    /// code) or locally (review L2: reports name the real cause, not "connection lost").
    #[must_use]
    pub fn close_reason(&self) -> Option<iroh::endpoint::ConnectionError> {
        self.inner.close_reason()
    }

    /// The selected path's statistics, read now: what a screen share on this connection judges
    /// its upload by, as a voice link does.
    #[must_use]
    pub fn link_stats(&self) -> crate::voice_link::VoiceLinkStats {
        crate::voice_link::connection_stats(&self.inner)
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
        let permit = match self.runtime.try_acquire_stream(&self.streams) {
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
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::impair_reliable().await;
        let (mut send, mut recv) = self
            .inner
            .open_bi()
            .await
            .map_err(HubStreamError::Connection)?;
        let permit = match self.runtime.try_acquire_stream(&self.streams) {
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
        let permit = match self.runtime.try_acquire_stream(&self.streams) {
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
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::impair_reliable().await;
        let mut send = self
            .inner
            .open_uni()
            .await
            .map_err(HubStreamError::Connection)?;
        let permit = match self.runtime.try_acquire_stream(&self.streams) {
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
    _permit: Arc<StreamPermit>,
}

impl HubSendStream {
    pub fn send_mut(&mut self) -> &mut SendStream {
        &mut self.send
    }
}

/// T13: a live-audio connection's video frame streams are written like any
/// stream (`crate::voice_link::write_video_frame`).
impl AsyncWrite for HubSendStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.send), cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.send), cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.send), cx)
    }
}

#[derive(Debug)]
pub struct HubRecvStream {
    recv: RecvStream,
    _permit: Arc<StreamPermit>,
}

impl HubRecvStream {
    pub fn recv_mut(&mut self) -> &mut RecvStream {
        &mut self.recv
    }
}

/// T13: a live-audio connection's video frame streams are read like any
/// stream (`crate::voice_link::read_video_frame`).
impl AsyncRead for HubRecvStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        AsyncRead::poll_read(Pin::new(&mut self.recv), cx, buf)
    }
}

#[derive(Debug)]
pub struct HubBiStream {
    send: SendStream,
    recv: RecvStream,
    _permit: StreamPermit,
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

    /// Requires response EOF after the request direction was half-closed.
    pub async fn require_response_end(&mut self, deadline: Duration) -> Result<(), HubStreamError> {
        timeout(deadline, self.recv.read_to_end(0))
            .await
            .map_err(|_| HubStreamError::FinishTimeout)?
            .map_err(HubStreamError::FinishRead)?;
        self.await_response_ack(deadline).await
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

pub(crate) const STREAM_LIMIT_CODE: u32 = 0x101;

fn stream_limit_code() -> iroh::endpoint::VarInt {
    iroh::endpoint::VarInt::from_u32(STREAM_LIMIT_CODE)
}
