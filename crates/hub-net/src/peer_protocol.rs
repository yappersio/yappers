//! Forward-compat decision D7 (`docs/design/proposals/P-FORWARD-COMPAT.md`):
//! a peer that does not speak an ALPN says so on the first dial, and a
//! confirmed answer is remembered for a while.
//!
//! - A QUIC server refuses an ALPN it does not serve with the TLS alert
//!   `no_application_protocol` (120, `0x78`), carried as the transport close
//!   code `0x100 + 0x78 = 0x178` (RFC 9001 section 8.1). The dialer sees
//!   `ConnectionError::ConnectionClosed` with that code inside iroh's
//!   `ConnectError`. [`connect_alpn`] classifies it as [`PeerLacksProtocol`],
//!   kept apart from network errors.
//! - A single refusal never blocks: a peer may refuse for a moment, while one
//!   of its endpoints serves a reduced router (pairing, a restore). Refusals
//!   are kept per (local endpoint, remote endpoint, ALPN) in one bounded,
//!   process-local table on the monotonic clock. A second refusal at least
//!   [`PEER_LACKS_PROTOCOL_CONFIRM_SPACING`] after the first, and within
//!   [`PEER_LACKS_PROTOCOL_CONFIRM_WINDOW`] of it, confirms it: dials of that
//!   key are then answered with [`PeerLacksProtocol`] at once, without
//!   dialing, for [`PEER_LACKS_PROTOCOL_FIRST_BLOCK`]. Each later refusal
//!   once a block ended doubles the block, up to
//!   [`PEER_LACKS_PROTOCOL_MAX_BLOCK`]. The error says how long the block
//!   still runs ([`PeerLacksProtocol::retry_after`]), so a scheduler waits
//!   it out instead of its backoff; an unconfirmed refusal says nothing, and
//!   it backs off as for any failure.
//! - Any success forgets the key: a dial that connects on the ALPN, or an
//!   inbound connection from that peer on it ([`note_peer_speaks_protocol`]).
//! - At most [`PEER_LACKS_PROTOCOL_CAPACITY`] keys are kept; the oldest goes
//!   first. Restart forgets them all, and so does binding a local endpoint
//!   again ([`forget_local_endpoint`], from `EndpointConfig::bind`): a
//!   restarted network starts with no refusals, and two endpoints bound one
//!   after the other under one key (tests do) never share any.
//!
//! The refusal arrives before the server proves its identity, so an on-path
//! party could forge one. That costs at most one (peer, ALPN) pair for a
//! block, until a success, the end of the block or a restart; it never
//! touches authority or stored data.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use iroh::{
    Endpoint, EndpointAddr, EndpointId,
    endpoint::{
        ConnectError, ConnectOptions, ConnectingError, Connection, ConnectionError,
        QuicTransportConfig, TransportErrorCode,
    },
};

/// The TLS alert `no_application_protocol` (RFC 7301 section 3.2).
pub const NO_APPLICATION_PROTOCOL_ALERT: u8 = 0x78;

/// How long after a first refusal a second one may confirm it, at the
/// earliest: two refusals closer together count as one.
pub const PEER_LACKS_PROTOCOL_CONFIRM_SPACING: Duration = Duration::from_secs(10);

/// How long a first refusal waits for a second one to confirm it.
pub const PEER_LACKS_PROTOCOL_CONFIRM_WINDOW: Duration = Duration::from_secs(10 * 60);

/// How long a confirmed refusal blocks dials of its key.
pub const PEER_LACKS_PROTOCOL_FIRST_BLOCK: Duration = Duration::from_secs(10 * 60);

/// The longest block: each later refusal doubles the block up to this. A
/// refusal this long after a block ended starts afresh. One hour, not a day: a
/// peer that updates (or finishes a restart) is dialed again within the hour
/// even when it never dials us first (never-brick NET-6). Bound class: a
/// process-local, self-expiring back-off; time frees it.
pub const PEER_LACKS_PROTOCOL_MAX_BLOCK: Duration = Duration::from_secs(60 * 60);

