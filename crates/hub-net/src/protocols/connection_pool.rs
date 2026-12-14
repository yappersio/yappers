//! Outbound connections a client keeps between requests (A-12): one per local
//! endpoint, destination and protocol, reused while it idles less than the pool's quiet
//! period and closed once it idled that long with no request on it. The
//! handlers on the other side close a connection that carried no request for
//! their idle timeout, so a reused connection never meets that close
//! mid-request.
//!
//! Mailbox stores are infrastructure that periodic work visits: their links
//! keep a longer quiet period than person-to-person protocols, so a check
//! every 10-30 seconds reuses the authenticated QUIC connection instead of
//! paying a new handshake each time. A destination no configured work names
//! still uses the short period; the kind, never latency, chooses it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, Weak},
    time::Duration,
};

use tokio::time::Instant;

use crate::{HubConnection, HubProtocol, IrohEndpointId, ProtocolResourceError};
use std::ops::Deref;

/// How long a pooled connection may sit unused and still carry the next
/// request: well inside the handlers' idle close.
const MAX_REUSE_IDLE: Duration = Duration::from_secs(15);
/// How long a mailbox link may sit unused. Periodic mailbox checks run inside
/// this window, and the mailbox handler keeps its side for
/// `hub-net`'s mailbox idle close.
const MAILBOX_REUSE_IDLE: Duration = Duration::from_secs(40);
/// How long a handler keeps a connection that carries no request before it
/// closes it.
pub const CONNECTION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Pooled connections one pool keeps. Idle ones still close after the quiet
/// period; the bound only stops a busy account that talks to many peers
/// within it from evicting and re-handshaking on every rotation, as the old
/// eight-slot pool did. A pooled connection holds the permit of the client
/// that dialed it; the friend-packet clients sharing one pool are made per
/// send, so the pool's size never exhausts a live client's own permits.
const MAX_POOLED_CONNECTIONS: usize = 32;
/// Interactive dials one pool runs at once: a person's send waits for a place
/// instead of failing while other dials are busy.
const MAX_INTERACTIVE_DIALS: usize = 16;
/// Background retries are peer-driven, so past this many concurrent dials they
/// fail fast and retry on their own schedule; unreachable peers cannot queue
/// unbounded work or take the interactive lane's places.
const MAX_BACKGROUND_DIALS: usize = 8;

type PoolKey = (IrohEndpointId, IrohEndpointId, HubProtocol);

/// Who asked for a dial. Background retries never wait for capacity and keep
/// their own place, so a burst of unreachable peers cannot starve a send a
/// person just made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialClass {
    /// A dial a person's action needs now; it waits for a place.
    Interactive,
    /// A retry driven by a peer's schedule; it fails fast when its lane is
    /// full and tries again on its own schedule.
    Background,
}

/// The connections a client, its clones and every client handed the same
/// pool reuse. A connection leaves the pool once a request on it failed, once
/// it closed, once it idled [`MAX_REUSE_IDLE`] with no request in flight,
/// when the pool closes it, or once the network running its local endpoint
/// stops ([`Self::close_from`]).
#[derive(Clone, Debug)]
pub struct ConnectionPool(Arc<PoolState>);

#[derive(Debug)]
struct PoolState {
    max_idle: Duration,
    mailbox_max_idle: Duration,
    max_pooled: usize,
    connections: Mutex<HashMap<PoolKey, PooledConnection>>,
    dials: Mutex<HashMap<PoolKey, Weak<DialSlot>>>,
    interactive_dials: Arc<tokio::sync::Semaphore>,
    background_dials: Arc<tokio::sync::Semaphore>,
}

impl PoolState {
    fn lock(&self) -> MutexGuard<'_, HashMap<PoolKey, PooledConnection>> {
        self.connections
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// The quiet period of a pooled link by the protocol it carries.
    fn idle_for(&self, protocol: HubProtocol) -> Duration {
        match protocol {
            HubProtocol::Mailbox => self.mailbox_max_idle,
            _ => self.max_idle,
        }
    }
}

#[derive(Debug)]
struct PooledConnection {
    connection: Arc<HubConnection>,
    last_used: Instant,
    in_flight: usize,
    /// Requests in a row that failed on this still-open connection.
    failures: u8,
    typing_sequence: Arc<std::sync::atomic::AtomicU64>,
}

