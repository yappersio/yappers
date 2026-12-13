//! Hierarchical incremental byte reservations isolate connections and transport sources.
//!
//! Residual limit: an established allocation's guaranteed slice is drawn from one
//! [`ESTABLISHED_RECEIVE_POOL_BYTES`] pool, 128 slices of
//! [`ESTABLISHED_RECEIVE_BYTES_PER_ACCOUNT`]. About 128 established attackers (accounts that
//! passed admission) stalling small frames together can exhaust it; every other established
//! user then reads small frames from the shared overflow and the stranger lanes, as before
//! the slices existed, so service degrades to the stranger lanes' fairness, never below it.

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
/// How many sources' shares the IPv4 addresses of one /24 hold together: each address has
/// its own share (a carrier-grade NAT's users are not one source), the /24 this ceiling.
pub const BLOCK_SOURCES: usize = 2;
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
/// The hard total every established allocation's slice is drawn from together: past it, an
/// allocation's small frames read from the shared overflow and then the normal lanes, so
/// any number of established allocations stalling holds at most this much.
pub const ESTABLISHED_RECEIVE_POOL_BYTES: usize = 16 * 1024 * 1024;
/// How long one connection trusts its last standing answer before asking the store again.
pub const STANDING_CHECK_CACHE_MS: u64 = 5_000;

