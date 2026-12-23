//! Finite source/allocation counters cover executing work until outcome frames exist.

use super::super::policy;
use hub_core::mailbox::{
    grants::GrantKind,
    ids::{AllocationId, GrantId},
};
use hub_mailbox_store::StoreError;
pub(crate) use hub_net::SourceAddress as Source;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Class {
    Control,
    Public,
    Invitation,
    Signup,
    Ordinary,
}
impl Class {
    pub(super) const fn stranger(self) -> bool {
        matches!(self, Self::Public | Self::Invitation | Self::Signup)
    }
    /// MBX-02: the lanes of this class unauthenticated mutations may hold at once. Control
    /// (sign-in, ACKs, grant batches) keeps half for signed-in sessions and plain sign-in reads;
    /// Ordinary keeps its last quarter for them. Stranger classes are unauthenticated by nature
    /// and bounded per source, endpoint and allocation instead.
    const fn unauthenticated_cap(self, limits: &policy::Limits) -> usize {
        match self {
            Self::Control => limits.control / 2,
            Self::Ordinary => limits.ordinary - limits.ordinary / 4,
            Self::Public => limits.public,
            Self::Invitation => limits.invitation,
            Self::Signup => limits.signup,
        }
    }
    const fn cap(self, limits: &policy::Limits) -> usize {
        match self {
            Self::Ordinary => limits.ordinary,
            Self::Control => limits.control,
            Self::Public => limits.public,
            Self::Invitation => limits.invitation,
            Self::Signup => limits.signup,
        }
    }
    pub(super) const fn rank(self) -> u8 {
        match self {
            Self::Control => 0,
            Self::Public | Self::Invitation | Self::Signup => 1,
            Self::Ordinary => 2,
        }
    }
}

#[derive(Default)]
struct Counts {
    limits: policy::Limits,
    total: usize,
    control: usize,
    public: usize,
    invitation: usize,
    signup: usize,
    ordinary: usize,
    /// Unauthenticated mutations holding a Control or Ordinary lane (MBX-02).
    unauthenticated_control: usize,
    unauthenticated_ordinary: usize,
    /// Every unauthenticated operation holding a Control lane, sign-in reads included.
    unproven_control: usize,
    /// Operations per direct source, and per IPv4 /24 under its looser ceiling.
    sources: BTreeMap<hub_net::SourceAddress, usize>,
    endpoints: BTreeMap<[u8; 32], usize>,
    /// Stranger operations per direct source (one each) and per IPv4 /24 and class.
    stranger_classes: BTreeMap<(hub_net::SourceAddress, Class), usize>,
    allocations: BTreeMap<AllocationId, usize>,
    unauthenticated: BTreeMap<AllocationId, usize>,
    /// Unsigned frames that only name an allocation (sign-in, roster, signup), per named
    /// allocation: counted apart from its own sessions, friends and strangers (MBX-02).
    claimed: BTreeMap<AllocationId, usize>,
    strangers: BTreeMap<AllocationId, usize>,
    grants: BTreeMap<(GrantKind, GrantId), usize>,
    /// This minute's unauthenticated operations per direct source, kept in
    /// memory only and dropped when the minute ends.
    rate_minute: Option<std::time::Instant>,
    rates: std::collections::HashMap<hub_net::SourceAddress, u32>,
    /// Every IPv4 address's /24 under its looser ceiling, and, once `rates` is
    /// full, new IPv6 sources by their /48.
    wide: std::collections::HashMap<Source, u32>,
}
/// The keys one direct `source` is counted under: itself, then its IPv4 /24 when that is a
/// different key, with that key's limit given the source's.
fn keyed(source: Source, limit: usize) -> impl Iterator<Item = (Source, usize)> {
    let block = source.block();
    std::iter::once((source, limit))
        .chain((block != source).then_some((block, limit.saturating_mul(policy::BLOCK_SOURCES))))
}
fn release(map: &mut BTreeMap<Source, usize>, source: Source) {
    for (key, _) in keyed(source, 0) {
        decrement(map, &key);
    }
}
impl Counts {
    /// Charges one unauthenticated operation to a direct `source` in this
    /// minute's window; false once its per-minute limit is spent. An IPv4
    /// address is also charged to its /24, which gets [`policy::BLOCK_SOURCES`]
    /// times the limit.
    fn take_rate(&mut self, source: Source) -> bool {
        let limit = self.limits.source_per_minute;
        if limit == 0 {
            return true;
        }
        let now = std::time::Instant::now();
        if self
            .rate_minute
            .is_none_or(|start| now.duration_since(start) >= std::time::Duration::from_secs(60))
        {
            self.rate_minute = Some(now);
            self.rates.clear();
            self.wide.clear();
        }
        let block = source.block();
        let block_limit =
            limit.saturating_mul(u32::try_from(policy::BLOCK_SOURCES).unwrap_or(u32::MAX));
        if block != source {
            if self.wide.len() >= policy::MAX_RATE_SOURCES && !self.wide.contains_key(&block) {
                return false;
            }
            if self.wide.get(&block).copied().unwrap_or(0) >= block_limit {
                return false;
            }
        }
        // A full map never fails open: a spray of fresh IPv6 /64s is charged
        // to its /48 together, a new IPv4 address only to its /24, and any
        // other new source is refused for the rest of the minute. Sources
        // already tracked keep their own budget.
        let tracked =
            self.rates.len() < policy::MAX_RATE_SOURCES || self.rates.contains_key(&source);
        if tracked {
            let used = self.rates.entry(source).or_default();
            if *used >= limit {
                return false;
            }
            *used += 1;
        } else if let Source::V6(_) = source {
            let wide = source.wide();
            if self.wide.len() >= policy::MAX_RATE_SOURCES && !self.wide.contains_key(&wide) {
                return false;
            }
            let used = self.wide.entry(wide).or_default();
            if *used >= limit {
                return false;
            }
            *used += 1;
        } else if block == source {
            return false;
        }
        if block != source {
            *self.wide.entry(block).or_default() += 1;
        }
        true
    }

