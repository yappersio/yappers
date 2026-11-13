//! The blob connections an account reuses across fetches (P7 5.4): one per
//! holder endpoint, dialed through [`crate::connect_alpn`] with the fetch
//! transport config, kept [`BLOB_POOL_IDLE`] after its last user and at most
//! [`BLOB_POOL_MAX_CONNECTIONS`]. A second fetch to a holder that is still in
//! the pool therefore costs no handshake.
//!
//! Only the blob protocol uses this pool. A connection that closed is
//! replaced on the next fetch; a fetch that failed keeps its own GET stream's
//! failure to itself, and the connection is closed and forgotten only when it
//! closed underneath or idled out.
//!
//! One dial at a time runs per holder. Concurrent first users wait for that
//! dial and then share its connection.

use std::{
    collections::HashMap,
    ops::Deref,
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use iroh::{
    Endpoint, EndpointAddr, EndpointId,
    endpoint::{Connection, QuicTransportConfig},
};
use tokio::time::Instant;

use crate::{AlpnConnectError, connect_alpn_with_transport};

/// How long a pooled blob connection may sit unused before it is closed:
/// under the provider's 30 s idle close.
pub const BLOB_POOL_IDLE: Duration = Duration::from_secs(20);
/// The most blob connections one pool keeps.
pub const BLOB_POOL_MAX_CONNECTIONS: usize = 32;

type PoolKey = (EndpointId, EndpointId);

/// The connections every clone of this pool shares. See the module doc.
#[derive(Clone, Debug)]
pub struct BlobConnectionPool(Arc<PoolState>);

impl Default for BlobConnectionPool {
    fn default() -> Self {
        Self::with_max_idle(BLOB_POOL_IDLE)
    }
}

#[derive(Debug)]
struct PoolState {
    max_idle: Duration,
    connections: Mutex<HashMap<PoolKey, Pooled>>,
    dials: Mutex<HashMap<PoolKey, Weak<DialSlot>>>,
    next_generation: AtomicU64,
    dials_made: AtomicU64,
}

#[derive(Debug)]
struct Pooled {
    connection: Connection,
    last_used: Instant,
    users: usize,
    generation: u64,
}

#[derive(Debug)]
struct DialSlot {
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl PoolState {
    fn lock(&self) -> MutexGuard<'_, HashMap<PoolKey, Pooled>> {
        self.connections
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
}

/// One fetch's use of a pooled connection; the pool counts it as a user until
/// this drops.
#[derive(Debug)]
pub struct PooledBlobConnection {
    pool: BlobConnectionPool,
    key: PoolKey,
    generation: u64,
    connection: Connection,
}

impl Deref for PooledBlobConnection {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl PooledBlobConnection {
    /// The connection itself, for handing to a blob GET.
    #[must_use]
    pub fn connection(&self) -> Connection {
        self.connection.clone()
    }
}

impl Drop for PooledBlobConnection {
    fn drop(&mut self) {
        self.pool.release(self.key, self.generation);
    }
}

impl BlobConnectionPool {
    /// A pool whose connections close after `max_idle` without a user.
    #[must_use]
    pub fn with_max_idle(max_idle: Duration) -> Self {
        Self(Arc::new(PoolState {
            max_idle,
            connections: Mutex::new(HashMap::new()),
            dials: Mutex::new(HashMap::new()),
            next_generation: AtomicU64::new(0),
            dials_made: AtomicU64::new(0),
        }))
    }

    /// How many connections the pool holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.lock().len()
    }

    /// Whether the pool holds no connection.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many blob dials this pool made, for tests.
    #[must_use]
    pub fn dial_count(&self) -> u64 {
        self.0.dials_made.load(Ordering::Relaxed)
    }

    /// Forgets and closes every pooled connection `local` dialed: the network
    /// that bound it is stopping, and a held connection would keep its sockets
    /// bound.
    pub fn close_from(&self, local: EndpointId) {
        let mut closed = Vec::new();
        self.0.lock().retain(|key, entry| {
            if key.0 == local {
                closed.push(entry.connection.clone());
                false
            } else {
                true
            }
        });
        for connection in closed {
            connection.close(0_u8.into(), b"stopped");
        }
    }

    /// The pooled connection to `destination`, or a fresh dial on the blob
    /// ALPN with `transport`; at most one dial per holder runs at a time.
    pub async fn connection(
        &self,
        endpoint: &Endpoint,
        destination: EndpointAddr,
        transport: Option<QuicTransportConfig>,
    ) -> Result<PooledBlobConnection, AlpnConnectError> {
        let key = (endpoint.id(), destination.id);
        if let Some(connection) = self.checkout(key) {
            return Ok(connection);
        }
        let slot = self.dial_slot(key);
        let _dial = slot.lock.clone().lock_owned().await;
        if let Some(connection) = self.checkout(key) {
            return Ok(connection);
        }
        self.0.dials_made.fetch_add(1, Ordering::Relaxed);
        let connection =
            connect_alpn_with_transport(endpoint, destination, iroh_blobs::ALPN, transport).await?;
        Ok(self.insert(key, connection))
    }

    fn checkout(&self, key: PoolKey) -> Option<PooledBlobConnection> {
        let now = Instant::now();
        let max_idle = self.0.max_idle;
        let mut pooled = self.0.lock();
        pooled.retain(|_, entry| {
            entry.connection.close_reason().is_none()
                && (entry.users > 0 || now.saturating_duration_since(entry.last_used) < max_idle)
        });
        let entry = pooled.get_mut(&key)?;
        entry.users += 1;
        entry.last_used = now;
        Some(PooledBlobConnection {
            pool: self.clone(),
            key,
            generation: entry.generation,
            connection: entry.connection.clone(),
        })
    }

    fn dial_slot(&self, key: PoolKey) -> Arc<DialSlot> {
        let mut dials = self
            .0
            .dials
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        dials.retain(|_, slot| slot.strong_count() > 0);
        if let Some(slot) = dials.get(&key).and_then(Weak::upgrade) {
            return slot;
        }
        let slot = Arc::new(DialSlot {
            lock: Arc::new(tokio::sync::Mutex::new(())),
        });
        dials.insert(key, Arc::downgrade(&slot));
        slot
    }

    fn insert(&self, key: PoolKey, connection: Connection) -> PooledBlobConnection {
        let generation = self.0.next_generation.fetch_add(1, Ordering::Relaxed);
        {
            let mut pooled = self.0.lock();
            if !pooled.contains_key(&key) && pooled.len() >= BLOB_POOL_MAX_CONNECTIONS {
                let oldest = pooled
                    .iter()
                    .min_by_key(|(_, entry)| (entry.users > 0, entry.last_used))
                    .map(|(key, _)| *key);
                if let Some(oldest) = oldest
                    && let Some(entry) = pooled.remove(&oldest)
                {
                    entry.connection.close(0_u8.into(), b"pool full");
                }
            }
            pooled.insert(
                key,
                Pooled {
                    connection: connection.clone(),
                    last_used: Instant::now(),
                    users: 1,
                    generation,
                },
            );
        }
        spawn_idle_close(Arc::downgrade(&self.0), key, generation);
        PooledBlobConnection {
            pool: self.clone(),
            key,
            generation,
            connection,
        }
    }

    fn release(&self, key: PoolKey, generation: u64) {
        {
            let mut pooled = self.0.lock();
            let Some(entry) = pooled
                .get_mut(&key)
                .filter(|entry| entry.generation == generation)
            else {
                return;
            };
            entry.users = entry.users.saturating_sub(1);
            entry.last_used = Instant::now();
        }
        spawn_idle_close(Arc::downgrade(&self.0), key, generation);
    }
}

/// Starts watching the pooled entry `generation`; see [`close_when_idle`].
fn spawn_idle_close(pool: Weak<PoolState>, key: PoolKey, generation: u64) {
    tokio::spawn(close_when_idle(pool, key, generation));
}

/// Closes the pooled entry `generation` once it has no user for the pool's
/// idle period; ends as soon as the entry left or was replaced.
async fn close_when_idle(pool: Weak<PoolState>, key: PoolKey, generation: u64) {
    loop {
        let wake_at = {
            let Some(pool) = pool.upgrade() else {
                return;
            };
            let mut pooled = pool.lock();
            let Some(entry) = pooled
                .get(&key)
                .filter(|entry| entry.generation == generation)
            else {
                return;
            };
            if entry.connection.close_reason().is_some() {
                pooled.remove(&key);
                return;
            }
            let now = Instant::now();
            let idle_until = entry.last_used + pool.max_idle;
            if entry.users > 0 {
                now + pool.max_idle
            } else if idle_until > now {
                idle_until
            } else {
                if let Some(entry) = pooled.remove(&key) {
                    entry.connection.close(0_u8.into(), b"idle");
                }
                return;
            }
        };
        tokio::time::sleep_until(wake_at).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use iroh::SecretKey;

    use crate::{EndpointConfig, EndpointMode, FilesystemBlobStore, HubRouterBuilder};

    async fn provider() -> (tempfile::TempDir, iroh::protocol::Router, Endpoint) {
        let directory = tempfile::tempdir().unwrap();
        let store = FilesystemBlobStore::load(directory.path().join("blobs"))
            .await
            .unwrap();
        let endpoint =
            EndpointConfig::new(SecretKey::from_bytes(&[0x91; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let router = HubRouterBuilder::new(endpoint.clone())
            .accept_blob_protocol(store.protocol())
            .unwrap()
            .spawn()
            .unwrap();
        (directory, router, endpoint)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_second_fetch_to_a_holder_dials_nothing() {
        let (_directory, router, provider) = provider().await;
        let fetcher =
            EndpointConfig::new(SecretKey::from_bytes(&[0x92; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let pool = BlobConnectionPool::default();
        let destination = provider.addr();

        let first = pool
            .connection(&fetcher, destination.clone(), None)
            .await
            .unwrap();
        let second = pool.connection(&fetcher, destination, None).await.unwrap();

        assert_eq!(first.stable_id(), second.stable_id());
        assert_eq!(pool.dial_count(), 1);
        drop((first, second));
        router.shutdown().await.unwrap();
        fetcher.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_first_users_share_one_dial() {
        let (_directory, router, provider) = provider().await;
        let fetcher =
            EndpointConfig::new(SecretKey::from_bytes(&[0x93; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let pool = BlobConnectionPool::default();

        let (first, second) = tokio::join!(
            pool.connection(&fetcher, provider.addr(), None),
            pool.connection(&fetcher, provider.addr(), None)
        );
        let first = first.unwrap();
        let second = second.unwrap();

        assert_eq!(first.stable_id(), second.stable_id());
        assert_eq!(pool.dial_count(), 1);
        drop((first, second));
        router.shutdown().await.unwrap();
        fetcher.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_idle_connection_closes_and_the_next_fetch_dials_again() {
        let (_directory, router, provider) = provider().await;
        let fetcher =
            EndpointConfig::new(SecretKey::from_bytes(&[0x94; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();
        let pool = BlobConnectionPool::with_max_idle(Duration::from_millis(20));

        let first = pool
            .connection(&fetcher, provider.addr(), None)
            .await
            .unwrap();
        let stable_id = first.stable_id();
        drop(first);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(pool.is_empty());

        let second = pool
            .connection(&fetcher, provider.addr(), None)
            .await
            .unwrap();
        assert_ne!(second.stable_id(), stable_id);
        assert_eq!(pool.dial_count(), 2);
        drop(second);
        router.shutdown().await.unwrap();
        fetcher.close().await;
    }
}