/// Whether the allocation a connection serves is still established, asked when an
/// established reserve is drawn on and remembered per connection for
/// [`STANDING_CHECK_CACHE_MS`], so a connection that outlives its standing loses it within
/// seconds without a store read on every frame.
#[derive(Clone)]
pub struct StandingCheck {
    check: Arc<dyn Fn() -> bool + Send + Sync>,
    cache: Arc<StandingCache>,
}
/// One connection's last standing answer: when it was asked (milliseconds since the
/// process's first check, plus one; zero for never) and what it was.
#[derive(Default)]
struct StandingCache {
    asked_at: std::sync::atomic::AtomicU64,
    held: std::sync::atomic::AtomicBool,
}
fn standing_clock_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}
impl StandingCheck {
    /// A check that asks `check`.
    pub fn new(check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            check: Arc::new(check),
            cache: Arc::default(),
        }
    }
    /// This connection's own copy: a new answer cache over the same check.
    pub(crate) fn for_connection(&self) -> Self {
        Self {
            check: Arc::clone(&self.check),
            cache: Arc::default(),
        }
    }
    pub(crate) fn holds(&self) -> bool {
        use std::sync::atomic::Ordering;
        let now = standing_clock_ms().saturating_add(1);
        let asked_at = self.cache.asked_at.load(Ordering::Acquire);
        if asked_at != 0 && now.saturating_sub(asked_at) < STANDING_CHECK_CACHE_MS {
            return self.cache.held.load(Ordering::Acquire);
        }
        let held = (self.check)();
        self.cache.held.store(held, Ordering::Release);
        self.cache.asked_at.store(now, Ordering::Release);
        held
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
    /// A direct source by its IPv4 address or IPv6 /48 ([`crate::SourceAddress::host`],
    /// [`crate::SourceAddress::wide`]), or an IPv4 /24 as the looser block ceiling.
    Direct(crate::SourceAddress),
}
impl BudgetSource {
    /// The source `binding` arrived from: its direct address's hosted key, or the relayed
    /// endpoint itself.
    pub(super) fn of(binding: &SessionBinding) -> Self {
        binding
            .source_ip()
            .map_or(Self::Endpoint(*binding.remote_endpoint()), |ip| {
                Self::Direct(crate::SourceAddress::host(Some(ip)).wide())
            })
    }
    /// The looser block this source also counts against, when it is another key.
    fn block(self) -> Option<Self> {
        match self {
            Self::Direct(address) if address.block() != address => {
                Some(Self::Direct(address.block()))
            }
            _ => None,
        }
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
    /// The source's IPv4 /24, a looser ceiling over every address in it.
    block: Option<Arc<SourceBudget>>,
    connection: Option<Arc<Semaphore>>,
    /// The established allocations' shared overflow and each one's guaranteed slice.
    established: Arc<Semaphore>,
    /// The hard total all established slices draw from together.
    established_pool: Arc<Semaphore>,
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
            block: None,
            connection: None,
            established: Arc::new(Semaphore::new(ESTABLISHED_RECEIVE_OVERFLOW_BYTES)),
            established_pool: Arc::new(Semaphore::new(ESTABLISHED_RECEIVE_POOL_BYTES)),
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
            standing: Some(standing.for_connection()),
            ..self.clone()
        })
    }
    pub(super) fn for_source(&self, source: BudgetSource) -> Result<Self, ClientError> {
        let mut registry = self.sources.lock().map_err(|_| ClientError::Capacity)?;
        registry.retain(|_, entry| entry.strong_count() > 0);
        let mut share = |key: BudgetSource, times: usize| {
            if let Some(existing) = registry.get(&key).and_then(Weak::upgrade) {
                return Ok(existing);
            }
            if registry.len() >= MAX_RECEIVE_SOURCES {
                return Err(ClientError::Capacity);
            }
            let budget = Arc::new(SourceBudget {
                bytes: Arc::new(Semaphore::new(SOURCE_RECEIVE_BYTES * times)),
                frames: Arc::new(Semaphore::new(SOURCE_INCOMPLETE_FRAMES * times)),
                large: Arc::new(Semaphore::new(SOURCE_LARGE_RECEIVE_BYTES * times)),
                small: Arc::new(Semaphore::new(SOURCE_SMALL_RECEIVE_BYTES * times)),
            });
            registry.insert(key, Arc::downgrade(&budget));
            Ok(budget)
        };
        let block = source
            .block()
            .map(|block| share(block, BLOCK_SOURCES))
            .transpose()?;
        let source = share(source, 1)?;
        Ok(Self {
            global: Arc::clone(&self.global),
            large: Arc::clone(&self.large),
            sources: Arc::clone(&self.sources),
            source: Some(source),
            block,
            connection: Some(Arc::new(Semaphore::new(CONNECTION_RECEIVE_BYTES))),
            established: Arc::clone(&self.established),
            established_pool: Arc::clone(&self.established_pool),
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
        let frame = |budget: &Option<Arc<SourceBudget>>| {
            budget
                .as_ref()
                .filter(|_| !matches!(lane, Lane::Established | Lane::Overflow))
                .map(|budget| {
                    Arc::clone(&budget.frames)
                        .try_acquire_owned()
                        .map_err(|_| ClientError::Capacity)
                })
                .transpose()
        };
        let block_frame = frame(&self.block)?;
        let mut reservation = ReceivePermit {
            chunks: Vec::new(),
            _frame: frame(&self.source)?,
            _block_frame: block_frame,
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
    _block_frame: Option<OwnedSemaphorePermit>,
    lane: Lane,
}
struct Charge {
    _global: Option<OwnedSemaphorePermit>,
    _lane: Option<OwnedSemaphorePermit>,
    _source_lane: Option<OwnedSemaphorePermit>,
    _source: Option<OwnedSemaphorePermit>,
    _block_lane: Option<OwnedSemaphorePermit>,
    _block: Option<OwnedSemaphorePermit>,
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
            // An allocation's slice is also drawn from the established pool's hard total.
            let (reserve, pool) = match self.lane {
                Lane::Established => (
                    budget
                        .account
                        .as_ref()
                        .ok_or(ClientError::Capacity)
                        .and_then(take)?,
                    Some(take(&budget.established_pool)?),
                ),
                _ => (take(&budget.established)?, None),
            };
            let connection = budget.connection.as_ref().map(take).transpose()?;
            self.chunks.push(Charge {
                _global: pool,
                _lane: Some(reserve),
                _source_lane: None,
                _source: None,
                _block_lane: None,
                _block: None,
                _connection: connection,
            });
            return Ok(());
        }
        let lane = match self.lane {
            Lane::Large => Some(take(&budget.large)?),
            _ => None,
        };
        let lane_of = |budget: Option<&Arc<SourceBudget>>| match (self.lane, budget) {
            (Lane::Large, Some(source)) => take(&source.large).map(Some),
            (Lane::Small, Some(source)) => take(&source.small).map(Some),
            _ => Ok(None),
        };
        let source_lane = lane_of(budget.source.as_ref())?;
        let block_lane = lane_of(budget.block.as_ref())?;
        let global = take(&budget.global)?;
        let source = budget
            .source
            .as_ref()
            .map(|source| take(&source.bytes))
            .transpose()?;
        let block = budget
            .block
            .as_ref()
            .map(|block| take(&block.bytes))
            .transpose()?;
        let connection = budget.connection.as_ref().map(take).transpose()?;
        self.chunks.push(Charge {
            _global: Some(global),
            _lane: lane,
            _source_lane: source_lane,
            _source: source,
            _block_lane: block_lane,
            _block: block,
            _connection: connection,
        });
        Ok(())
    }
}

#[cfg(test)]
mod established_pool_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// C1: any number of established allocations stalling their small frames hold at most
    /// the established pool's hard total of slice bytes; past it they fall back to the
    /// shared overflow and the normal lanes, which the global bounds.
    #[test]
    fn a_thousand_stalled_established_allocations_stay_within_the_pool() {
        let root = ReceiveBudget::default();
        let mut held = Vec::new();
        for index in 0..1_000_u32 {
            let mut account = [0_u8; 32];
            account[..4].copy_from_slice(&index.to_be_bytes());
            let budget = root
                .for_established(account, StandingCheck::new(|| true))
                .unwrap();
            if let Ok(permit) =
                budget.reserve_frame(ESTABLISHED_RECEIVE_BYTES_PER_ACCOUNT, SMALL_FRAME_BYTES)
            {
                held.push(permit);
            }
        }
        let slices = held
            .iter()
            .filter(|permit| permit.lane == Lane::Established)
            .count();
        assert_eq!(
            slices * ESTABLISHED_RECEIVE_BYTES_PER_ACCOUNT,
            ESTABLISHED_RECEIVE_POOL_BYTES,
            "the slices stop at the pool's total"
        );
        assert_eq!(root.established_pool.available_permits(), 0);
        let normal = held
            .iter()
            .filter(|permit| permit.lane == Lane::Small)
            .count();
        assert!(normal * ESTABLISHED_RECEIVE_BYTES_PER_ACCOUNT <= super::super::RECEIVE_BYTES);
        drop(held);
        assert_eq!(
            root.established_pool.available_permits(),
            ESTABLISHED_RECEIVE_POOL_BYTES
        );
    }

    /// C2: one connection asks the store for its standing once per cache window, not on
    /// every frame.
    #[test]
    fn the_standing_answer_is_cached_per_connection() {
        let asked = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&asked);
        let check = StandingCheck::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
        let budget = ReceiveBudget::default()
            .for_established([7; 32], check.clone())
            .unwrap();
        for _ in 0..100 {
            drop(budget.reserve_frame(16, 16).unwrap());
        }
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        // Another connection of the same allocation keeps its own answer.
        let other = ReceiveBudget::default()
            .for_established([7; 32], check)
            .unwrap();
        drop(other.reserve_frame(16, 16).unwrap());
        assert_eq!(asked.load(Ordering::Relaxed), 2);
    }
}