/// How many (local endpoint, remote endpoint, ALPN) keys are kept at once.
pub const PEER_LACKS_PROTOCOL_CAPACITY: usize = 1024;

/// The remote endpoint refused the dialed ALPN: it runs an older (or a
/// different) build, or, for a moment, serves only some of its protocols.
/// Not a network error.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
pub struct PeerLacksProtocol {
    remote: EndpointId,
    alpn: Box<[u8]>,
    retry_after: Option<Duration>,
}

impl PeerLacksProtocol {
    /// A refusal of `alpn` by `remote`; `retry_after` is how long dials of it
    /// stay blocked, `None` while the refusal is not confirmed.
    #[must_use]
    pub fn new(remote: EndpointId, alpn: &[u8], retry_after: Option<Duration>) -> Self {
        Self {
            remote,
            alpn: alpn.into(),
            retry_after,
        }
    }

    /// The endpoint that refused the ALPN.
    #[must_use]
    pub const fn remote(&self) -> EndpointId {
        self.remote
    }

    /// The refused ALPN.
    #[must_use]
    pub fn alpn(&self) -> &[u8] {
        &self.alpn
    }

    /// How long dials of this (peer, ALPN) stay blocked: the wait a scheduler
    /// takes instead of its backoff. `None` for a refusal not yet confirmed,
    /// which a scheduler retries on its usual backoff.
    #[must_use]
    pub const fn retry_after(&self) -> Option<Duration> {
        self.retry_after
    }
}

impl fmt::Display for PeerLacksProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "peer {} does not speak ALPN {}",
            self.remote.fmt_short(),
            String::from_utf8_lossy(&self.alpn)
        )?;
        if let Some(retry_after) = self.retry_after {
            write!(formatter, " (not dialed for {}s)", retry_after.as_secs())?;
        }
        Ok(())
    }
}

impl fmt::Debug for PeerLacksProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PeerLacksProtocol")
            .field("remote", &self.remote.fmt_short().to_string())
            .field("alpn", &String::from_utf8_lossy(&self.alpn))
            .field("retry_after", &self.retry_after)
            .finish()
    }
}

