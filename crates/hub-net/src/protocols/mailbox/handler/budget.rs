//! Exact unsent response accounting, independent of operation concurrency.
//!
//! MBX-17: a relayed connection's source is its endpoint id, which costs nothing, so every
//! relayed source together holds one share ([`RELAYED_RESPONSE_BYTES`],
//! [`RELAYED_LARGE_RESPONSE_BYTES`]) with a sub-share per allocation (or per endpoint before
//! sign-in) inside it, and a reply that stops draining gives its reservation back once another
//! reply needs the room: holding the lanes takes reading the replies.

use super::{ClientError, SessionBinding};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

// abuse-and-capacity.md bounds resident transport buffers separately from work.
pub(super) const RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const CONNECTION_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const SOURCE_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// How many sources' shares the IPv4 addresses of one /24 hold together: each address has its
/// own share (a carrier-grade NAT's users are not one source), the /24 this ceiling.
const BLOCK_SOURCES: usize = 2;
/// One authenticated allocation's fair share across all of its connections, so
/// a self-created account cannot fill the shared allowance from several sources.
pub(super) const ACCOUNT_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// MB-6: a reply of at most this many bytes (Pending, an ack, an error) is small and is
/// prepared from a reserve large replies never take.
pub(super) const SMALL_RESPONSE_BYTES: usize = 64 * 1024;
/// MB-6: what unread large replies (Gets) may never hold of [`RESPONSE_BYTES`].
pub(super) const SMALL_RESPONSE_RESERVE_BYTES: usize = 4 * 1024 * 1024;
/// Each established allocation's own guaranteed slice for small replies: no stranger source
/// and no other allocation draws on it.
pub(super) const ESTABLISHED_RESPONSE_BYTES_PER_ACCOUNT: usize = 128 * 1024;
/// A small overflow the established allocations share once their own slice is held.
pub(super) const ESTABLISHED_RESPONSE_OVERFLOW_BYTES: usize = 512 * 1024;
/// The hard total every established allocation's slice is drawn from together: past it, a
/// small reply comes from the shared overflow and then the normal lanes, so any number of
/// established allocations with unread replies holds at most this much. About 128
/// established attackers leaving replies unread can exhaust it (128 slices of
/// [`ESTABLISHED_RESPONSE_BYTES_PER_ACCOUNT`]); every other established user then falls back to
/// the overflow and the stranger lanes, never below their fairness.
pub(super) const ESTABLISHED_RESPONSE_POOL_BYTES: usize = 16 * 1024 * 1024;
/// MB-6: what one source's large replies may hold, so holding the large lane with unread
/// replies takes eight places rather than four.
pub(super) const SOURCE_LARGE_RESPONSE_BYTES: usize =
    (RESPONSE_BYTES - SMALL_RESPONSE_RESERVE_BYTES) / 8;
/// MBX-17: what every relayed source together may hold; direct sources keep the rest.
pub(super) const RELAYED_RESPONSE_BYTES: usize = RESPONSE_BYTES / 2;
/// MBX-17: what every relayed source's large replies together may hold of the large lane.
pub(super) const RELAYED_LARGE_RESPONSE_BYTES: usize =
    (RESPONSE_BYTES - SMALL_RESPONSE_RESERVE_BYTES) / 2;
/// MBX-17: one allocation's large replies over the relay, across all its endpoint ids (or one
/// endpoint's before it signs in): two full Get replies.
pub(super) const RELAYED_MEMBER_LARGE_RESPONSE_BYTES: usize =
    2 * crate::protocols::mailbox::framing::RESPONSE_WIRE_BYTES;