    /// The unauthenticated mutations holding `class`, for the classes that keep lanes for
    /// signed-in sessions.
    fn unauthenticated_count(&mut self, class: Class) -> Option<&mut usize> {
        match class {
            Class::Control => Some(&mut self.unauthenticated_control),
            Class::Ordinary => Some(&mut self.unauthenticated_ordinary),
            Class::Public | Class::Invitation | Class::Signup => None,
        }
    }

    fn count(&mut self, class: Class) -> &mut usize {
        match class {
            Class::Control => &mut self.control,
            Class::Public => &mut self.public,
            Class::Invitation => &mut self.invitation,
            Class::Signup => &mut self.signup,
            Class::Ordinary => &mut self.ordinary,
        }
    }
}

#[derive(Clone)]
pub(super) struct Admission(Arc<Mutex<Counts>>);
#[cfg(test)]
impl Default for Admission {
    fn default() -> Self {
        Self::new(policy::Limits::default())
    }
}
impl Admission {
    pub(super) fn new(limits: policy::Limits) -> Self {
        Self(Arc::new(Mutex::new(Counts {
            limits,
            ..Counts::default()
        })))
    }
    /// An authenticated session is bound by its allocation and grant caps, not by its source: every
    /// relayed session shares one source, so a per-source count there would let one stranger
    /// starve all relayed accounts. For the same reason the per-source caps
    /// apply to direct sources only: relayed strangers share one bucket, and
    /// the store charges each relayed endpoint its own cost instead.
    #[cfg(test)]
    pub(super) fn acquire(
        &self,
        source: Source,
        class: Class,
        authenticated: bool,
    ) -> Result<Lease, StoreError> {
        // Each test lease comes from its own endpoint unless a test says otherwise.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut endpoint = [0xee; 32];
        endpoint[..8].copy_from_slice(
            &NEXT
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                .to_be_bytes(),
        );
        self.acquire_from(source, endpoint, class, authenticated, true)
    }