/// A dial through [`connect_alpn`] failed.
#[derive(Debug, thiserror::Error)]
pub enum AlpnConnectError {
    #[error(transparent)]
    PeerLacksProtocol(#[from] PeerLacksProtocol),
    #[error("iroh connect failed: {0}")]
    Connect(#[from] ConnectError),
    /// Every pooled blob connection is in use and the pool will not close one
    /// under its fetch.
    #[error("the blob connection pool is full of connections in use")]
    PoolFull,
}

/// Whether the peer closed the handshake with `no_application_protocol`.
#[must_use]
pub fn is_alpn_refusal(error: &ConnectionError) -> bool {
    matches!(
        error,
        ConnectionError::ConnectionClosed(close)
            if close.error_code == TransportErrorCode::crypto(NO_APPLICATION_PROTOCOL_ALERT)
    )
}

/// Whether a failed iroh dial is the peer refusing the ALPN, wherever in
/// `ConnectError` iroh reports the closed handshake.
#[must_use]
pub fn connect_error_is_alpn_refusal(error: &ConnectError) -> bool {
    match error {
        ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        }
        | ConnectError::Connection { source, .. } => is_alpn_refusal(source),
        _ => false,
    }
}

/// Dials `destination` on `alpn` through `endpoint`, unless a confirmed
/// refusal blocks that (local, remote, ALPN) key (then [`PeerLacksProtocol`]
/// at once, without dialing). A refusal is recorded, a connection forgets
/// the key. Relays the endpoint's last resort stands in for leave the
/// address first, and in privacy mode every relay its user did not choose
/// (`crate::relays::trusted`, R7-4).
pub async fn connect_alpn(
    endpoint: &Endpoint,
    destination: impl Into<EndpointAddr>,
    alpn: &[u8],
) -> Result<Connection, AlpnConnectError> {
    connect_alpn_with_transport(endpoint, destination, alpn, None).await
}

/// [`connect_alpn`] with a transport config of its own (P7 4.6: the blob
/// fetch dial gets a 7.5 MB stream window).
pub async fn connect_alpn_with_transport(
    endpoint: &Endpoint,
    destination: impl Into<EndpointAddr>,
    alpn: &[u8],
    transport: Option<QuicTransportConfig>,
) -> Result<Connection, AlpnConnectError> {
    let (local, destination) = (endpoint.id(), destination.into());
    if crate::relays::names_only_untrusted_relays(local, &destination) {
        tracing::debug!(
            remote = %destination.id.fmt_short(),
            "privacy mode: no relay the peer names is trusted, so it is dialed by its id alone"
        );
    }
    // No path over a relay the last resort stands in for, nor in privacy mode over one the
    // user did not choose (`crate::relays::unreachable`).
    let destination = crate::relays::unreachable::reachable_addr(local, destination);
    #[cfg(test)]
    if let Some(refusal) = test_dial::intercept(&destination, alpn) {
        return Err(refusal.into());
    }
    let remote = destination.id;
    if let Some(retry_after) = with_table(|table| table.blocked_for(local, remote, alpn, now())) {
        return Err(PeerLacksProtocol::new(remote, alpn, Some(retry_after)).into());
    }
    let options = match transport {
        Some(transport) => ConnectOptions::default().with_transport_config(transport),
        None => ConnectOptions::default(),
    };
    let connecting = match endpoint.connect_with_opts(destination, alpn, options).await {
        Ok(connecting) => connecting,
        Err(error) => return Err(ConnectError::from(error).into()),
    };
    match connecting.await {
        Ok(connection) => {
            note_peer_speaks_protocol(local, remote, alpn);
            Ok(connection)
        }
        Err(error) => {
            let error = ConnectError::from(error);
            if connect_error_is_alpn_refusal(&error) {
                let retry_after = note_peer_refused_protocol(local, remote, alpn);
                tracing::debug!(
                    remote = %remote.fmt_short(),
                    alpn = %String::from_utf8_lossy(alpn),
                    ?retry_after,
                    "peer refused the ALPN"
                );
                Err(PeerLacksProtocol::new(remote, alpn, retry_after).into())
            } else {
                Err(error.into())
            }
        }
    }
}

/// Whether a confirmed refusal blocks dials from `local` to `remote` on
/// `alpn` now.
#[must_use]
pub fn peer_lacks_protocol(local: EndpointId, remote: EndpointId, alpn: &[u8]) -> bool {
    with_table(|table| table.blocked_for(local, remote, alpn, now())).is_some()
}

#[cfg(test)]
pub(crate) mod test_dial;

/// Records that `remote` refused `alpn` to `local` (what [`connect_alpn`]
/// does on a refusal), answering how long dials of it are now blocked:
/// `None` while the refusal is not confirmed.
pub fn note_peer_refused_protocol(
    local: EndpointId,
    remote: EndpointId,
    alpn: &[u8],
) -> Option<Duration> {
    with_table(|table| table.refused(local, remote, alpn, now()))
}

/// `remote` connected with `local` on `alpn`, so it speaks it: forgets its
/// refusals.
pub fn note_peer_speaks_protocol(local: EndpointId, remote: EndpointId, alpn: &[u8]) {
    with_table(|table| table.forget(local, remote, alpn));
}

/// Forgets every refusal recorded for `local`: it was bound again. O(n) over
/// the bounded table, once per bind.
pub fn forget_local_endpoint(local: EndpointId) {
    with_table(|table| table.forget_local(local));
}

fn now() -> Instant {
    Instant::now()
}

fn with_table<T>(operation: impl FnOnce(&mut RefusalTable) -> T) -> T {
    static TABLE: OnceLock<Mutex<RefusalTable>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        Mutex::new(RefusalTable::new(
            PEER_LACKS_PROTOCOL_CAPACITY,
            RefusalPolicy::D7,
        ))
    });
    operation(&mut table.lock().unwrap_or_else(PoisonError::into_inner))
}