/// 0.0.3 review L4: failed requests in a row an open connection may see before it leaves the
/// pool. A deadline or a peer's refusal says nothing about the link; a closed connection always
/// leaves at once.
const FAILURES_BEFORE_EVICTION: u8 = 2;

#[derive(Debug)]
struct DialSlot {
    lock: Arc<tokio::sync::Mutex<()>>,
    _capacity: tokio::sync::OwnedSemaphorePermit,
}
#[derive(Debug)]
pub(crate) struct DialGuard {
    _slot: Arc<DialSlot>,
    _lock: tokio::sync::OwnedMutexGuard<()>,
}
/// One exact connection request. Cancellation and every early return fail it;
/// only completion of the entire exchange can commit success.
#[derive(Debug)]
pub(crate) struct PooledRequest {
    pool: ConnectionPool,
    key: PoolKey,
    connection: Arc<HubConnection>,
    succeeded: bool,
    typing_sequence: Arc<std::sync::atomic::AtomicU64>,
}
impl Deref for PooledRequest {
    type Target = HubConnection;
    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}
impl PooledRequest {
    /// Retains the exact exporter-bearing connection for connection-scoped reader state.
    pub(crate) fn connection(&self) -> Arc<HubConnection> {
        Arc::clone(&self.connection)
    }

    pub(crate) fn next_typing_sequence(&self) -> Option<u64> {
        self.typing_sequence
            .fetch_update(
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |seq| seq.checked_add(1),
            )
            .ok()
            .map(|old| old + 1)
    }
    pub(crate) fn finish(mut self, succeeded: bool) {
        self.succeeded = succeeded;
    }
}
impl Drop for PooledRequest {
    fn drop(&mut self) {
        self.pool.settle(self.key, &self.connection, self.succeeded);
    }
}

impl Default for ConnectionPool {
    fn default() -> Self {
        Self::with_idle(MAX_REUSE_IDLE, MAILBOX_REUSE_IDLE)
    }
}

impl ConnectionPool {
    /// A pool whose connections close after `max_idle` without a request.
    /// Tests shorten it, every protocol included; production pools use
    /// [`Self::default`]'s per-protocol periods.
    #[must_use]
    pub fn with_max_idle(max_idle: Duration) -> Self {
        Self::with_idle(max_idle, max_idle)
    }

    fn with_idle(max_idle: Duration, mailbox_max_idle: Duration) -> Self {
        Self::with_limits(max_idle, mailbox_max_idle, MAX_POOLED_CONNECTIONS)
    }

    fn with_limits(max_idle: Duration, mailbox_max_idle: Duration, max_pooled: usize) -> Self {
        Self(Arc::new(PoolState {
            max_idle,
            mailbox_max_idle,
            max_pooled,
            connections: Mutex::new(HashMap::new()),
            dials: Mutex::new(HashMap::new()),
            interactive_dials: Arc::new(tokio::sync::Semaphore::new(MAX_INTERACTIVE_DIALS)),
            background_dials: Arc::new(tokio::sync::Semaphore::new(MAX_BACKGROUND_DIALS)),
        }))
    }

    #[cfg(test)]
    fn with_idle_for_test(max_idle: Duration, mailbox_max_idle: Duration) -> Self {
        Self::with_idle(max_idle, mailbox_max_idle)
    }

    #[cfg(test)]
    fn with_test_limits(max_idle: Duration, max_pooled: usize) -> Self {
        Self::with_limits(max_idle, max_idle, max_pooled)
    }