/// MBX-17: what relayed large replies to requests that are not signed in (authority and
/// recovery pages) hold together, so fresh endpoint ids alone never fill the relayed share.
pub(super) const RELAYED_ANONYMOUS_LARGE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// MBX-17: how long a reply may take before it counts as stalled when it drains slower than
/// [`MIN_DRAIN_BYTES_PER_SECOND`]; a stalled reply gives its reservation back when another
/// reply needs the room, and its reader asks again.
pub(super) const STALL_GRACE: Duration = Duration::from_secs(2);
/// MBX-17: the slowest average rate a reply past [`STALL_GRACE`] may drain at and keep its
/// reservation under pressure: 512 kbit/s, far below any reader that wants its replies.
pub(super) const MIN_DRAIN_BYTES_PER_SECOND: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    /// A direct source by its IPv4 address or IPv6 /48 ([`crate::SourceAddress::host`],
    /// [`crate::SourceAddress::wide`]), or an IPv4 /24 as the looser block ceiling.
    Direct(crate::SourceAddress),
    Endpoint([u8; 32]),
}
impl Source {
    const fn relayed(self) -> bool {
        matches!(self, Self::Endpoint(_))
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
/// Whose sub-share of the relayed share a relayed large reply draws on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Member {
    Account([u8; 32]),
    Endpoint([u8; 32]),
}

/// What one reservation charged, so release and revocation give back exactly that.
#[derive(Clone, Copy)]
struct Charge {
    source: Source,
    account: Option<[u8; 32]>,
    bytes: usize,
    large: bool,
    /// The relayed sub-share a relayed large reply drew on.
    member: Option<Member>,
}

/// A reply's progress on the wire and whether its reservation was taken back.
#[derive(Default)]
pub(super) struct Progress {
    written: AtomicUsize,
    revoked: AtomicBool,
    notify: Notify,
}
impl Progress {
    /// Counts `bytes` more handed to the transport.
    pub(super) fn wrote(&self, bytes: usize) {
        self.written.fetch_add(bytes, Ordering::AcqRel);
    }
    /// Resolves once the reservation was given back to a reply that needed the room.
    pub(super) async fn revoked(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.revoked.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    }
    fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }
}

/// One reservation that may be revoked while it stalls.
struct Held {
    charge: Charge,
    started: Instant,
    progress: Arc<Progress>,
}
impl Held {
    fn stalled(&self, now: Instant) -> bool {
        let age = now.saturating_duration_since(self.started);
        if age < STALL_GRACE {
            return false;
        }
        let written = self.progress.written.load(Ordering::Acquire);
        let owed =
            (age.as_secs_f64() * MIN_DRAIN_BYTES_PER_SECOND as f64).min(self.charge.bytes as f64);
        (written as f64) < owed
    }
}

#[derive(Default)]
struct Counts {
    total: usize,
    /// Large replies' bytes, which never take the small reserve (MB-6).
    large: usize,
    /// Per source, and per IPv4 /24 under its looser ceiling.
    sources: BTreeMap<Source, usize>,
    large_sources: BTreeMap<Source, usize>,
    accounts: BTreeMap<[u8; 32], usize>,
    /// Every relayed source together (MBX-17).
    relayed: usize,
    relayed_large: usize,
    relayed_anonymous_large: usize,
    relayed_members: BTreeMap<Member, usize>,
    /// The established allocations' shared overflow and each one's own slice.
    established: usize,
    established_accounts: BTreeMap<[u8; 32], usize>,
    /// Every established slice's bytes together, at most [`ESTABLISHED_RESPONSE_POOL_BYTES`].
    established_slices: usize,
    /// Reservations in the shared lanes, by id, so a stalled one can be given back.
    held: BTreeMap<u64, Held>,
    next_id: u64,
}
fn used<K: Ord>(map: &BTreeMap<K, usize>, key: &K) -> usize {
    map.get(key).copied().unwrap_or(0)
}
fn grow<K: Ord>(map: &mut BTreeMap<K, usize>, key: K, bytes: usize) {
    *map.entry(key).or_default() += bytes;
}
fn shrink<K: Ord>(map: &mut BTreeMap<K, usize>, key: &K, bytes: usize) {
    if let Some(value) = map.get_mut(key) {
        *value = value.saturating_sub(bytes);
        if *value == 0 {
            map.remove(key);
        }
    }
}
impl Counts {
    /// Whether `charge` fits every shared lane it draws on.
    fn fits(&self, charge: &Charge) -> bool {
        let bytes = charge.bytes;
        let over = |held: usize, limit: usize| held.saturating_add(bytes) > limit;
        let block = charge.source.block();
        if over(self.total, RESPONSE_BYTES)
            || over(used(&self.sources, &charge.source), SOURCE_RESPONSE_BYTES)
            || block.is_some_and(|block| {
                over(
                    used(&self.sources, &block),
                    SOURCE_RESPONSE_BYTES * BLOCK_SOURCES,
                )
            })
            || charge
                .account
                .is_some_and(|account| over(used(&self.accounts, &account), ACCOUNT_RESPONSE_BYTES))
        {
            return false;
        }
        if charge.large
            && (over(self.large, RESPONSE_BYTES - SMALL_RESPONSE_RESERVE_BYTES)
                || over(
                    used(&self.large_sources, &charge.source),
                    SOURCE_LARGE_RESPONSE_BYTES,
                )
                || block.is_some_and(|block| {
                    over(
                        used(&self.large_sources, &block),
                        SOURCE_LARGE_RESPONSE_BYTES * BLOCK_SOURCES,
                    )
                }))
        {
            return false;
        }
        if charge.source.relayed() {
            if over(self.relayed, RELAYED_RESPONSE_BYTES) {
                return false;
            }
            if charge.large
                && (over(self.relayed_large, RELAYED_LARGE_RESPONSE_BYTES)
                    || charge.member.is_some_and(|member| {
                        over(
                            used(&self.relayed_members, &member),
                            RELAYED_MEMBER_LARGE_RESPONSE_BYTES,
                        )
                    })
                    || (matches!(charge.member, Some(Member::Endpoint(_)))
                        && over(
                            self.relayed_anonymous_large,
                            RELAYED_ANONYMOUS_LARGE_RESPONSE_BYTES,
                        )))
            {
                return false;
            }
        }
        true
    }