    /// Unauthenticated operations also count against their remote
    /// `endpoint`, relayed or direct: one client never holds more than
    /// `MAX_ENDPOINT_OPERATIONS` of the stranger lanes. An unauthenticated mutation (not a
    /// `read`) takes at most [`Class::unauthenticated_cap`] of its class, checked here, before it
    /// holds a lane, so unsigned frames that fail their signature only in the writer never hold
    /// every lane a signed-in session needs (MBX-02).
    pub(super) fn acquire_from(
        &self,
        source: Source,
        endpoint: [u8; 32],
        class: Class,
        authenticated: bool,
        read: bool,
    ) -> Result<Lease, StoreError> {
        let mut counts = self.0.lock().map_err(|_| StoreError::Poisoned)?;
        let cap = class.cap(&counts.limits);
        let direct = source != Source::Relayed;
        let counted = !authenticated && direct;
        if counted && !counts.take_rate(source) {
            return Err(StoreError::RetryLater);
        }
        let stranger = class.stranger() && direct;
        let unauthenticated_cap = class.unauthenticated_cap(&counts.limits);
        let unauthenticated_write = !authenticated && !read;
        if unauthenticated_write
            && counts
                .unauthenticated_count(class)
                .is_some_and(|held| *held >= unauthenticated_cap)
        {
            return Err(StoreError::RetryLater);
        }
        // Sign-ins are unauthenticated by nature, but never take the last quarter: a signed-in
        // session's acknowledgements go on however many ids ask to sign in.
        let unproven_control = !authenticated && class == Class::Control;
        if unproven_control
            && counts.unproven_control >= counts.limits.control - counts.limits.control / 4
        {
            return Err(StoreError::RetryLater);
        }
        if counts.total >= counts.limits.operations
            || *counts.count(class) >= cap
            || (counted
                && keyed(source, policy::MAX_SOURCE_OPERATIONS)
                    .any(|(key, limit)| counts.sources.get(&key).copied().unwrap_or(0) >= limit))
            || (stranger
                && keyed(source, 1).any(|(key, limit)| {
                    counts
                        .stranger_classes
                        .get(&(key, class))
                        .copied()
                        .unwrap_or(0)
                        >= limit
                }))
            || (!authenticated
                && counts.endpoints.get(&endpoint).copied().unwrap_or(0)
                    >= policy::MAX_ENDPOINT_OPERATIONS)
        {
            return Err(StoreError::RetryLater);
        }
        counts.total += 1;
        *counts.count(class) += 1;
        counts.unproven_control += usize::from(unproven_control);
        if counted {
            for (key, _) in keyed(source, 0) {
                *counts.sources.entry(key).or_default() += 1;
            }
        }
        if stranger {
            for (key, _) in keyed(source, 0) {
                *counts.stranger_classes.entry((key, class)).or_default() += 1;
            }
        }
        if !authenticated {
            *counts.endpoints.entry(endpoint).or_default() += 1;
        }
        let unauthenticated_lane = unauthenticated_write
            && counts
                .unauthenticated_count(class)
                .map(|held| *held += 1)
                .is_some();
        Ok(Lease {
            admission: self.clone(),
            source,
            endpoint: (!authenticated).then_some(endpoint),
            counted,
            unauthenticated: !authenticated,
            unauthenticated_lane,
            read,
            class,
            allocation: None,
            claimed: false,
            bound: false,
            grant: None,
        })
    }
}

pub(crate) struct Lease {
    admission: Admission,
    source: hub_net::SourceAddress,
    /// Counted against its direct source's caps.
    counted: bool,
    /// The remote endpoint an unauthenticated lease counts against.
    endpoint: Option<[u8; 32]>,
    unauthenticated: bool,
    /// Counted in its class's unauthenticated lanes.
    unauthenticated_lane: bool,
    read: bool,
    pub(super) class: Class,
    pub(super) allocation: Option<AllocationId>,
    /// `allocation` is only named by an unsigned frame, not proven (counted in `claimed`).
    claimed: bool,
    /// `allocation` is charged to that allocation's own places.
    bound: bool,
    grant: Option<(GrantKind, GrantId)>,
}
impl Lease {
    pub(super) fn bind_grant(
        mut self,
        grant: Option<(GrantKind, GrantId)>,
    ) -> Result<Self, StoreError> {
        if let Some(grant) = grant {
            let mut counts = self.admission.0.lock().map_err(|_| StoreError::Poisoned)?;
            if counts.grants.contains_key(&grant) {
                return Err(StoreError::RetryLater);
            }
            counts.grants.insert(grant, 1);
            self.grant = Some(grant);
        }
        Ok(self)
    }
    #[cfg(test)]
    pub(super) fn bind(self, allocation: Option<AllocationId>) -> Result<Self, StoreError> {
        self.bind_with(allocation, true, false)
    }

