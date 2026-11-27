//! Outbound connections a client keeps between requests (A-12): one per local
//! endpoint, destination and protocol, reused while it idles less than the pool's quiet
//! period and closed once it idled that long with no request on it. The
//! handlers on the other side close a connection that carried no request for
//! [`CONNECTION_IDLE_TIMEOUT`], so a reused connection never meets that close
//! mid-request.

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
/// How long a handler keeps a connection that carries no request before it
/// closes it.
pub const CONNECTION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Pooled connections one pool keeps; each holds one of its dialer's
/// connection permits, so the rest stay free for new destinations.
const MAX_POOLED_CONNECTIONS: usize = 8;

type PoolKey = (IrohEndpointId, IrohEndpointId, HubProtocol);
const MAX_DIAL_KEYS_PER_SOURCE: usize = 4;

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
    connections: Mutex<HashMap<PoolKey, PooledConnection>>,
    dials: Mutex<HashMap<PoolKey, Weak<DialSlot>>>,
    dial_capacity: Arc<tokio::sync::Semaphore>,
}

impl PoolState {
    fn lock(&self) -> MutexGuard<'_, HashMap<PoolKey, PooledConnection>> {
        self.connections
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
}

#[derive(Debug)]
struct PooledConnection {
    connection: Arc<HubConnection>,
    last_used: Instant,
    in_flight: usize,
    typing_sequence: Arc<std::sync::atomic::AtomicU64>,
}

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
        Self::with_max_idle(MAX_REUSE_IDLE)
    }
}

impl ConnectionPool {
    /// A pool whose connections close after `max_idle` without a request.
    /// Tests shorten it; every client uses [`MAX_REUSE_IDLE`].
    #[must_use]
    pub fn with_max_idle(max_idle: Duration) -> Self {
        Self(Arc::new(PoolState {
            max_idle,
            connections: Mutex::new(HashMap::new()),
            dials: Mutex::new(HashMap::new()),
            dial_capacity: Arc::new(tokio::sync::Semaphore::new(MAX_POOLED_CONNECTIONS)),
        }))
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

    /// The registry holds at most eight active keys, four per authenticated
    /// local source. Waiting futures own weak-registry slots and are cancelled
    /// normally by the caller's existing absolute connect deadline.
    pub(crate) async fn dial_guard(
        &self,
        local: IrohEndpointId,
        destination: IrohEndpointId,
        protocol: HubProtocol,
    ) -> Result<DialGuard, ProtocolResourceError> {
        let key = (local, destination, protocol);
        let slot = {
            let mut dials = self
                .0
                .dials
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            dials.retain(|_, slot| slot.strong_count() > 0);
            if let Some(slot) = dials.get(&key).and_then(Weak::upgrade) {
                slot
            } else {
                if dials.keys().filter(|key| key.0 == local).count() >= MAX_DIAL_KEYS_PER_SOURCE {
                    return Err(ProtocolResourceError::EndpointConnectionLimit);
                }
                let capacity = Arc::clone(&self.0.dial_capacity)
                    .try_acquire_owned()
                    .map_err(|_| ProtocolResourceError::ConnectionLimit)?;
                let slot = Arc::new(DialSlot {
                    lock: Arc::new(tokio::sync::Mutex::new(())),
                    _capacity: capacity,
                });
                dials.insert(key, Arc::downgrade(&slot));
                slot
            }
        };
        let lock = Arc::clone(&slot.lock).lock_owned().await;
        Ok(DialGuard {
            _slot: slot,
            _lock: lock,
        })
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
        let max_idle = self.0.max_idle;
        let mut pooled = self.lock();
        pooled.retain(|_, entry| {
            !entry.connection.is_closed()
                && (entry.in_flight > 0
                    || now.saturating_duration_since(entry.last_used) < max_idle)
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

    /// Whether a live pooled connection to `destination` exists, counting the
    /// check as one request and returning it to the pool at once.
    #[must_use]
    pub fn has_live_connection(
        &self,
        local: IrohEndpointId,
        destination: IrohEndpointId,
        protocol: HubProtocol,
    ) -> bool {
        let Some(request) = self.checkout(local, destination, protocol) else {
            return false;
        };
        request.finish(true);
        true
    }

    /// Pools a new connection carrying one request, dropping the least
    /// recently used one past [`MAX_POOLED_CONNECTIONS`], and closes it once
    /// it idles. A connection already closed, as one whose endpoint stopped
    /// while it was dialed ([`Self::close_from`]), carries the request
    /// unpooled.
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
            if !pooled.contains_key(&key) && pooled.len() >= MAX_POOLED_CONNECTIONS {
                let oldest = pooled
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used)
                    .map(|(key, _)| *key);
                if let Some(oldest) = oldest {
                    pooled.remove(&oldest);
                }
            }
            pooled.insert(
                key,
                PooledConnection {
                    connection,
                    last_used: Instant::now(),
                    in_flight: 1,
                    typing_sequence: Arc::clone(&typing_sequence),
                },
            );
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

    /// Ends one request on `connection`: after a failure the connection leaves
    /// the pool, and closes once its other requests end.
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
        if !succeeded {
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
            let idle_until = entry.last_used + pool.max_idle;
            if entry.in_flight > 0 {
                // A request in flight keeps the connection; its settle restarts
                // the quiet period.
                now + pool.max_idle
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