    fn apply(&mut self, charge: &Charge) {
        let bytes = charge.bytes;
        self.total += bytes;
        let keys = std::iter::once(charge.source).chain(charge.source.block());
        for key in keys.clone() {
            grow(&mut self.sources, key, bytes);
        }
        if charge.large {
            self.large += bytes;
            for key in keys {
                grow(&mut self.large_sources, key, bytes);
            }
        }
        if let Some(account) = charge.account {
            grow(&mut self.accounts, account, bytes);
        }
        if charge.source.relayed() {
            self.relayed += bytes;
            if charge.large {
                self.relayed_large += bytes;
                if let Some(member) = charge.member {
                    grow(&mut self.relayed_members, member, bytes);
                    if matches!(member, Member::Endpoint(_)) {
                        self.relayed_anonymous_large += bytes;
                    }
                }
            }
        }
    }

    fn release(&mut self, charge: &Charge) {
        let bytes = charge.bytes;
        self.total = self.total.saturating_sub(bytes);
        let keys = std::iter::once(charge.source).chain(charge.source.block());
        for key in keys.clone() {
            shrink(&mut self.sources, &key, bytes);
        }
        if charge.large {
            self.large = self.large.saturating_sub(bytes);
            for key in keys {
                shrink(&mut self.large_sources, &key, bytes);
            }
        }
        if let Some(account) = charge.account {
            shrink(&mut self.accounts, &account, bytes);
        }
        if charge.source.relayed() {
            self.relayed = self.relayed.saturating_sub(bytes);
            if charge.large {
                self.relayed_large = self.relayed_large.saturating_sub(bytes);
                if let Some(member) = charge.member {
                    shrink(&mut self.relayed_members, &member, bytes);
                    if matches!(member, Member::Endpoint(_)) {
                        self.relayed_anonymous_large =
                            self.relayed_anonymous_large.saturating_sub(bytes);
                    }
                }
            }
        }
    }

    /// MBX-17: gives back every reservation whose reply stalled; whether any was.
    fn revoke_stalled(&mut self, now: Instant) -> bool {
        let stalled = self
            .held
            .iter()
            .filter(|(_, held)| held.stalled(now))
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in &stalled {
            if let Some(held) = self.held.remove(id) {
                self.release(&held.charge);
                held.progress.revoke();
            }
        }
        !stalled.is_empty()
    }
}

