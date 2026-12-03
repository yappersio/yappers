//! Hierarchical incremental byte reservations isolate connections and transport sources.

use super::{ClientError, RECEIVE_BYTES};
use crate::protocols::mailbox::SessionBinding;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// One connection's encoded receive share under the service-wide 32-MiB ceiling.
pub const CONNECTION_RECEIVE_BYTES: usize = 2 * 1024 * 1024;
/// One direct IP or relayed endpoint's byte share across all its current connections.
pub const SOURCE_RECEIVE_BYTES: usize = 8 * 1024 * 1024;
/// Incomplete frames one source may hold, so cheap headers cannot accumulate tasks.
pub const SOURCE_INCOMPLETE_FRAMES: usize = 128;
/// MB-5: a frame declaring at most this many bytes is a small request (Pending, Auth, Ack,
/// an error): it is read from a lane large frames never take.
pub const SMALL_FRAME_BYTES: usize = 64 * 1024;
/// MB-5: the share of the global receive bytes large frames may never hold, so stalled
/// large frames from many sources never refuse a small request.
pub const SMALL_FRAME_RESERVE_BYTES: usize = 4 * 1024 * 1024;
/// MB-5: what one source's large frames may hold of the large lane, so filling it takes
/// eight sources rather than four.
pub const SOURCE_LARGE_RECEIVE_BYTES: usize =
    (super::RECEIVE_BYTES - SMALL_FRAME_RESERVE_BYTES) / 8;
/// MB-5: what one source's small frames may hold, so stalled small frames from one place
/// never fill the small reserve.
pub const SOURCE_SMALL_RECEIVE_BYTES: usize = SMALL_FRAME_RESERVE_BYTES / 8;
/// Each established allocation's own guaranteed slice for small frames (Pending, Auth,
/// Ack): no stranger source and no other allocation draws on it, so a flood from any number
/// of places, or other allocations' stalled frames, never refuse its small request.
pub const ESTABLISHED_RECEIVE_BYTES_PER_ACCOUNT: usize = 128 * 1024;
/// A small overflow the established allocations share once their own slice is held.
pub const ESTABLISHED_RECEIVE_OVERFLOW_BYTES: usize = 512 * 1024;

/// Whether the allocation a connection serves is still established, asked each time an
/// established reserve is drawn on, so a connection that outlives its standing loses it.
#[derive(Clone)]
pub struct StandingCheck(Arc<dyn Fn() -> bool + Send + Sync>);
impl StandingCheck {
    /// A check that asks `check`.
    pub fn new(check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(check))
    }
    pub(crate) fn holds(&self) -> bool {
        (self.0)()
    }
}
impl std::fmt::Debug for StandingCheck {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str("StandingCheck")
    }
}
// Bounds weak registry bookkeeping independently from how quickly peers reconnect.
const MAX_RECEIVE_SOURCES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum BudgetSource {
    Endpoint([u8; 32]),
    /// A direct source by its /24 or /48 ([`crate::SourceAddress::wide`]).
    Direct(crate::SourceAddress),
}
impl BudgetSource {
    /// The source `binding` arrived from: its direct address's wide prefix, or the relayed
    /// endpoint itself.
    pub(super) fn of(binding: &SessionBinding) -> Self {
        binding
            .source_ip()
            .map_or(Self::Endpoint(*binding.remote_endpoint()), |ip| {
                Self::Direct(crate::SourceAddress::of(Some(ip)).wide())
            })
    }
}

#[derive(Debug)]
struct SourceBudget {
    bytes: Arc<Semaphore>,
    frames: Arc<Semaphore>,
    large: Arc<Semaphore>,
    small: Arc<Semaphore>,
}

/// Which lane a frame's bytes are charged to besides the global and scoped pools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lane {
    /// A direct reservation outside any frame (tests).
    #[cfg(test)]
    Unclassified,
    /// A frame declaring at most [`SMALL_FRAME_BYTES`].
    Small,
    /// A larger frame: it may never take [`SMALL_FRAME_RESERVE_BYTES`] of the global.
    Large,
    /// An established allocation's small frame, from its own guaranteed slice.
    Established,
    /// An established allocation's small frame past its slice, from the shared overflow.
    Overflow,
}

