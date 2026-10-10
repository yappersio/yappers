//! Forward-compat decision D7 (`docs/design/proposals/P-FORWARD-COMPAT.md`):
//! a peer that does not speak an ALPN says so on the first dial, and that
//! answer is remembered.
//!
//! - A QUIC server refuses an ALPN it does not serve with the TLS alert
//!   `no_application_protocol` (120, `0x78`), carried as the transport close
//!   code `0x100 + 0x78 = 0x178` (RFC 9001 section 8.1). The dialer sees
//!   `ConnectionError::ConnectionClosed` with that code inside iroh's
//!   `ConnectError`. [`connect_alpn`] classifies it as [`PeerLacksProtocol`],
//!   kept apart from network errors.
//! - The refusal is remembered per (remote endpoint, ALPN) in one bounded,
//!   process-local table on the monotonic clock: until restart or
//!   [`PEER_LACKS_PROTOCOL_TTL`], whichever comes first, at most
//!   [`PEER_LACKS_PROTOCOL_CAPACITY`] entries (the oldest goes first). A
//!   remembered refusal answers [`PeerLacksProtocol`] at once without dialing,
//!   so no scheduler can turn it into a retry loop on the network.
//! - An inbound connection from that endpoint on that ALPN proves it speaks
//!   it now (the peer updated) and forgets the entry
//!   ([`note_peer_speaks_protocol`]).
//!
//! The refusal arrives before the server proves its identity, so an on-path
//! party could forge one. That costs at most this one (peer, ALPN) pair until
//! the entry expires, the app restarts or the peer dials in on that ALPN; it
//! never touches authority or stored data.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use iroh::{
    Endpoint, EndpointAddr, EndpointId,
    endpoint::{ConnectError, ConnectingError, Connection, ConnectionError, TransportErrorCode},
};

/// The TLS alert `no_application_protocol` (RFC 7301 section 3.2).
pub const NO_APPLICATION_PROTOCOL_ALERT: u8 = 0x78;

/// How long a refusal is remembered at most (D7: until restart or 24 h).
pub const PEER_LACKS_PROTOCOL_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// How many (remote endpoint, ALPN) refusals are remembered at once.
pub const PEER_LACKS_PROTOCOL_CAPACITY: usize = 1024;

/// The remote endpoint does not speak the dialed ALPN: it runs an older (or a
/// different) build. Not a network error, and not retryable until the peer
/// updates.
#[derive(Clone, PartialEq, Eq, thiserror::Error)]
pub struct PeerLacksProtocol {
    remote: EndpointId,
    alpn: Box<[u8]>,
}

impl PeerLacksProtocol {
    #[must_use]
    pub fn new(remote: EndpointId, alpn: &[u8]) -> Self {
        Self {
            remote,
            alpn: alpn.into(),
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
}

impl fmt::Display for PeerLacksProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "peer {} does not speak ALPN {}",
            self.remote.fmt_short(),
            String::from_utf8_lossy(&self.alpn)
        )
    }
}

impl fmt::Debug for PeerLacksProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PeerLacksProtocol")
            .field("remote", &self.remote.fmt_short().to_string())
            .field("alpn", &String::from_utf8_lossy(&self.alpn))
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

/// Dials `destination` on `alpn` through `endpoint`, unless the peer is
/// remembered to lack `alpn` (then [`PeerLacksProtocol`] at once, without
/// dialing). A new refusal is remembered.
pub async fn connect_alpn(
    endpoint: &Endpoint,
    destination: impl Into<EndpointAddr>,
    alpn: &[u8],
) -> Result<Connection, AlpnConnectError> {
    let destination = destination.into();
    let remote = destination.id;
    if peer_lacks_protocol(remote, alpn) {
        return Err(PeerLacksProtocol::new(remote, alpn).into());
    }
    match endpoint.connect(destination, alpn).await {
        Ok(connection) => Ok(connection),
        Err(error) if connect_error_is_alpn_refusal(&error) => {
            tracing::debug!(
                remote = %remote.fmt_short(),
                alpn = %String::from_utf8_lossy(alpn),
                "peer refused the ALPN; it needs to update"
            );
            remember_peer_lacks_protocol(remote, alpn);
            Err(PeerLacksProtocol::new(remote, alpn).into())
        }
        Err(error) => Err(error.into()),
    }
}

/// Whether `remote` is remembered to lack `alpn`.
#[must_use]
pub fn peer_lacks_protocol(remote: EndpointId, alpn: &[u8]) -> bool {
    with_table(|table| table.contains(remote, alpn, Instant::now()))
}

/// Remembers that `remote` refused `alpn`.
pub fn remember_peer_lacks_protocol(remote: EndpointId, alpn: &[u8]) {
    with_table(|table| table.remember(remote, alpn, Instant::now()));
}

/// `remote` connected in on `alpn`, so it speaks it: forgets a remembered
/// refusal.
pub fn note_peer_speaks_protocol(remote: EndpointId, alpn: &[u8]) {
    with_table(|table| table.forget(remote, alpn));
}

fn with_table<T>(operation: impl FnOnce(&mut RefusalTable) -> T) -> T {
    static TABLE: OnceLock<Mutex<RefusalTable>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        Mutex::new(RefusalTable::new(
            PEER_LACKS_PROTOCOL_CAPACITY,
            PEER_LACKS_PROTOCOL_TTL,
        ))
    });
    operation(&mut table.lock().unwrap_or_else(PoisonError::into_inner))
}

type RefusalKey = (EndpointId, Box<[u8]>);