/// Shared global, transport-source and authenticated-allocation byte counters.
#[derive(Clone, Default)]
pub(super) struct ResponseBudget(Arc<Mutex<Counts>>);
impl ResponseBudget {
    pub(super) fn connection(&self, binding: &SessionBinding) -> ConnectionBudget {
        ConnectionBudget {
            budget: self.clone(),
            source: binding
                .source_ip()
                .map_or(Source::Endpoint(*binding.remote_endpoint()), |ip| {
                    Source::Direct(crate::SourceAddress::host(Some(ip)).wide())
                }),
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            established: None,
        }
    }
    /// [`Self::connection`] for an established allocation's connection: its small replies
    /// come from the reserve no stranger touches.
    pub(super) fn established_connection(
        &self,
        binding: &SessionBinding,
        account: [u8; 32],
        standing: crate::protocols::mailbox::framing::StandingCheck,
    ) -> ConnectionBudget {
        ConnectionBudget {
            established: Some((account, standing.for_connection())),
            ..self.connection(binding)
        }
    }
    #[cfg(test)]
    pub(super) fn available_bytes(&self) -> usize {
        self.0
            .lock()
            .map_or(0, |counts| RESPONSE_BYTES - counts.total)
    }
    /// Ages every held reservation by `by`, as if that much time had passed.
    #[cfg(test)]
    fn backdate(&self, by: Duration) {
        if let Ok(mut counts) = self.0.lock() {
            for held in counts.held.values_mut() {
                held.started = held.started.checked_sub(by).unwrap_or(held.started);
            }
        }
    }
}
/// One connection can retain at most two MiB of complete encoded responses.
#[derive(Clone)]
pub(super) struct ConnectionBudget {
    budget: ResponseBudget,
    source: Source,
    local: Arc<Semaphore>,
    /// The established allocation this connection serves, if it is one, and its standing.
    established: Option<([u8; 32], crate::protocols::mailbox::framing::StandingCheck)>,
}
impl ConnectionBudget {
    pub(super) fn reserve(
        &self,
        bytes: usize,
        account: Option<[u8; 32]>,
    ) -> Result<ResponsePermit, ClientError> {
        let amount = u32::try_from(bytes).map_err(|_| ClientError::Capacity)?;
        let local = Arc::clone(&self.local)
            .try_acquire_many_owned(amount)
            .map_err(|_| ClientError::Capacity)?;
        let mut counts = self.budget.0.lock().map_err(|_| ClientError::Capacity)?;
        // An established allocation's small reply comes from its own slice, then the shared
        // overflow -- while the store still counts it as established.
        if bytes <= SMALL_RESPONSE_BYTES
            && let Some((owner, standing)) = &self.established
            && account == Some(*owner)
            && standing.holds()
        {
            let owner = *owner;
            let scoped = used(&counts.established_accounts, &owner).saturating_add(bytes);
            let lane = if scoped <= ESTABLISHED_RESPONSE_BYTES_PER_ACCOUNT
                && counts.established_slices.saturating_add(bytes)
                    <= ESTABLISHED_RESPONSE_POOL_BYTES
            {
                Some(ReserveLane::Slice)
            } else if counts.established.saturating_add(bytes)
                <= ESTABLISHED_RESPONSE_OVERFLOW_BYTES
            {
                Some(ReserveLane::Overflow)
            } else {
                None
            };
            if let Some(lane) = lane {
                match lane {
                    ReserveLane::Slice => {
                        counts.established_accounts.insert(owner, scoped);
                        counts.established_slices += bytes;
                    }
                    ReserveLane::Overflow => counts.established += bytes,
                }
                return Ok(ResponsePermit {
                    budget: self.budget.clone(),
                    kind: PermitKind::Established {
                        lane,
                        account: owner,
                        bytes,
                    },
                    progress: Arc::default(),
                    _local: local,
                });
            }
        }
        let large = bytes > SMALL_RESPONSE_BYTES;
        let charge = Charge {
            source: self.source,
            account,
            bytes,
            large,
            member: match self.source {
                Source::Endpoint(endpoint) if large => {
                    Some(account.map_or(Member::Endpoint(endpoint), Member::Account))
                }
                _ => None,
            },
        };
        let fits =
            counts.fits(&charge) || (counts.revoke_stalled(Instant::now()) && counts.fits(&charge));
        if !fits {
            return Err(ClientError::Capacity);
        }
        counts.apply(&charge);
        let id = counts.next_id;
        counts.next_id = counts.next_id.wrapping_add(1);
        let progress = Arc::new(Progress::default());
        counts.held.insert(
            id,
            Held {
                charge,
                started: Instant::now(),
                progress: Arc::clone(&progress),
            },
        );
        Ok(ResponsePermit {
            budget: self.budget.clone(),
            kind: PermitKind::Shared { id },
            progress,
            _local: local,
        })
    }
}
/// Drops as soon as complete bytes and FIN have been handed to the transport.
pub(super) struct ResponsePermit {
    budget: ResponseBudget,
    kind: PermitKind,
    progress: Arc<Progress>,
    _local: OwnedSemaphorePermit,
}
enum PermitKind {
    /// From an established reserve; never revoked.
    Established {
        lane: ReserveLane,
        account: [u8; 32],
        bytes: usize,
    },
    /// From the shared lanes, held under `id` until released or revoked.
    Shared { id: u64 },
}
impl ResponsePermit {
    /// This reply's progress: count written bytes on it, and stop writing once it is revoked.
    pub(super) fn progress(&self) -> Arc<Progress> {
        Arc::clone(&self.progress)
    }
}