/// Shared encoded receive admission, optionally narrowed to one connection/source.
/// Reservations grow with received bytes; header-only frames reserve no body and
/// each source also bounds how many incomplete frames it can hold.
#[derive(Clone, Debug)]
pub struct ReceiveBudget {
    global: Arc<Semaphore>,
    /// The global bytes large frames may hold together (MB-5).
    large: Arc<Semaphore>,
    sources: Arc<Mutex<BTreeMap<BudgetSource, Weak<SourceBudget>>>>,
    source: Option<Arc<SourceBudget>>,
    connection: Option<Arc<Semaphore>>,
    /// The established allocations' shared overflow and each one's guaranteed slice.
    established: Arc<Semaphore>,
    accounts: Arc<Mutex<BTreeMap<[u8; 32], Weak<Semaphore>>>>,
    account: Option<Arc<Semaphore>>,
    standing: Option<StandingCheck>,
}
impl Default for ReceiveBudget {
    fn default() -> Self {
        Self {
            global: Arc::new(Semaphore::new(RECEIVE_BYTES)),
            large: Arc::new(Semaphore::new(RECEIVE_BYTES - SMALL_FRAME_RESERVE_BYTES)),
            sources: Arc::new(Mutex::new(BTreeMap::new())),
            source: None,
            connection: None,
            established: Arc::new(Semaphore::new(ESTABLISHED_RECEIVE_OVERFLOW_BYTES)),
            accounts: Arc::new(Mutex::new(BTreeMap::new())),
            account: None,
            standing: None,
        }
    }
}
impl ReceiveBudget {
    /// Narrows this shared budget to a newly accepted connection, using the
    /// authenticated transport source solely for load isolation, never authority.
    pub fn for_connection(&self, binding: &SessionBinding) -> Result<Self, ClientError> {
        self.for_source(BudgetSource::of(binding))
    }
    /// This connection's budget once it is an established allocation's: its small frames
    /// read from the reserve no stranger touches, at most its allocation's share.
    pub fn for_established(
        &self,
        account: [u8; 32],
        standing: StandingCheck,
    ) -> Result<Self, ClientError> {
        let mut registry = self.accounts.lock().map_err(|_| ClientError::Capacity)?;
        registry.retain(|_, entry| entry.strong_count() > 0);
        let share = if let Some(existing) = registry.get(&account).and_then(Weak::upgrade) {
            existing
        } else {
            if registry.len() >= MAX_RECEIVE_SOURCES {
                return Err(ClientError::Capacity);
            }
            let share = Arc::new(Semaphore::new(ESTABLISHED_RECEIVE_BYTES_PER_ACCOUNT));
            registry.insert(account, Arc::downgrade(&share));
            share
        };
        Ok(Self {
            account: Some(share),
            standing: Some(standing),
            ..self.clone()
        })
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
                large: Arc::new(Semaphore::new(SOURCE_LARGE_RECEIVE_BYTES)),
                small: Arc::new(Semaphore::new(SOURCE_SMALL_RECEIVE_BYTES)),
            });
            registry.insert(source, Arc::downgrade(&budget));
            budget
        };
        Ok(Self {
            global: Arc::clone(&self.global),
            large: Arc::clone(&self.large),
            sources: Arc::clone(&self.sources),
            source: Some(source),
            connection: Some(Arc::new(Semaphore::new(CONNECTION_RECEIVE_BYTES))),
            established: Arc::clone(&self.established),
            accounts: Arc::clone(&self.accounts),
            account: None,
            standing: None,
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
    #[cfg(test)]
    pub(super) fn reserve(&self, bytes: usize) -> Result<ReceivePermit, ClientError> {
        self.reserve_in(bytes, Lane::Unclassified)
    }
    /// [`Self::reserve`] for a frame declaring `declared` complete bytes: a small one reads
    /// from the reserve large frames never take (MB-5).
    pub(super) fn reserve_frame(
        &self,
        bytes: usize,
        declared: usize,
    ) -> Result<ReceivePermit, ClientError> {
        if declared > SMALL_FRAME_BYTES {
            return self.reserve_in(bytes, Lane::Large);
        }
        // An established allocation's small frame reads from its own slice first, then the
        // shared overflow -- while the store still counts it as established.
        if self.account.is_some() && self.standing.as_ref().is_some_and(StandingCheck::holds) {
            for lane in [Lane::Established, Lane::Overflow] {
                if let Ok(permit) = self.reserve_in(bytes, lane) {
                    return Ok(permit);
                }
            }
        }
        self.reserve_in(bytes, Lane::Small)
    }
    fn reserve_in(&self, bytes: usize, lane: Lane) -> Result<ReceivePermit, ClientError> {
        let frame = self
            .source
            .as_ref()
            .filter(|_| !matches!(lane, Lane::Established | Lane::Overflow))
            .map(|budget| {
                Arc::clone(&budget.frames)
                    .try_acquire_owned()
                    .map_err(|_| ClientError::Capacity)
            })
            .transpose()?;
        let mut reservation = ReceivePermit {
            chunks: Vec::new(),
            _frame: frame,
            lane,
        };
        reservation.grow(self, bytes)?;
        Ok(reservation)
    }
}

/// Keeps every received chunk charged until its decoded frame is dropped.
pub struct ReceivePermit {
    chunks: Vec<Charge>,
    _frame: Option<OwnedSemaphorePermit>,
    lane: Lane,
}
struct Charge {
    _global: Option<OwnedSemaphorePermit>,
    _lane: Option<OwnedSemaphorePermit>,
    _source_lane: Option<OwnedSemaphorePermit>,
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
        if matches!(self.lane, Lane::Established | Lane::Overflow) {
            let reserve = match self.lane {
                Lane::Established => budget
                    .account
                    .as_ref()
                    .ok_or(ClientError::Capacity)
                    .and_then(take)?,
                _ => take(&budget.established)?,
            };
            let connection = budget.connection.as_ref().map(take).transpose()?;
            self.chunks.push(Charge {
                _global: None,
                _lane: Some(reserve),
                _source_lane: None,
                _source: None,
                _connection: connection,
            });
            return Ok(());
        }
        let lane = match self.lane {
            Lane::Large => Some(take(&budget.large)?),
            _ => None,
        };
        let source_lane = match (self.lane, budget.source.as_ref()) {
            (Lane::Large, Some(source)) => Some(take(&source.large)?),
            (Lane::Small, Some(source)) => Some(take(&source.small)?),
            _ => None,
        };
        let global = take(&budget.global)?;
        let source = budget
            .source
            .as_ref()
            .map(|source| take(&source.bytes))
            .transpose()?;
        let connection = budget.connection.as_ref().map(take).transpose()?;
        self.chunks.push(Charge {
            _global: Some(global),
            _lane: lane,
            _source_lane: source_lane,
            _source: source,
            _connection: connection,
        });
        Ok(())
    }
}