/// When a refusal confirms and how long it blocks (see the module doc).
#[derive(Clone, Copy, Debug)]
struct RefusalPolicy {
    confirm_spacing: Duration,
    confirm_window: Duration,
    first_block: Duration,
    max_block: Duration,
}

impl RefusalPolicy {
    const D7: Self = Self {
        confirm_spacing: PEER_LACKS_PROTOCOL_CONFIRM_SPACING,
        confirm_window: PEER_LACKS_PROTOCOL_CONFIRM_WINDOW,
        first_block: PEER_LACKS_PROTOCOL_FIRST_BLOCK,
        max_block: PEER_LACKS_PROTOCOL_MAX_BLOCK,
    };
}

/// (local endpoint, remote endpoint, ALPN).
type RefusalKey = (EndpointId, EndpointId, Box<[u8]>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    /// One refusal at `first`; dials go on.
    Pending { first: Instant },
    /// Confirmed: no dial until `until`. `block` is its length, which the
    /// next refusal doubles; one past `until + max_block` starts afresh.
    Blocked { until: Instant, block: Duration },
}

#[derive(Debug)]
struct Entry {
    refusal: Refusal,
    stamp: u64,
}

/// Bounded refusals per key.
///
/// `order` is a FIFO of (key, stamp), one record per write; a record whose
/// stamp no longer matches its key's entry is stale and skipped. At capacity
/// the oldest written key goes first, and `order` is compacted to its live
/// records once it holds twice the capacity, so both stay bounded and every
/// operation is amortized O(1).
#[derive(Debug)]
struct RefusalTable {
    entries: HashMap<RefusalKey, Entry>,
    order: VecDeque<(RefusalKey, u64)>,
    next_stamp: u64,
    capacity: usize,
    policy: RefusalPolicy,
}