/// Which established reserve a small reply came from.
#[derive(Clone, Copy)]
pub(super) enum ReserveLane {
    /// The allocation's own guaranteed slice.
    Slice,
    /// The overflow established allocations share.
    Overflow,
}
impl Drop for ResponsePermit {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.budget.0.lock() {
            match self.kind {
                PermitKind::Established {
                    lane: ReserveLane::Overflow,
                    bytes,
                    ..
                } => {
                    counts.established = counts.established.saturating_sub(bytes);
                }
                PermitKind::Established {
                    lane: ReserveLane::Slice,
                    account,
                    bytes,
                } => {
                    counts.established_slices = counts.established_slices.saturating_sub(bytes);
                    shrink(&mut counts.established_accounts, &account, bytes);
                }
                PermitKind::Shared { id } => {
                    // A revoked reservation was given back already.
                    if let Some(held) = counts.held.remove(&id) {
                        counts.release(&held.charge);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    fn direct(network: u8, host: u8) -> Source {
        Source::Direct(crate::SourceAddress::host(Some(
            std::net::Ipv4Addr::new(198, 51, network, host).into(),
        )))
    }
    #[test]
    fn exact_response_bytes_enforce_connection_source_and_global_caps() {
        let budget = ResponseBudget::default();
        let make = |source| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            established: None,
        };
        // Small replies: a connection's own cap, then one source's, then the global.
        let small = SMALL_RESPONSE_BYTES;
        let first = make(Source::Endpoint([1; 32]));
        let held = (0..CONNECTION_RESPONSE_BYTES / small)
            .map(|_| first.reserve(small, None).unwrap())
            .collect::<Vec<_>>();
        assert!(first.reserve(1, None).is_err());
        let mut source = vec![held];
        for _ in 0..3 {
            let connection = make(first.source);
            source.push(
                (0..CONNECTION_RESPONSE_BYTES / small)
                    .map(|_| connection.reserve(small, None).unwrap())
                    .collect(),
            );
        }
        assert!(make(first.source).reserve(1, None).is_err());
        let mut total = Vec::new();
        for network in 2..5 {
            for _ in 0..4 {
                let connection = make(direct(network, 1));
                total.push(
                    (0..CONNECTION_RESPONSE_BYTES / small)
                        .map(|_| connection.reserve(small, None).unwrap())
                        .collect::<Vec<_>>(),
                );
            }
        }
        assert_eq!(budget.available_bytes(), 0);
        assert!(make(Source::Endpoint([5; 32])).reserve(1, None).is_err());
        drop(source);
        drop(total);
        assert_eq!(budget.available_bytes(), RESPONSE_BYTES);
        let counts = budget.0.lock().unwrap();
        assert!(counts.sources.is_empty());
        assert!(counts.large_sources.is_empty());
        assert!(counts.accounts.is_empty());
    }
    /// MB-6: unread large replies (Gets) hold at most their lane and, per source, a share
    /// of it; small replies (the owner's Pending, acks, errors) are still prepared.
    #[test]
    fn unread_large_replies_never_refuse_a_small_reply() {
        let budget = ResponseBudget::default();
        let make = |source| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            established: None,
        };
        let reply = 1024 * 1024 + 16 * 1024;
        let mut held = Vec::new();
        for endpoint in 1..=32_u8 {
            for _ in 0..3 {
                if let Ok(permit) =
                    make(Source::Endpoint([endpoint; 32])).reserve(reply, Some([endpoint; 32]))
                {
                    held.push(permit);
                }
            }
        }
        assert!(
            RESPONSE_BYTES - budget.available_bytes()
                <= RESPONSE_BYTES - SMALL_RESPONSE_RESERVE_BYTES
        );
        assert!(
            make(Source::Endpoint([1; 32]))
                .reserve(reply, Some([200; 32]))
                .is_err(),
            "one source holds at most its large share"
        );
        let owner = make(Source::Endpoint([100; 32]))
            .reserve(4 * 1024, Some([100; 32]))
            .expect("the owner's small reply is prepared");
        drop((held, owner));
        assert_eq!(budget.available_bytes(), RESPONSE_BYTES);
    }
    /// Strangers holding every small reply place from many sources never refuse an
    /// established user's reply: it comes from the reserve no stranger source touches.
    #[test]
    fn strangers_never_refuse_an_established_users_small_reply() {
        let budget = ResponseBudget::default();
        let make = |source, established| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            established,
        };
        let mut held = Vec::new();
        for endpoint in 0..=255_u8 {
            for source in [Source::Endpoint([endpoint; 32]), direct(endpoint, 1)] {
                for _ in 0..4 {
                    let connection = make(source, None);
                    while let Ok(permit) = connection.reserve(SMALL_RESPONSE_BYTES, None) {
                        held.push(permit);
                    }
                }
            }
        }
        assert_eq!(budget.available_bytes(), 0, "strangers fill every place");
        let owner = [200; 32];
        assert!(
            make(
                Source::Endpoint([201; 32]),
                Some((
                    owner,
                    crate::protocols::mailbox::framing::StandingCheck::new(|| true)
                ))
            )
            .reserve(4 * 1024, Some(owner))
            .is_ok(),
            "the established user's ack still goes out"
        );
        drop(held);
    }
    #[test]
    fn direct_source_is_shared_across_distinct_endpoint_connections() {
        let budget = ResponseBudget::default();
        let source = Source::Direct(crate::SourceAddress::of(Some(
            std::net::Ipv4Addr::LOCALHOST.into(),
        )));
        let connections = (0..5)
            .map(|_| ConnectionBudget {
                budget: budget.clone(),
                source,
                local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
                established: None,
            })
            .collect::<Vec<_>>();
        let held = connections
            .iter()
            .take(4)
            .map(|c| {
                (0..CONNECTION_RESPONSE_BYTES / SMALL_RESPONSE_BYTES)
                    .map(|_| c.reserve(SMALL_RESPONSE_BYTES, None).unwrap())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert!(connections.last().unwrap().reserve(1, None).is_err());
        drop(held);
        assert!(connections.last().unwrap().reserve(1, None).is_ok());
    }
    #[test]
    fn one_account_across_sources_keeps_its_fair_share() {
        let budget = ResponseBudget::default();
        let account = [7; 32];
        let make = |source| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            established: None,
        };
        let mut held = Vec::new();
        for network in 1..=4 {
            held.push(
                make(direct(network, 1))
                    .reserve(CONNECTION_RESPONSE_BYTES / 2, Some(account))
                    .unwrap(),
            );
        }
        assert!(matches!(
            make(Source::Endpoint([9; 32])).reserve(1, Some(account)),
            Err(ClientError::Capacity)
        ));
        assert_eq!(
            budget.available_bytes(),
            RESPONSE_BYTES - ACCOUNT_RESPONSE_BYTES
        );
        let healthy = make(Source::Endpoint([10; 32]))
            .reserve(1024 * 1024, Some([8; 32]))
            .unwrap();
        drop(healthy);
        drop(held);
        let counts = budget.0.lock().unwrap();
        assert!(counts.accounts.is_empty());
        assert!(counts.sources.is_empty());
    }

    /// C1: established allocations' slices draw from one hard total; past it a small reply
    /// falls back to the shared overflow and the normal lanes, which the global bounds.
    #[test]
    fn a_thousand_stalled_established_allocations_stay_within_the_pool() {
        let budget = ResponseBudget::default();
        let mut held = Vec::new();
        for index in 0..1_000_u32 {
            let mut owner = [0_u8; 32];
            owner[..4].copy_from_slice(&index.to_be_bytes());
            let connection = ConnectionBudget {
                budget: budget.clone(),
                source: Source::Endpoint(owner),
                local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
                established: Some((
                    owner,
                    crate::protocols::mailbox::framing::StandingCheck::new(|| true),
                )),
            };
            // One stalled small reply at the slice's size, twice: a full slice each.
            for _ in 0..2 {
                if let Ok(permit) =
                    connection.reserve(ESTABLISHED_RESPONSE_BYTES_PER_ACCOUNT / 2, Some(owner))
                {
                    held.push(permit);
                }
            }
        }
        {
            let counts = budget.0.lock().unwrap();
            assert_eq!(counts.established_slices, ESTABLISHED_RESPONSE_POOL_BYTES);
            assert!(counts.established <= ESTABLISHED_RESPONSE_OVERFLOW_BYTES);
            assert!(counts.total <= RESPONSE_BYTES);
        }
        drop(held);
        let counts = budget.0.lock().unwrap();
        assert_eq!(counts.established_slices, 0);
        assert_eq!(counts.total, 0);
    }

    /// MBX-17: eight relayed endpoint ids leaving their large replies unread used to hold the
    /// whole large-reply lane. Every relayed source together now holds at most its share, so a
    /// direct user's large reply is still prepared.
    #[test]
    fn relayed_endpoint_ids_never_hold_the_whole_large_reply_lane() {
        let budget = ResponseBudget::default();
        let connection = |source| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            established: None,
        };
        let mut unread = Vec::new();
        for endpoint in 1..=64_u8 {
            // One allocation per endpoint id, as many connections as it likes.
            for _ in 0..4 {
                let relayed = connection(Source::Endpoint([endpoint; 32]));
                while let Ok(permit) = relayed.reserve(256 * 1024, Some([endpoint; 32])) {
                    unread.push(permit);
                }
            }
        }
        let direct = Source::Direct(crate::SourceAddress::of(Some(
            std::net::Ipv4Addr::new(198, 51, 100, 7).into(),
        )));
        assert!(
            connection(direct)
                .reserve(256 * 1024, Some([200; 32]))
                .is_ok(),
            "a direct user's 256 KiB reply is refused while relayed ids leave theirs unread"
        );
        drop(unread);
    }