/// Bounded (remote, ALPN) refusals with one shared lifetime.
///
/// Every entry lives for the same `ttl`, so insertion order is expiry order:
/// `order` is a FIFO of (key, recorded-at) and the oldest record is both the
/// first to expire and the one evicted at capacity. A record whose key was
/// forgotten or re-recorded since stays in `order` as a stale record until it
/// reaches the front, where it is dropped without touching `entries`. Both
/// collections hold at most `capacity` items.
#[derive(Debug)]
struct RefusalTable {
    entries: HashMap<RefusalKey, Instant>,
    order: VecDeque<(RefusalKey, Instant)>,
    capacity: usize,
    ttl: Duration,
}

impl RefusalTable {
    fn new(capacity: usize, ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            capacity: capacity.max(1),
            ttl,
        }
    }

    fn contains(&mut self, remote: EndpointId, alpn: &[u8], now: Instant) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let key = (remote, Box::<[u8]>::from(alpn));
        match self.entries.get(&key) {
            None => false,
            Some(recorded) if self.expired(*recorded, now) => {
                self.entries.remove(&key);
                false
            }
            Some(_) => true,
        }
    }

    fn remember(&mut self, remote: EndpointId, alpn: &[u8], now: Instant) {
        self.drop_expired_front(now);
        let key = (remote, Box::<[u8]>::from(alpn));
        if let Some(recorded) = self.entries.get(&key)
            && !self.expired(*recorded, now)
        {
            // Dials in flight before the first refusal land here; the first
            // refusal's lifetime stands.
            return;
        }
        while self.order.len() >= self.capacity {
            self.pop_front();
        }
        self.entries.insert(key.clone(), now);
        self.order.push_back((key, now));
    }

    fn forget(&mut self, remote: EndpointId, alpn: &[u8]) {
        if self.entries.is_empty() {
            return;
        }
        self.entries.remove(&(remote, Box::<[u8]>::from(alpn)));
    }

    fn expired(&self, recorded: Instant, now: Instant) -> bool {
        now.saturating_duration_since(recorded) >= self.ttl
    }

    fn drop_expired_front(&mut self, now: Instant) {
        while let Some((_, recorded)) = self.order.front() {
            if !self.expired(*recorded, now) {
                break;
            }
            self.pop_front();
        }
    }

    fn pop_front(&mut self) {
        if let Some((key, recorded)) = self.order.pop_front()
            && self.entries.get(&key) == Some(&recorded)
        {
            self.entries.remove(&key);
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
    fn refusal_table_remembers_per_remote_and_alpn_until_the_ttl() {
        let ttl = Duration::from_secs(60);
        let mut table = RefusalTable::new(8, ttl);
        let start = Instant::now();
        let (alice, bob) = (endpoint_id(201), endpoint_id(202));
        assert!(!table.contains(alice, b"/hub/new/1", start));

        table.remember(alice, b"/hub/new/1", start);
        assert!(table.contains(alice, b"/hub/new/1", start + ttl / 2));
        // Keyed by both halves.
        assert!(!table.contains(alice, b"/hub/other/1", start));
        assert!(!table.contains(bob, b"/hub/new/1", start));

        // A second refusal from an in-flight dial keeps the first lifetime.
        table.remember(alice, b"/hub/new/1", start + ttl / 2);
        assert!(!table.contains(alice, b"/hub/new/1", start + ttl));
        assert_eq!(table.len(), 0, "an expired entry is dropped when read");

        // Remembered again after expiry, then forgotten on inbound evidence.
        table.remember(alice, b"/hub/new/1", start + ttl * 2);
        assert!(table.contains(alice, b"/hub/new/1", start + ttl * 2));
        table.forget(alice, b"/hub/new/1");
        assert!(!table.contains(alice, b"/hub/new/1", start + ttl * 2));
    }

    #[test]
    fn refusal_table_is_bounded_and_evicts_the_oldest() {
        let mut table = RefusalTable::new(4, Duration::from_secs(60));
        let start = Instant::now();
        for seed in 0..10u8 {
            table.remember(
                endpoint_id(seed),
                b"/hub/new/1",
                start + Duration::from_millis(u64::from(seed)),
            );
            assert!(table.entries.len() <= 4);
            assert!(table.order.len() <= 4);
        }
        let now = start + Duration::from_secs(1);
        for seed in 0..6u8 {
            assert!(!table.contains(endpoint_id(seed), b"/hub/new/1", now));
        }
        for seed in 6..10u8 {
            assert!(table.contains(endpoint_id(seed), b"/hub/new/1", now));
        }

        // Stale records of forgotten keys are dropped first and never evict a
        // live entry early.
        let mut table = RefusalTable::new(2, Duration::from_secs(60));
        table.remember(endpoint_id(1), b"a", start);
        table.forget(endpoint_id(1), b"a");
        table.remember(endpoint_id(2), b"a", start);
        table.remember(endpoint_id(3), b"a", start);
        assert!(table.contains(endpoint_id(2), b"a", start));
        assert!(table.contains(endpoint_id(3), b"a", start));
        assert!(table.order.len() <= 2);
    }

    #[test]
    fn expired_records_leave_the_order_queue_on_the_next_refusal() {
        let ttl = Duration::from_secs(60);
        let mut table = RefusalTable::new(16, ttl);
        let start = Instant::now();
        for seed in 0..5u8 {
            table.remember(endpoint_id(seed), b"a", start);
        }
        table.remember(endpoint_id(99), b"a", start + ttl);
        assert_eq!(table.order.len(), 1);
        assert_eq!(table.len(), 1);
    }
}