    /// How many connections the pool holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether the pool holds no connection.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<PoolKey, PooledConnection>> {
        self.0.lock()
    }

    /// Closes and lets go of every pooled connection the local endpoint `local` dialed, for the
    /// network that stops it: a connection keeps its endpoint's sockets bound for as long as it
    /// is held, so a pooled one would keep a pinned port from the next start for up to the quiet
    /// period. A request still in flight holds its connection until it ends.
    pub fn close_from(&self, local: IrohEndpointId) {
        let closed: Vec<PooledConnection> = self
            .lock()
            .extract_if(|key, _| key.0 == local)
            .map(|(_, entry)| entry)
            .collect();
        for entry in closed {
            entry.connection.close(0u8.into(), b"stopped");
        }
    }

    /// One dial to `destination`, sharing an in-flight dial to the same key.
    /// Interactive dials wait for a place; background retries fail fast once
    /// their own bounded lane is full. Waiting futures own weak-registry slots
    /// and are cancelled normally by the caller's existing absolute connect
    /// deadline.
    pub(crate) async fn dial_guard(
        &self,
        class: DialClass,
        local: IrohEndpointId,
        destination: IrohEndpointId,
        protocol: HubProtocol,
    ) -> Result<DialGuard, ProtocolResourceError> {
        let key = (local, destination, protocol);
        if let Some(slot) = self.existing_dial(key) {
            return Ok(self.wait_for(slot).await);
        }
        let capacity = match class {
            DialClass::Interactive => Arc::clone(&self.0.interactive_dials)
                .acquire_owned()
                .await
                .map_err(|_| ProtocolResourceError::ConnectionLimit)?,
            DialClass::Background => Arc::clone(&self.0.background_dials)
                .try_acquire_owned()
                .map_err(|_| ProtocolResourceError::ConnectionLimit)?,
        };
        let slot = {
            let mut dials = self
                .0
                .dials
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            dials.retain(|_, slot| slot.strong_count() > 0);
            if let Some(slot) = dials.get(&key).and_then(Weak::upgrade) {
                // Another caller registered the same key while we waited.
                drop(capacity);
                slot
            } else {
                let slot = Arc::new(DialSlot {
                    lock: Arc::new(tokio::sync::Mutex::new(())),
                    _capacity: capacity,
                });
                dials.insert(key, Arc::downgrade(&slot));
                slot
            }
        };
        Ok(self.wait_for(slot).await)
    }

    fn existing_dial(&self, key: PoolKey) -> Option<Arc<DialSlot>> {
        let mut dials = self
            .0
            .dials
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        dials.retain(|_, slot| slot.strong_count() > 0);
        dials.get(&key).and_then(Weak::upgrade)
    }

    async fn wait_for(&self, slot: Arc<DialSlot>) -> DialGuard {
        let lock = Arc::clone(&slot.lock).lock_owned().await;
        DialGuard {
            _slot: slot,
            _lock: lock,
        }
    }

    /// The pooled connection to `destination` when it is open and idled less
    /// than the quiet period, counted as carrying one more request until its
    /// request lease drops; drops every connection that is not.
    pub(crate) fn checkout(
        &self,
        local: IrohEndpointId,
        destination: IrohEndpointId,
        protocol: HubProtocol,
    ) -> Option<PooledRequest> {
        let now = Instant::now();
        let mut pooled = self.lock();
        pooled.retain(|key, entry| {
            !entry.connection.is_closed()
                && (entry.in_flight > 0
                    || now.saturating_duration_since(entry.last_used) < self.0.idle_for(key.2))
        });
        let entry = pooled.get_mut(&(local, destination, protocol))?;
        entry.last_used = now;
        entry.in_flight += 1;
        Some(PooledRequest {
            pool: self.clone(),
            key: (local, destination, protocol),
            connection: Arc::clone(&entry.connection),
            typing_sequence: Arc::clone(&entry.typing_sequence),
            succeeded: false,
        })
    }

    /// Pools a new connection carrying one request, evicting only an idle
    /// connection past the pool's bound and closing it. A connection carrying
    /// a request is never evicted; when every pooled one is busy the new
    /// connection carries its request unpooled. A connection already closed,
    /// as one whose endpoint stopped while it was dialed
    /// ([`Self::close_from`]), carries the request unpooled.
    pub(crate) fn insert(
        &self,
        local: IrohEndpointId,
        protocol: HubProtocol,
        connection: Arc<HubConnection>,
    ) -> PooledRequest {
        let key = (local, connection.remote_id(), protocol);
        let leased = Arc::clone(&connection);
        let typing_sequence = Arc::new(std::sync::atomic::AtomicU64::new(0));
        if connection.is_closed() {
            return PooledRequest {
                pool: self.clone(),
                key,
                connection: leased,
                typing_sequence,
                succeeded: false,
            };
        }
        let watched = Arc::downgrade(&connection);
        {
            let mut pooled = self.lock();
            if !pooled.contains_key(&key) && pooled.len() >= self.0.max_pooled {
                let oldest_idle = pooled
                    .iter()
                    .filter(|(_, entry)| entry.in_flight == 0)
                    .min_by_key(|(_, entry)| entry.last_used)
                    .map(|(key, _)| *key);
                let Some(oldest_idle) = oldest_idle else {
                    // Every pooled connection carries a request: this one runs
                    // unpooled rather than evicting work in flight.
                    drop(pooled);
                    return PooledRequest {
                        pool: self.clone(),
                        key,
                        connection: leased,
                        typing_sequence,
                        succeeded: false,
                    };
                };
                if let Some(entry) = pooled.remove(&oldest_idle) {
                    entry.connection.close(0u8.into(), b"evicted");
                }
            }
            if let Some(previous) = pooled.insert(
                key,
                PooledConnection {
                    connection,
                    last_used: Instant::now(),
                    in_flight: 1,
                    failures: 0,
                    typing_sequence: Arc::clone(&typing_sequence),
                },
            ) && previous.in_flight == 0
            {
                previous.connection.close(0u8.into(), b"replaced");
            }
        }
        tokio::spawn(close_when_idle(Arc::downgrade(&self.0), key, watched));
        PooledRequest {
            pool: self.clone(),
            key,
            connection: leased,
            typing_sequence,
            succeeded: false,
        }
    }

    /// Ends one request on `connection`: after a failure on a closed connection, or the
    /// second failure in a row on an open one, the connection leaves the pool and closes once
    /// its other requests end (L4: one refused or timed-out request no longer drops a healthy
    /// link and forces a fresh dial).
    fn settle(&self, key: PoolKey, connection: &Arc<HubConnection>, succeeded: bool) {
        let mut pooled = self.lock();
        let Some(entry) = pooled
            .get_mut(&key)
            .filter(|entry| Arc::ptr_eq(&entry.connection, connection))
        else {
            return;
        };
        entry.in_flight = entry.in_flight.saturating_sub(1);
        entry.last_used = Instant::now();
        if succeeded {
            entry.failures = 0;
            return;
        }
        entry.failures = entry.failures.saturating_add(1);
        if connection.is_closed() || entry.failures >= FAILURES_BEFORE_EVICTION {
            pooled.remove(&key);
        }
    }
}