    fn relayed(budget: &ResponseBudget, endpoint: u8) -> ConnectionBudget {
        ConnectionBudget {
            budget: budget.clone(),
            source: Source::Endpoint([endpoint; 32]),
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            established: None,
        }
    }

    /// MBX-17: replies their readers leave unread give their reservations back once they
    /// stall and another reply needs the room, so an honest relayed user is served too.
    #[test]
    fn stalled_replies_give_their_room_to_an_honest_reader() {
        let budget = ResponseBudget::default();
        let mut unread = Vec::new();
        for endpoint in 1..=64_u8 {
            for _ in 0..4 {
                let connection = relayed(&budget, endpoint);
                while let Ok(permit) = connection.reserve(256 * 1024, Some([endpoint; 32])) {
                    unread.push(permit);
                }
            }
        }
        let honest = relayed(&budget, 99);
        assert!(
            honest.reserve(256 * 1024, Some([99; 32])).is_err(),
            "the relayed share is full"
        );
        // Nothing moved for longer than the grace.
        budget.backdate(STALL_GRACE + Duration::from_secs(1));
        let reply = honest
            .reserve(256 * 1024, Some([99; 32]))
            .expect("stalled replies gave their room back");
        assert!(
            unread
                .iter()
                .all(|permit| permit.progress.revoked.load(Ordering::Acquire)),
            "every stalled reply was told to stop"
        );
        drop(unread);
        drop(reply);
        let counts = budget.0.lock().unwrap();
        assert_eq!(
            counts.total, 0,
            "revoked reservations are not given back twice"
        );
        assert_eq!(counts.relayed, 0);
        assert!(counts.relayed_members.is_empty());
        assert!(counts.sources.is_empty());
        assert!(counts.held.is_empty());
    }