#[cfg(test)]
mod block_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn host(last: u8) -> BudgetSource {
        BudgetSource::Direct(crate::SourceAddress::host(Some(
            std::net::Ipv4Addr::new(100, 64, 0, last).into(),
        )))
    }

    /// Carrier-grade NAT: the IPv4 addresses of one /24 used to share one source's receive
    /// bytes. Each address now has its own share; the /24 together a looser ceiling.
    #[test]
    fn ipv4_addresses_of_one_block_each_have_their_own_share_under_a_ceiling() {
        let root = ReceiveBudget::default();
        let mut held = Vec::new();
        let mut per_host = Vec::new();
        for last in 1..=u8::try_from(BLOCK_SOURCES + 1).unwrap() {
            let mut taken = 0;
            for _ in 0..SOURCE_RECEIVE_BYTES / CONNECTION_RECEIVE_BYTES {
                let connection = root.for_source(host(last)).unwrap();
                while let Ok(permit) =
                    connection.reserve_frame(SMALL_FRAME_BYTES, SMALL_FRAME_BYTES)
                {
                    taken += SMALL_FRAME_BYTES;
                    held.push((permit, connection.clone()));
                }
            }
            per_host.push(taken);
        }
        assert!(
            per_host.get(1).is_some_and(|&bytes| bytes > 0),
            "a neighbour behind the same /24 is still read"
        );
        let block: usize = per_host.iter().sum();
        assert!(
            block <= SOURCE_SMALL_RECEIVE_BYTES * BLOCK_SOURCES,
            "{per_host:?}"
        );
        assert_eq!(*per_host.last().unwrap(), 0, "the /24 ceiling holds");
        let elsewhere = root
            .for_source(BudgetSource::Direct(crate::SourceAddress::host(Some(
                std::net::Ipv4Addr::new(100, 64, 1, 1).into(),
            ))))
            .unwrap();
        assert!(
            elsewhere
                .reserve_frame(SMALL_FRAME_BYTES, SMALL_FRAME_BYTES)
                .is_ok()
        );
    }
}