/// Closes the pooled connection `watched` once it carried no request for the
/// pool's quiet period; ends as soon as it left the pool or the pool is gone.
async fn close_when_idle(pool: Weak<PoolState>, key: PoolKey, watched: Weak<HubConnection>) {
    loop {
        let wake_at = {
            let Some(pool) = pool.upgrade() else {
                return;
            };
            let mut pooled = pool.lock();
            let Some(entry) = pooled
                .get(&key)
                .filter(|entry| std::ptr::eq(Arc::as_ptr(&entry.connection), watched.as_ptr()))
            else {
                return;
            };
            let now = Instant::now();
            let idle = pool.idle_for(key.2);
            let idle_until = entry.last_used + idle;
            if entry.in_flight > 0 {
                // A request in flight keeps the connection; its settle restarts
                // the quiet period.
                now + idle
            } else if idle_until > now {
                idle_until
            } else {
                if let Some(entry) = pooled.remove(&key) {
                    entry.connection.close(0u8.into(), b"idle");
                }
                return;
            }
        };
        tokio::time::sleep_until(wake_at).await;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::{EndpointConfig, EndpointMode, HubDialer, IrohEndpoint};
    use iroh::{SecretKey, endpoint::Connection};
    use tokio::time::timeout;

    fn id(marker: u8) -> IrohEndpointId {
        SecretKey::from_bytes(&[marker; 32]).public()
    }

    async fn endpoint(marker: u8) -> IrohEndpoint {
        EndpointConfig::new(
            SecretKey::from_bytes(&[marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap()
    }

    async fn dial(
        client: &IrohEndpoint,
        server: &IrohEndpoint,
        protocol: HubProtocol,
    ) -> (Arc<HubConnection>, Connection) {
        let accept = async { server.accept().await.unwrap().await.unwrap() };
        let dialer = HubDialer::new(protocol);
        let connect = dialer.connect(client, server.addr());
        let (incoming, outgoing) = tokio::join!(accept, connect);
        (Arc::new(outgoing.unwrap()), incoming)
    }

    #[test]
    fn the_default_pool_keeps_mailbox_links_longer_than_other_protocols() {
        let pool = ConnectionPool::default();
        assert_eq!(pool.0.idle_for(HubProtocol::Mailbox), MAILBOX_REUSE_IDLE);
        assert_eq!(pool.0.idle_for(HubProtocol::FriendPacket), MAX_REUSE_IDLE);
    }

    #[tokio::test]
    async fn background_dials_keep_their_own_places_and_never_starve_an_interactive_dial() {
        let pool = ConnectionPool::default();
        let local = id(0x11);
        let mut background = Vec::new();
        for marker in 0..MAX_BACKGROUND_DIALS {
            background.push(
                pool.dial_guard(
                    DialClass::Background,
                    local,
                    id(u8::try_from(marker).unwrap()),
                    HubProtocol::FriendPacket,
                )
                .await
                .unwrap(),
            );
        }
        // A flood of unreachable peers spends only the background lane, and
        // its own cap refuses further work instead of queueing it.
        assert!(matches!(
            pool.dial_guard(
                DialClass::Background,
                local,
                id(0xee),
                HubProtocol::FriendPacket,
            )
            .await,
            Err(ProtocolResourceError::ConnectionLimit)
        ));
        // The old four-key registry rejected the fifth dial outright. A
        // person's send now has its own lane and gets a place at once.
        let interactive = pool
            .dial_guard(
                DialClass::Interactive,
                local,
                id(0xef),
                HubProtocol::FriendPacket,
            )
            .await
            .unwrap();
        drop(interactive);
        drop(background);
    }

    #[tokio::test]
    async fn an_interactive_dial_waits_for_a_place_instead_of_failing() {
        let pool = ConnectionPool::default();
        let local = id(0x21);
        let mut guards = Vec::new();
        for marker in 0..MAX_INTERACTIVE_DIALS {
            guards.push(
                pool.dial_guard(
                    DialClass::Interactive,
                    local,
                    id(u8::try_from(marker).unwrap()),
                    HubProtocol::FriendPacket,
                )
                .await
                .unwrap(),
            );
        }
        let waiter = tokio::spawn({
            let pool = pool.clone();
            async move {
                pool.dial_guard(
                    DialClass::Interactive,
                    local,
                    id(0xee),
                    HubProtocol::FriendPacket,
                )
                .await
            }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiter.is_finished(), "a full lane makes the dial wait");
        drop(guards.pop());
        let guard = timeout(Duration::from_secs(1), waiter)
            .await
            .expect("the queued dial gets the released place")
            .unwrap()
            .unwrap();
        drop(guard);
        drop(guards);
    }

    #[tokio::test]
    async fn an_in_flight_connection_is_never_evicted_and_a_busy_pool_runs_unpooled() {
        let client = endpoint(0xc1).await;
        let mut peers = Vec::new();
        let mut connections = Vec::new();
        let mut incoming = Vec::new();
        for marker in 0..4_u8 {
            let server = endpoint(0xc2 + marker).await;
            server.set_alpns(vec![HubProtocol::FriendPacket.alpn().to_vec()]);
            let (connection, accepted) = dial(&client, &server, HubProtocol::FriendPacket).await;
            peers.push(server);
            connections.push(connection);
            incoming.push(accepted);
        }
        let pool = ConnectionPool::with_test_limits(Duration::from_secs(60), 2);
        let first = pool.insert(
            client.id(),
            HubProtocol::FriendPacket,
            Arc::clone(&connections[0]),
        );
        pool.insert(
            client.id(),
            HubProtocol::FriendPacket,
            Arc::clone(&connections[1]),
        )
        .finish(true);
        assert_eq!(pool.len(), 2);

        // The idle second connection leaves; the one carrying a request stays.
        pool.insert(
            client.id(),
            HubProtocol::FriendPacket,
            Arc::clone(&connections[2]),
        )
        .finish(true);
        assert_eq!(pool.len(), 2);
        pool.checkout(client.id(), peers[0].id(), HubProtocol::FriendPacket)
            .expect("first is still pooled")
            .finish(true);
        assert!(
            pool.checkout(client.id(), peers[1].id(), HubProtocol::FriendPacket)
                .is_none()
        );
        timeout(Duration::from_secs(1), connections[1].closed())
            .await
            .expect("an evicted idle connection closes");

        // With every pooled connection busy, the new one runs unpooled.
        let second = pool
            .checkout(client.id(), peers[2].id(), HubProtocol::FriendPacket)
            .expect("the third connection is pooled");
        let unpooled = pool.insert(
            client.id(),
            HubProtocol::FriendPacket,
            Arc::clone(&connections[3]),
        );
        assert_eq!(pool.len(), 2);
        assert!(
            pool.checkout(client.id(), peers[3].id(), HubProtocol::FriendPacket)
                .is_none()
        );
        assert!(!unpooled.connection().is_closed());

        drop((first, second, unpooled));
        drop(incoming);
        for peer in peers {
            peer.close().await;
        }
        client.close().await;
    }

    /// 0.0.3 review L4: one failed request (a deadline, a refusal) evicted and later closed a
    /// healthy pooled link, so the next send dialed again. An open link stays after one
    /// failure; a second in a row, or a closed link, leaves.
    #[tokio::test]
    async fn one_failed_request_keeps_a_healthy_pooled_link() {
        let client = endpoint(0xd1).await;
        let server = endpoint(0xd2).await;
        server.set_alpns(vec![HubProtocol::FriendPacket.alpn().to_vec()]);
        let (connection, _incoming) = dial(&client, &server, HubProtocol::FriendPacket).await;
        let pool = ConnectionPool::with_test_limits(Duration::from_secs(60), 4);
        pool.insert(
            client.id(),
            HubProtocol::FriendPacket,
            Arc::clone(&connection),
        )
        .finish(true);
        pool.checkout(client.id(), server.id(), HubProtocol::FriendPacket)
            .expect("pooled")
            .finish(false);
        let again = pool
            .checkout(client.id(), server.id(), HubProtocol::FriendPacket)
            .expect("one failure keeps an open link");
        again.finish(false);
        assert!(
            pool.checkout(client.id(), server.id(), HubProtocol::FriendPacket)
                .is_none(),
            "a second failure in a row evicts it"
        );
        server.close().await;
        client.close().await;
    }

    #[test]
    fn the_default_pool_holds_more_than_a_handful_of_peers() {
        assert!(
            ConnectionPool::default().0.max_pooled > 8,
            "the pool no longer thrashes at the old eight-peer bound"
        );
    }

    #[tokio::test]
    async fn a_periodic_mailbox_use_reuses_its_link_while_a_stranger_protocol_drops() {
        let client = endpoint(0xb1).await;
        let server = endpoint(0xb2).await;
        server.set_alpns(vec![
            HubProtocol::Mailbox.alpn().to_vec(),
            HubProtocol::FriendPacket.alpn().to_vec(),
        ]);
        // The ordinary quiet period is 60 ms here; only the mailbox protocol
        // gets the longer one, as it does in production.
        let pool = ConnectionPool::with_idle_for_test(
            Duration::from_millis(60),
            Duration::from_millis(240),
        );
        let (mailbox, _mailbox_incoming) = dial(&client, &server, HubProtocol::Mailbox).await;
        let (stranger, _stranger_incoming) =
            dial(&client, &server, HubProtocol::FriendPacket).await;
        pool.insert(client.id(), HubProtocol::Mailbox, mailbox)
            .finish(true);
        pool.insert(client.id(), HubProtocol::FriendPacket, stranger)
            .finish(true);
        assert_eq!(pool.len(), 2);

        // A check inside the long quiet period reuses the authenticated link.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let lease = pool
            .checkout(client.id(), server.id(), HubProtocol::Mailbox)
            .expect("a mailbox link survives between periodic checks");
        lease.finish(true);
        assert_eq!(pool.len(), 1, "the stranger protocol link has expired");

        // Past the long period the mailbox link closes like any other.
        tokio::time::sleep(Duration::from_millis(280)).await;
        assert!(
            pool.checkout(client.id(), server.id(), HubProtocol::Mailbox)
                .is_none()
        );
        assert!(pool.is_empty());

        client.close().await;
        server.close().await;
    }
}