    /// A reply whose reader reads it keeps its reservation, however full the lanes are.
    #[test]
    fn a_draining_reply_keeps_its_reservation() {
        let budget = ResponseBudget::default();
        let mut reading = Vec::new();
        for endpoint in 1..=64_u8 {
            for _ in 0..4 {
                let connection = relayed(&budget, endpoint);
                while let Ok(permit) = connection.reserve(256 * 1024, Some([endpoint; 32])) {
                    permit.progress().wrote(256 * 1024);
                    reading.push(permit);
                }
            }
        }
        budget.backdate(STALL_GRACE + Duration::from_secs(1));
        assert!(
            relayed(&budget, 99)
                .reserve(256 * 1024, Some([99; 32]))
                .is_err()
        );
        assert!(
            reading
                .iter()
                .all(|permit| !permit.progress.revoked.load(Ordering::Acquire))
        );
    }

    /// MBX-17: one allocation over many relayed endpoint ids, and fresh endpoint ids before
    /// sign-in, each hold only a sub-share of the relayed large lane.
    #[test]
    fn relayed_allocations_and_anonymous_ids_hold_only_their_sub_share() {
        let budget = ResponseBudget::default();
        let mut held = Vec::new();
        for endpoint in 1..=32_u8 {
            if let Ok(permit) = relayed(&budget, endpoint).reserve(256 * 1024, Some([7; 32])) {
                held.push(permit);
            }
        }
        assert_eq!(
            held.len() * 256 * 1024,
            RELAYED_MEMBER_LARGE_RESPONSE_BYTES / (256 * 1024) * (256 * 1024)
        );
        let mut anonymous = Vec::new();
        for endpoint in 100..=200_u8 {
            if let Ok(permit) = relayed(&budget, endpoint).reserve(256 * 1024, None) {
                anonymous.push(permit);
            }
        }
        assert_eq!(
            anonymous.len() * 256 * 1024,
            RELAYED_ANONYMOUS_LARGE_RESPONSE_BYTES
        );
        assert!(
            relayed(&budget, 201)
                .reserve(256 * 1024, Some([8; 32]))
                .is_ok(),
            "another allocation still has room in the relayed share"
        );
    }