impl RefusalTable {
    fn new(capacity: usize, policy: RefusalPolicy) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            next_stamp: 0,
            capacity: capacity.max(1),
            policy,
        }
    }

    /// How long dials of the key stay blocked, if they are; drops a key past
    /// its use.
    fn blocked_for(
        &mut self,
        local: EndpointId,
        remote: EndpointId,
        alpn: &[u8],
        now: Instant,
    ) -> Option<Duration> {
        if self.entries.is_empty() {
            return None;
        }
        let key = (local, remote, Box::<[u8]>::from(alpn));
        let refusal = self.entries.get(&key)?.refusal;
        match refusal {
            Refusal::Blocked { until, .. } if now < until => Some(until - now),
            _ if self.lapsed(refusal, now) => {
                self.entries.remove(&key);
                None
            }
            _ => None,
        }
    }

    /// Records a refusal; answers the block it leaves in force.
    fn refused(
        &mut self,
        local: EndpointId,
        remote: EndpointId,
        alpn: &[u8],
        now: Instant,
    ) -> Option<Duration> {
        let key = (local, remote, Box::<[u8]>::from(alpn));
        let policy = self.policy;
        let next = match self.entries.get(&key).map(|entry| entry.refusal) {
            Some(refusal) if self.lapsed(refusal, now) => Refusal::Pending { first: now },
            None => Refusal::Pending { first: now },
            Some(Refusal::Pending { first }) => {
                if now.saturating_duration_since(first) < policy.confirm_spacing {
                    // Too close to the first to tell a lasting refusal from a
                    // passing one.
                    return None;
                }
                Refusal::Blocked {
                    until: now + policy.first_block,
                    block: policy.first_block,
                }
            }
            // A dial that started before the block refused inside it.
            Some(Refusal::Blocked { until, .. }) if now < until => return Some(until - now),
            Some(Refusal::Blocked { block, .. }) => {
                let block = block.saturating_mul(2).min(policy.max_block);
                Refusal::Blocked {
                    until: now + block,
                    block,
                }
            }
        };
        self.write(key, next);
        match next {
            Refusal::Blocked { block, .. } => Some(block),
            Refusal::Pending { .. } => None,
        }
    }

    fn forget(&mut self, local: EndpointId, remote: EndpointId, alpn: &[u8]) {
        if self.entries.is_empty() {
            return;
        }
        self.entries
            .remove(&(local, remote, Box::<[u8]>::from(alpn)));
    }

    fn forget_local(&mut self, local: EndpointId) {
        if self.entries.is_empty() {
            return;
        }
        self.entries
            .retain(|(entry_local, _, _), _| *entry_local != local);
    }

    /// Whether `refusal` no longer matters: a first refusal nothing
    /// confirmed in time, or a block ended so long ago that the next refusal
    /// starts afresh.
    fn lapsed(&self, refusal: Refusal, now: Instant) -> bool {
        match refusal {
            Refusal::Pending { first } => {
                now.saturating_duration_since(first) > self.policy.confirm_window
            }
            Refusal::Blocked { until, .. } => {
                now.saturating_duration_since(until) > self.policy.max_block
            }
        }
    }

    fn write(&mut self, key: RefusalKey, refusal: Refusal) {
        let stamp = self.next_stamp;
        self.next_stamp = self.next_stamp.wrapping_add(1);
        let replaced = self
            .entries
            .insert(key.clone(), Entry { refusal, stamp })
            .is_some();
        self.order.push_back((key, stamp));
        if !replaced {
            while self.entries.len() > self.capacity {
                let Some((oldest, stamp)) = self.order.pop_front() else {
                    break;
                };
                if self.entries.get(&oldest).map(|entry| entry.stamp) == Some(stamp) {
                    self.entries.remove(&oldest);
                }
            }
        }
        if self.order.len() > self.capacity.saturating_mul(2) {
            let entries = &self.entries;
            self.order
                .retain(|(key, stamp)| entries.get(key).map(|entry| entry.stamp) == Some(*stamp));
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use iroh::{
        SecretKey,
        endpoint::{ConnectionClose, TransportError},
    };

    use super::*;

    fn endpoint_id(seed: u8) -> EndpointId {
        SecretKey::from_bytes(&[seed; 32]).public()
    }

    fn closed_with(code: TransportErrorCode) -> ConnectionError {
        ConnectionError::ConnectionClosed(ConnectionClose::from(TransportError::new(
            code,
            String::new(),
        )))
    }

    const SECOND: Duration = Duration::from_secs(1);
    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn dial_classification_finds_the_alpn_refusal_and_nothing_else() {
        let refusal = closed_with(TransportErrorCode::crypto(NO_APPLICATION_PROTOCOL_ALERT));
        assert_eq!(u64::from(TransportErrorCode::crypto(0x78)), 0x178);
        assert!(is_alpn_refusal(&refusal));
        // iroh reports a closed handshake from the `Connecting` future...
        let connecting = ConnectError::from(ConnectingError::from(refusal.clone()));
        assert!(connect_error_is_alpn_refusal(&connecting));
        // ...and may report it as a connection error too.
        assert!(connect_error_is_alpn_refusal(&ConnectError::from(
            refusal.clone()
        )));

        // Other handshake failures and network errors stay network errors.
        for other in [
            // `handshake_failure` (40): a TLS failure, not a missing protocol.
            closed_with(TransportErrorCode::crypto(40)),
            closed_with(TransportErrorCode::CONNECTION_REFUSED),
            closed_with(TransportErrorCode::PROTOCOL_VIOLATION),
            ConnectionError::TimedOut,
            ConnectionError::Reset,
            ConnectionError::LocallyClosed,
            // This side's own TLS stack failing is not the peer refusing.
            ConnectionError::TransportError(TransportError::new(
                TransportErrorCode::crypto(NO_APPLICATION_PROTOCOL_ALERT),
                String::new(),
            )),
        ] {
            assert!(!is_alpn_refusal(&other), "{other:?}");
            assert!(
                !connect_error_is_alpn_refusal(&ConnectError::from(ConnectingError::from(
                    other.clone()
                ))),
                "{other:?}"
            );
        }
    }

    #[test]
    fn one_refusal_does_not_block_and_two_ten_seconds_apart_do() {
        let mut table = RefusalTable::new(8, RefusalPolicy::D7);
        let start = Instant::now();
        let (local, remote) = (endpoint_id(200), endpoint_id(201));
        let alpn = b"/hub/new/1".as_slice();

        assert_eq!(table.refused(local, remote, alpn, start), None);
        assert_eq!(table.blocked_for(local, remote, alpn, start), None);
        // A second refusal right after is the same passing refusal.
        assert_eq!(table.refused(local, remote, alpn, start + 9 * SECOND), None);
        assert_eq!(
            table.blocked_for(local, remote, alpn, start + 9 * SECOND),
            None
        );
        // Ten seconds after the first, it confirms: blocked for ten minutes.
        let confirmed = start + 10 * SECOND;
        assert_eq!(
            table.refused(local, remote, alpn, confirmed),
            Some(PEER_LACKS_PROTOCOL_FIRST_BLOCK)
        );
        assert_eq!(
            table.blocked_for(local, remote, alpn, confirmed + MINUTE),
            Some(PEER_LACKS_PROTOCOL_FIRST_BLOCK - MINUTE)
        );
        // Keyed by every part.
        assert_eq!(
            table.blocked_for(local, remote, b"/hub/other/1", confirmed),
            None
        );
        assert_eq!(
            table.blocked_for(local, endpoint_id(202), alpn, confirmed),
            None
        );
        // A dial in flight before the block refused inside it: no doubling.
        assert_eq!(
            table.refused(local, remote, alpn, confirmed + MINUTE),
            Some(PEER_LACKS_PROTOCOL_FIRST_BLOCK - MINUTE)
        );
        // The block ends; the next refusal doubles it, up to the cap.
        let ended = confirmed + PEER_LACKS_PROTOCOL_FIRST_BLOCK;
        assert_eq!(table.blocked_for(local, remote, alpn, ended), None);
        assert_eq!(table.refused(local, remote, alpn, ended), Some(20 * MINUTE));
        let mut at = ended;
        let mut block = 20 * MINUTE;
        for _ in 0..16 {
            at += block;
            block = table.refused(local, remote, alpn, at).unwrap();
        }
        assert_eq!(block, PEER_LACKS_PROTOCOL_MAX_BLOCK);
        // NET-6 (never-brick): a peer that refused for a while is dialed again within the hour.
        assert!(PEER_LACKS_PROTOCOL_MAX_BLOCK <= 60 * MINUTE);
        // Any success forgets it.
        table.forget(local, remote, alpn);
        assert_eq!(table.blocked_for(local, remote, alpn, at), None);
        assert_eq!(table.refused(local, remote, alpn, at), None);
    }

    #[test]
    fn a_first_refusal_lapses_unconfirmed_and_a_block_lapses_after_the_cap() {
        let mut table = RefusalTable::new(8, RefusalPolicy::D7);
        let start = Instant::now();
        let (local, remote) = (endpoint_id(203), endpoint_id(204));
        let alpn = b"a".as_slice();
        assert_eq!(table.refused(local, remote, alpn, start), None);
        // Past the confirmation window the next refusal is a new first one.
        let late = start + PEER_LACKS_PROTOCOL_CONFIRM_WINDOW + SECOND;
        assert_eq!(table.refused(local, remote, alpn, late), None);
        let confirmed = late + 10 * SECOND;
        assert!(table.refused(local, remote, alpn, confirmed).is_some());
        // A refusal more than the cap after the block ended starts afresh.
        let much_later =
            confirmed + PEER_LACKS_PROTOCOL_FIRST_BLOCK + PEER_LACKS_PROTOCOL_MAX_BLOCK + SECOND;
        assert_eq!(table.blocked_for(local, remote, alpn, much_later), None);
        assert_eq!(table.len(), 0, "a lapsed key is dropped when read");
        assert_eq!(table.refused(local, remote, alpn, much_later), None);
    }

    #[test]
    fn two_local_endpoints_keep_separate_refusals() {
        let mut table = RefusalTable::new(8, RefusalPolicy::D7);
        let start = Instant::now();
        let (first, second, remote) = (endpoint_id(205), endpoint_id(206), endpoint_id(207));
        let alpn = b"/hub/device-sync/1".as_slice();
        table.refused(first, remote, alpn, start);
        assert!(
            table
                .refused(first, remote, alpn, start + 10 * SECOND)
                .is_some()
        );
        assert!(
            table
                .blocked_for(first, remote, alpn, start + 11 * SECOND)
                .is_some()
        );
        assert_eq!(
            table.blocked_for(second, remote, alpn, start + 11 * SECOND),
            None
        );
        // The other endpoint's own first refusal does not block it either.
        assert_eq!(
            table.refused(second, remote, alpn, start + 11 * SECOND),
            None
        );
        // A success on one leaves the other's block standing.
        table.forget(second, remote, alpn);
        assert!(
            table
                .blocked_for(first, remote, alpn, start + 12 * SECOND)
                .is_some()
        );
        // Binding the first again forgets its refusals, and only its.
        assert!(
            table
                .refused(second, remote, alpn, start + 30 * SECOND)
                .is_none()
        );
        assert!(
            table
                .refused(second, remote, alpn, start + 40 * SECOND)
                .is_some()
        );
        table.forget_local(first);
        assert_eq!(
            table.blocked_for(first, remote, alpn, start + 41 * SECOND),
            None
        );
        assert!(
            table
                .blocked_for(second, remote, alpn, start + 41 * SECOND)
                .is_some()
        );
    }

    #[test]
    fn refusals_are_bounded_and_the_oldest_goes_first() {
        let mut table = RefusalTable::new(4, RefusalPolicy::D7);
        let start = Instant::now();
        let local = endpoint_id(208);
        for seed in 0..10u8 {
            let at = start + Duration::from_millis(u64::from(seed));
            table.refused(local, endpoint_id(seed), b"a", at);
            table.refused(local, endpoint_id(seed), b"a", at + 10 * SECOND);
            assert!(table.entries.len() <= 4);
            assert!(table.order.len() <= 8);
        }
        let now = start + 11 * SECOND;
        for seed in 0..6u8 {
            assert_eq!(table.blocked_for(local, endpoint_id(seed), b"a", now), None);
        }
        for seed in 6..10u8 {
            assert!(
                table
                    .blocked_for(local, endpoint_id(seed), b"a", now)
                    .is_some()
            );
        }

        // A forgotten key's stale record never evicts a live entry early.
        let mut table = RefusalTable::new(2, RefusalPolicy::D7);
        table.refused(local, endpoint_id(1), b"a", start);
        table.forget(local, endpoint_id(1), b"a");
        table.refused(local, endpoint_id(2), b"a", start);
        table.refused(local, endpoint_id(3), b"a", start);
        table.refused(local, endpoint_id(2), b"a", start + 10 * SECOND);
        table.refused(local, endpoint_id(3), b"a", start + 10 * SECOND);
        assert!(
            table
                .blocked_for(local, endpoint_id(2), b"a", start + 11 * SECOND)
                .is_some()
        );
        assert!(
            table
                .blocked_for(local, endpoint_id(3), b"a", start + 11 * SECOND)
                .is_some()
        );
    }
}
