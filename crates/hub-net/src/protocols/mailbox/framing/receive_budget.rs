//! Hierarchical incremental byte reservations isolate connections and transport sources.

use super::{ClientError, RECEIVE_BYTES};
use crate::protocols::mailbox::SessionBinding;
use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Initial body allocation and subsequent growth quantum; headers cannot reserve more.
pub const RECEIVE_CHUNK_BYTES: usize = 64 * 1024;
/// One connection's encoded receive share under the service-wide 32-MiB ceiling.
pub const CONNECTION_RECEIVE_BYTES: usize = 2 * 1024 * 1024;
/// One direct IP or relayed endpoint's share across all its current connections.
pub const SOURCE_RECEIVE_BYTES: usize = 8 * 1024 * 1024;
// Bounds weak registry bookkeeping independently from how quickly peers reconnect.
const MAX_RECEIVE_SOURCES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum BudgetSource {
    Endpoint([u8; 32]),
    Direct(IpAddr),
}

/// Shared encoded receive admission, optionally narrowed to one connection/source.
/// Reservations grow with received chunks; unknown declared lengths allocate no
/// complete body and cannot consume the global allowance on their own.
#[derive(Clone, Debug)]
pub struct ReceiveBudget {
    global: Arc<Semaphore>,
    sources: Arc<Mutex<BTreeMap<BudgetSource, Weak<Semaphore>>>>,
    source: Option<Arc<Semaphore>>,
    connection: Option<Arc<Semaphore>>,
}
impl Default for ReceiveBudget {
    fn default() -> Self {
        Self {
            global: Arc::new(Semaphore::new(RECEIVE_BYTES)),
            sources: Arc::new(Mutex::new(BTreeMap::new())),
            source: None,
            connection: None,
        }
    }
}
impl ReceiveBudget {
    /// Narrows this shared budget to a newly accepted connection, using the
    /// authenticated transport source solely for load isolation, never authority.
    pub fn for_connection(&self, binding: &SessionBinding) -> Result<Self, ClientError> {
        self.for_source(binding.source_ip().map_or(
            BudgetSource::Endpoint(*binding.remote_endpoint()),
            BudgetSource::Direct,
        ))
    }
    pub(super) fn for_source(&self, source: BudgetSource) -> Result<Self, ClientError> {
        let mut registry = self.sources.lock().map_err(|_| ClientError::Capacity)?;
        registry.retain(|_, entry| entry.strong_count() > 0);
        let source = if let Some(existing) = registry.get(&source).and_then(Weak::upgrade) {
            existing
        } else {
            if registry.len() >= MAX_RECEIVE_SOURCES {
                return Err(ClientError::Capacity);
            }
            let budget = Arc::new(Semaphore::new(SOURCE_RECEIVE_BYTES));
            registry.insert(source, Arc::downgrade(&budget));
            budget
        };
        Ok(Self {
            global: Arc::clone(&self.global),
            sources: Arc::clone(&self.sources),
            source: Some(source),
            connection: Some(Arc::new(Semaphore::new(CONNECTION_RECEIVE_BYTES))),
        })
    }
    /// Remaining global encoded receive allowance, for bounded diagnostics/tests.
    pub fn available_bytes(&self) -> usize {
        self.global.available_permits()
    }
    /// Remaining scoped connection allowance; absent on the unscoped root budget.
    pub fn connection_available_bytes(&self) -> Option<usize> {
        self.connection
            .as_ref()
            .map(|budget| budget.available_permits())
    }
    /// Remaining scoped source allowance shared with that source's connections.
    pub fn source_available_bytes(&self) -> Option<usize> {
        self.source
            .as_ref()
            .map(|budget| budget.available_permits())
    }
    pub(super) fn reserve(&self, bytes: usize) -> Result<ReceivePermit, ClientError> {
        let mut reservation = ReceivePermit { chunks: Vec::new() };
        reservation.grow(self, bytes)?;
        Ok(reservation)
    }
}

/// Keeps every received chunk charged until its decoded frame is dropped.
pub struct ReceivePermit {
    chunks: Vec<Charge>,
}
struct Charge {
    _global: OwnedSemaphorePermit,
    _source: Option<OwnedSemaphorePermit>,
    _connection: Option<OwnedSemaphorePermit>,
}
impl ReceivePermit {
    pub(super) fn grow(&mut self, budget: &ReceiveBudget, bytes: usize) -> Result<(), ClientError> {
        let bytes = u32::try_from(bytes).map_err(|_| ClientError::Capacity)?;
        let take = |semaphore: &Arc<Semaphore>| {
            Arc::clone(semaphore)
                .try_acquire_many_owned(bytes)
                .map_err(|_| ClientError::Capacity)
        };
        let global = take(&budget.global)?;
        let source = budget.source.as_ref().map(take).transpose()?;
        let connection = budget.connection.as_ref().map(take).transpose()?;
        self.chunks.push(Charge {
            _global: global,
            _source: source,
            _connection: connection,
        });
        Ok(())
    }
}