    /// Carrier-grade NAT: the IPv4 addresses of one /24 used to share one source's share.
    /// Each address now has its own; the /24 together a looser ceiling.
    #[test]
    fn ipv4_addresses_of_one_block_each_have_their_own_share_under_a_ceiling() {
        let budget = ResponseBudget::default();
        let make = |source| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            established: None,
        };
        let mut per_host = Vec::new();
        let mut held = Vec::new();
        for host in 1..=u8::try_from(BLOCK_SOURCES + 1).unwrap() {
            let mut taken = 0;
            for _ in 0..SOURCE_RESPONSE_BYTES / CONNECTION_RESPONSE_BYTES {
                let connection = make(direct(7, host));
                while let Ok(permit) = connection.reserve(SMALL_RESPONSE_BYTES, None) {
                    taken += SMALL_RESPONSE_BYTES;
                    held.push(permit);
                }
            }
            per_host.push(taken);
        }
        assert_eq!(per_host.first(), Some(&SOURCE_RESPONSE_BYTES));
        assert_eq!(
            per_host.get(1),
            Some(&SOURCE_RESPONSE_BYTES),
            "a neighbour behind the same /24 has its own share"
        );
        assert_eq!(*per_host.last().unwrap(), 0, "the /24 ceiling holds");
        assert!(
            make(direct(8, 1))
                .reserve(SMALL_RESPONSE_BYTES, None)
                .is_ok()
        );
    }
}
