//! Hierarchical incremental byte reservations isolate connections and transport sources.

use super::{ClientError, RECEIVE_BYTES};
use crate::protocols::mailbox::SessionBinding;
use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// One connection's encoded receive share under the service-wide 32-MiB ceiling.
pub const CONNECTION_RECEIVE_BYTES: usize = 2 * 1024 * 1024;
/// One direct IP or relayed endpoint's byte share across all its current connections.
pub const SOURCE_RECEIVE_BYTES: usize = 8 * 1024 * 1024;
/// Incomplete frames one source may hold, so cheap headers cannot accumulate tasks.
pub const SOURCE_INCOMPLETE_FRAMES: usize = 128;
// Bounds weak registry bookkeeping independently from how quickly peers reconnect.
const MAX_RECEIVE_SOURCES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum BudgetSource {
    Endpoint([u8; 32]),
    Direct(IpAddr),
}

#[derive(Debug)]
struct SourceBudget {
    bytes: Arc<Semaphore>,
    frames: Arc<Semaphore>,
}

/// Shared encoded receive admission, optionally narrowed to one connection/source.
/// Reservations grow with received bytes; header-only frames reserve no body and
/// each source also bounds how many incomplete frames it can hold.
#[derive(Clone, Debug)]
pub struct ReceiveBudget {
    global: Arc<Semaphore>,
    sources: Arc<Mutex<BTreeMap<BudgetSource, Weak<SourceBudget>>>>,
    source: Option<Arc<SourceBudget>>,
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
            let budget = Arc::new(SourceBudget {
                bytes: Arc::new(Semaphore::new(SOURCE_RECEIVE_BYTES)),
                frames: Arc::new(Semaphore::new(SOURCE_INCOMPLETE_FRAMES)),
            });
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
            .map(|budget| budget.bytes.available_permits())
    }
    pub(super) fn reserve(&self, bytes: usize) -> Result<ReceivePermit, ClientError> {
        let frame = self
            .source
            .as_ref()
            .map(|budget| {
                Arc::clone(&budget.frames)
                    .try_acquire_owned()
                    .map_err(|_| ClientError::Capacity)
            })
            .transpose()?;
        let mut reservation = ReceivePermit {
            chunks: Vec::new(),
            _frame: frame,
        };
        reservation.grow(self, bytes)?;
        Ok(reservation)
    }
}

/// Keeps every received chunk charged until its decoded frame is dropped.
pub struct ReceivePermit {
    chunks: Vec<Charge>,
    _frame: Option<OwnedSemaphorePermit>,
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
        let source = budget
            .source
            .as_ref()
            .map(|source| take(&source.bytes))
            .transpose()?;
        let connection = budget.connection.as_ref().map(take).transpose()?;
        self.chunks.push(Charge {
            _global: global,
            _source: source,
            _connection: connection,
        });
        Ok(())
    }
}