    /// Binds the lease to its allocation. MB-2: the last quarter of the
    /// ordinary and control lanes is reserved for established allocations
    /// (`hub_mailbox_store` standing), so a fleet of fresh accounts holding
    /// every lane never locks an established user out of reading or writing.
    ///
    /// MBX-02: an allocation that an unsigned frame only names (`claimed`: a sign-in, roster or
    /// signup frame before its signature is checked) is not charged to that allocation's own
    /// slots, so anyone who knows an allocation id cannot pin it and refuse its friends. A claimed
    /// read (a plain sign-in) is quick and charged nowhere; a claimed mutation takes one of
    /// [`policy::MAX_ALLOCATION_CLAIMED`] places of its own. It never counts as established.
    pub(super) fn bind_with(
        mut self,
        allocation: Option<AllocationId>,
        established: bool,
        claimed: bool,
    ) -> Result<Self, StoreError> {
        if let Some(allocation) = allocation
            && claimed
        {
            if !self.read {
                let mut counts = self.admission.0.lock().map_err(|_| StoreError::Poisoned)?;
                if counts.claimed.get(&allocation).copied().unwrap_or(0)
                    >= policy::MAX_ALLOCATION_CLAIMED
                {
                    return Err(StoreError::RetryLater);
                }
                *counts.claimed.entry(allocation).or_default() += 1;
                self.claimed = true;
            }
            self.allocation = Some(allocation);
            return Ok(self);
        }
        if let Some(allocation) = allocation {
            let mut counts = self.admission.0.lock().map_err(|_| StoreError::Poisoned)?;
            let cap = self.class.cap(&counts.limits);
            let reserved = matches!(self.class, Class::Ordinary | Class::Control)
                && *counts.count(self.class) > cap - cap / 4;
            if (reserved && !established)
                || counts.allocations.get(&allocation).copied().unwrap_or(0)
                    >= policy::MAX_ALLOCATION_OPERATIONS
                || (self.unauthenticated
                    && counts
                        .unauthenticated
                        .get(&allocation)
                        .copied()
                        .unwrap_or(0)
                        >= policy::MAX_ALLOCATION_UNAUTHENTICATED)
                || (self.class.stranger()
                    && counts.strangers.get(&allocation).copied().unwrap_or(0)
                        >= policy::MAX_ALLOCATION_STRANGERS)
            {
                return Err(StoreError::RetryLater);
            }
            *counts.allocations.entry(allocation).or_default() += 1;
            if self.unauthenticated {
                *counts.unauthenticated.entry(allocation).or_default() += 1;
            }
            if self.class.stranger() {
                *counts.strangers.entry(allocation).or_default() += 1;
            }
            self.allocation = Some(allocation);
            self.bound = true;
        }
        Ok(self)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.admission.0.lock() {
            counts.total = counts.total.saturating_sub(1);
            let class = counts.count(self.class);
            *class = class.saturating_sub(1);
            if self.unauthenticated && self.class == Class::Control {
                counts.unproven_control = counts.unproven_control.saturating_sub(1);
            }
            if self.unauthenticated_lane
                && let Some(held) = counts.unauthenticated_count(self.class)
            {
                *held = held.saturating_sub(1);
            }
            if self.class.stranger() && self.source != Source::Relayed {
                for (key, _) in keyed(self.source, 0) {
                    decrement(&mut counts.stranger_classes, &(key, self.class));
                }
            }
            if let Some(endpoint) = self.endpoint {
                decrement(&mut counts.endpoints, &endpoint);
            }
            if self.counted {
                release(&mut counts.sources, self.source);
            }
            let allocation = self.allocation.take();
            if self.claimed
                && let Some(id) = allocation
            {
                decrement(&mut counts.claimed, &id);
            }
            release_namespace(
                &mut counts,
                allocation.filter(|_| self.bound),
                self.grant.take(),
                self.class,
                self.unauthenticated,
            );
        }
    }
}

#[cfg(test)]
mod tests;

fn release_namespace(
    counts: &mut Counts,
    allocation: Option<AllocationId>,
    grant: Option<(GrantKind, GrantId)>,
    class: Class,
    unauthenticated: bool,
) {
    if let Some(grant) = grant {
        counts.grants.remove(&grant);
    }
    if let Some(id) = allocation {
        if class.stranger() {
            decrement(&mut counts.strangers, &id);
        }
        if unauthenticated {
            decrement(&mut counts.unauthenticated, &id);
        }
        decrement(&mut counts.allocations, &id);
    }
}
fn decrement<K: Ord>(counts: &mut BTreeMap<K, usize>, key: &K) {
    if let Some(count) = counts.get_mut(key) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            counts.remove(key);
        }
    }
}
