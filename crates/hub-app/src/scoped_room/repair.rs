//! SYNC-ROBUST SR-A1: single-flight repair of what live delivery left out,
//! and one topic pull at a time across a room's sessions.
//!
//! > Live delivery is best-effort; completeness is guaranteed by
//! > receiver-paced, resumable pull over per-chain positions; no amount of
//! > load ever closes a session.
//!
//! Gossip (`super::gossip`) delivers most operations the moment they are
//! admitted anywhere, but it may deliver them out of order, late or not at
//! all, and under load a device drops what it cannot keep. Nothing here
//! makes the live path reliable. Instead every gap it leaves is noticed and
//! pulled once, from one peer at a time, at a pace admission keeps up with.
//!
//! ## Repairs
//!
//! Each room keeps one registry of repairs, shared by every session of the
//! room ([`Repairs`]), of two kinds:
//!
//! - A **range repair** of one writer-lane chain: the positions from this
//!   device's stored tip of the chain up to one it wants. It is asked for with
//!   one `WantOps` naming the tip's operation and the wanted one, which the
//!   responder answers with the chain's positions from the tip on -- the tip
//!   itself only when it did not send it already -- oldest first, at most
//!   [`REPAIR_PAGE_OPERATIONS`] of them (`super::sync`'s `serve_want_ops`).
//!   Once a page has landed, the next is asked for from the new tip, so a
//!   range resumes wherever it stopped. A chain this device stores nothing of
//!   is asked for by the lowest position it knows missing, which the
//!   responder answers from the chain's start once asked again.
//! - An **operation repair** of one operation by id: a reference of a
//!   pending operation that no chain's range brings, a head of a peer's heads
//!   round this device lacks, the create a stored touch names.
//!
//! A gap opens a repair wherever it shows: a pending operation waiting for its
//! chain's previous position or another reference; a pushed operation more
//! than [`REPAIR_LIVE_WINDOW`] positions past its chain's tip, which is
//! dropped rather than parked in the pending buffer, since the range brings
//! it in order ([`RepairSession::screen`]); a head this device lacks; and
//! every operation the pending buffer drops for want of room
//! ([`Repairs::dropped`]), so an overflow never loses anything for good.
//!
//! Each repair is in flight on exactly one session at a time. It prefers the
//! peers that showed they hold what it wants -- the peer whose push or heads
//! opened it first -- and governance goes before content. A repair that makes
//! no progress within its session's timeout goes to the next peer; one that
//! lands, by any path, closes. A session's timeout follows its round trips as
//! TCP reckons one: the smoothed round trip plus four times its variation,
//! doubled for each attempt of a repair. The operations in flight are bounded
//! per session and per room, so what the repairs bring never outruns what the
//! pending buffer and admission take.
//!
//! ## Topic pulls
//!
//! A topic pull (`super::sync`'s "Topic pulls") runs on one session of the
//! room at a time, and the room runs at most [`REPAIR_ROOM_PULLS`] at once
//! ([`RepairSession::claim_pull`]). Another session wanting the same topic
//! leaves it to the one pulling, and its heads of the topic wait for that
//! pull's end, so a returning device pulls what it missed once, not once per
//! session.
//!
//! ## Bounds
//!
//! A room keeps at most [`REPAIR_MAX_REPAIRS`] repairs, the oldest leaving
//! first, each with at most [`REPAIR_MAX_CANDIDATES`] peers to ask. A repair
//! that fails more than [`REPAIR_MAX_ATTEMPTS`] times is given up; the room's
//! heads rounds open it again should its gap still be there. One driver task
//! per room with a session fires the timeouts, sleeping until the earliest
//! and woken when an earlier one is set; it ends with the room's last
//! session. Nothing here ever closes a session.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

#[cfg(test)]
use hub_core::{codec::encode_canonical_body, room_scoped_session::RoomScopedObjectPush};
use hub_core::{
    ids::{AccountId, DeviceId, RoomId, RoomOperationId, RoomScopeId},
    limits::ROOM_SCOPED_SESSION_WANT_OPERATIONS,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::derive_room_scoped_gossip_topic,
};
use hub_store::{LANE_CHAIN_KEY_BYTES, Store, lane_chain_key};
use tokio::{sync::Notify, time::Instant};

use super::{
    ScopedRoomError,
    admission::ScopedLaneGap,
    gossip::GossipReaders,
    index,
    sync::{self, ScopedSyncError, WeakWriterQueue, WriterQueue},
};

/// SR-A1 (W): how many positions past its chain's stored tip a pushed
/// operation may lie and still wait in the pending buffer for the positions
/// below it. One farther is dropped, and the chain's range repair brings it
/// in order: at 50 messages a second from 100 senders, a chain moves about
/// one position every two seconds, so 64 positions are minutes of a live
/// chain, far more than any reordering of the live path, while a chain that
/// far behind is a catch-up, which a range serves in a few round trips.
const REPAIR_LIVE_WINDOW: u64 = 64;

/// SR-A1: the most operations one page of a range repair asks for: what one
/// `WantOps` answer carries (`super::sync`'s
/// `SCOPED_SYNC_WANT_ANSWER_OPERATIONS`).
const REPAIR_PAGE_OPERATIONS: u64 = 64;

const _: () = assert!(REPAIR_PAGE_OPERATIONS as usize == sync::SCOPED_SYNC_WANT_ANSWER_OPERATIONS);

/// SR-A1: the most range-repair operations one session has in flight: two
/// pages, the window a pipelined pull starts at.
const REPAIR_SESSION_OPERATIONS: u64 = 2 * REPAIR_PAGE_OPERATIONS;

/// SR-A1: the most range-repair operations one room has in flight: four
/// pages, as many as its pending buffer holds
/// (`super::registry::MAX_PENDING_IMPORT_OPERATIONS`), spread over its
/// sessions.
const REPAIR_ROOM_OPERATIONS: u64 = 4 * REPAIR_PAGE_OPERATIONS;

/// SR-A1: the most repairs one room keeps, the oldest leaving first: as
/// many chains as a session tracks positions of
/// (`super::sync::SCOPED_SYNC_MAX_TRACKED_CHAINS`).
const REPAIR_MAX_REPAIRS: usize = sync::SCOPED_SYNC_MAX_TRACKED_CHAINS;

/// SR-A1: the most peers one repair keeps to ask, in the order it asks them.
const REPAIR_MAX_CANDIDATES: usize = 4;

/// SR-A1: how many times a repair may make no progress before it is given
/// up: every candidate once, and two more.
const REPAIR_MAX_ATTEMPTS: u32 = REPAIR_MAX_CANDIDATES as u32 + 2;

/// SR-A1: a session's timeout before any of its repairs made progress.
const REPAIR_TIMEOUT_INITIAL: Duration = Duration::from_secs(2);

/// SR-A1: the least timeout a session's round trips may bring it to: past
/// the retransmission of a lost packet at a 100 ms round trip.
const REPAIR_TIMEOUT_MIN: Duration = Duration::from_millis(500);

/// SR-A1: the most a timeout, backed off or not, may reach.
const REPAIR_TIMEOUT_MAX: Duration = Duration::from_secs(30);

/// SR-A1: how many times a repair's timeout doubles over its attempts.
const REPAIR_BACKOFF_DOUBLINGS: u32 = 3;

/// SR-A1: how long a gap whose missing operation gossip is bringing waits
/// before it is asked for: gossip's own grace for an announcement's grafts
/// (`super::gossip`'s `GOSSIP_ANNOUNCED_GRACE`).
const REPAIR_ARRIVING_GRACE: Duration = Duration::from_secs(1);

/// SR-A1: how long a repair waits before it is asked for again when the
/// session it went to could not take the request.
const REPAIR_RETRY_DELAY: Duration = Duration::from_secs(1);

/// SR-A1: the most topic pulls one room runs at once, across its sessions:
/// as many as one session ran before (`super::sync`'s
/// `SCOPED_SYNC_MAX_PULLS`).
const REPAIR_ROOM_PULLS: usize = 4;

/// One session of a room, as its repairs know it.
type SessionKey = u64;

/// What one repair repairs: a writer-lane chain by its key, or one operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RepairKey {
    Lane([u8; LANE_CHAIN_KEY_BYTES]),
    Operation(RoomOperationId),
}

/// One writer-lane chain: its lane's scope id, the author's device and that
/// device's generation.
#[derive(Clone, Copy, Debug)]
struct LaneChain {
    lane_scope: RoomScopeId,
    device_id: DeviceId,
    device_generation: u32,
}

impl LaneChain {
    /// The chain `operation` lies on, for a writer-lane operation.
    fn of(operation: &SignedRoomScopedOperation) -> Result<Option<Self>, ScopedRoomError> {
        let body = &operation.unsigned.id_body;
        if body.scope.kind != RoomScopeKind::WRITER_LANE {
            return Ok(None);
        }
        Ok(Some(Self {
            lane_scope: derive_room_scope_id(&body.scope)?,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
        }))
    }

    fn key(&self) -> [u8; LANE_CHAIN_KEY_BYTES] {
        lane_chain_key(self.lane_scope, self.device_id, self.device_generation)
    }

    /// This device's stored tip of the chain.
    fn stored_tip(&self, store: &Store) -> Result<Option<(u64, RoomOperationId)>, ScopedRoomError> {
        index::lane_chain_tip(
            store,
            self.lane_scope,
            self.device_id,
            self.device_generation,
        )
    }
}

/// What one repair wants.
enum RepairTarget {
    /// The positions of its chain past `tip` up to `upto`; while this
    /// device stores nothing of the chain, `lowest` is the least position it
    /// knows missing, which a request names.
    Lane {
        tip: Option<(u64, RoomOperationId)>,
        upto: (u64, RoomOperationId),
        lowest: (u64, RoomOperationId),
    },
    Operation(RoomOperationId),
}

impl RepairTarget {
    /// The operation ids its next request names, where the page it asks for
    /// ends on its chain, and how many operations it may bring.
    fn request(&self) -> (Vec<RoomOperationId>, u64, u64) {
        match self {
            // The answer may bring the tip itself again, so a page ends one
            // position short of a whole answer past it.
            Self::Lane {
                tip: Some(tip),
                upto,
                ..
            } => {
                let page_end = upto.0.min(tip.0.saturating_add(REPAIR_PAGE_OPERATIONS - 1));
                let operations = page_end.saturating_sub(tip.0).saturating_add(1);
                (vec![tip.1, upto.1], page_end, operations)
            }
            Self::Lane {
                tip: None, lowest, ..
            } => (vec![lowest.1], lowest.0, REPAIR_PAGE_OPERATIONS),
            Self::Operation(operation_id) => (vec![*operation_id], 0, 0),
        }
    }

    /// The operation ids it is known by.
    fn names(&self) -> Vec<RoomOperationId> {
        match self {
            Self::Lane { upto, lowest, .. } if upto.1 == lowest.1 => vec![upto.1],
            Self::Lane { upto, lowest, .. } => vec![upto.1, lowest.1],
            Self::Operation(operation_id) => vec![*operation_id],
        }
    }

    /// Whether its range was stored whole.
    fn is_done(&self) -> bool {
        matches!(self, Self::Lane { tip: Some(tip), upto, .. } if tip.0 >= upto.0)
    }
}

/// One repair.
struct Repair {
    target: RepairTarget,
    /// The topic what it wants travels on: only a session whose peer reads it
    /// is asked unless it named itself; `None` for an operation of a scope
    /// not known, which only its candidates are asked for.
    topic: Option<RoomScopeId>,
    /// Governance, asked for before content.
    governance: bool,
    /// When it opened, in the room's order.
    created: u64,
    /// The sessions to ask, in turn.
    candidates: VecDeque<SessionKey>,
    /// Its requests that made no progress.
    attempts: u32,
    /// The session its last request that made no progress went to.
    last_failed: Option<SessionKey>,
    /// Not asked for before.
    not_before: Instant,
    flight: Option<Flight>,
}

impl Repair {
    /// Adds `session` as a peer to ask, after those known.
    fn add_candidate(&mut self, session: SessionKey) {
        if !self.candidates.contains(&session) && self.candidates.len() < REPAIR_MAX_CANDIDATES {
            self.candidates.push_back(session);
        }
    }

    /// Asks `session` first from now on: its request made progress.
    fn prefer(&mut self, session: SessionKey) {
        self.candidates.retain(|candidate| *candidate != session);
        self.candidates.push_front(session);
        self.candidates.truncate(REPAIR_MAX_CANDIDATES);
    }

    /// Asks `session` last from now on: its request made no progress.
    fn demote(&mut self, session: SessionKey) {
        if let Some(position) = self
            .candidates
            .iter()
            .position(|candidate| *candidate == session)
        {
            self.candidates.remove(position);
            self.candidates.push_back(session);
        }
    }
}

/// One repair's request in flight.
struct Flight {
    session: SessionKey,
    sent_at: Instant,
    deadline: Instant,
    /// The operation ids it named.
    named: Vec<RoomOperationId>,
    /// Where the page it asked for ends on the chain; `0` for an operation.
    page_end: u64,
    /// The range-repair operations it may bring.
    operations: u64,
    /// Something it asked for landed.
    progressed: bool,
    /// Its session's round trip was sampled from it.
    sampled: bool,
}

/// One session of the room, as its repairs know it.
struct RepairPeer {
    peer: AccountId,
    queue: WeakWriterQueue,
    /// What the peer may read, by this device's state; `None` for a session
    /// that asks nothing of the room's gossip, which reads every topic.
    readers: Option<GossipReaders>,
    /// The range-repair operations in flight on it.
    operations: u64,
    /// Its smoothed round trip, once sampled, and its variation.
    srtt: Option<Duration>,
    rttvar: Duration,
}

impl RepairPeer {
    /// Whether the peer may read `topic`; never for a topic not known.
    fn reads(&self, topic: Option<RoomScopeId>) -> bool {
        match (topic, &self.readers) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(topic), Some(readers)) => readers.reads(self.peer, &topic),
        }
    }

    /// How long a request of its may make no progress.
    fn timeout(&self) -> Duration {
        self.srtt
            .map_or(REPAIR_TIMEOUT_INITIAL, |srtt| {
                srtt.saturating_add(self.rttvar.saturating_mul(4))
            })
            .clamp(REPAIR_TIMEOUT_MIN, REPAIR_TIMEOUT_MAX)
    }

    /// Takes one round trip, `rtt`, into its estimate (RFC 6298).
    fn sample(&mut self, rtt: Duration) {
        match self.srtt {
            None => {
                self.srtt = Some(rtt);
                self.rttvar = rtt / 2;
            }
            Some(srtt) => {
                let delta = srtt.abs_diff(rtt);
                self.rttvar = self.rttvar.saturating_mul(3).saturating_add(delta) / 4;
                self.srtt = Some(srtt.saturating_mul(7).saturating_add(rtt) / 8);
            }
        }
    }
}

/// Test-only (SR-A1): what one room's repairs did, for the G2 harness and
/// the repair tests.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RepairStats {
    /// Repairs opened.
    pub(super) opened: u64,
    /// `WantOps` frames the repairs sent.
    pub(super) requests: u64,
    /// Requests sent again after one made no progress within its timeout.
    pub(super) timeouts: u64,
    /// Pushed operations dropped for lying too far past their chain's tip.
    pub(super) live_dropped: u64,
    /// The most range-repair operations in flight at once.
    pub(super) in_flight_peak: u64,
    /// The most topic pulls running at once.
    pub(super) pulls_peak: usize,
    /// Operations, and their encoded bytes with their channel objects, that
    /// answers to `WantOps` and topic pulls brought.
    pub(super) pulled_operations: u64,
    pub(super) pulled_bytes: u64,
}

/// What a session asking to pull a topic is told ([`RepairSession::claim_pull`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PullClaim {
    /// The session pulls it.
    Granted,
    /// Another session of the room pulls it.
    Elsewhere,
    /// The room runs its most pulls; it waits for one to end.
    Full,
}

/// One room's repairs, sessions and topic pulls.
#[derive(Default)]
struct RepairState {
    sessions: BTreeMap<SessionKey, RepairPeer>,
    next_session: SessionKey,
    repairs: BTreeMap<RepairKey, Repair>,
    /// Every repair by when it opened, the oldest first.
    order: BTreeMap<u64, RepairKey>,
    /// The repair each operation id names -- a range's bound, the position a
    /// request of it names, an operation -- so a want of it joins that one.
    named: HashMap<RoomOperationId, RepairKey>,
    next_created: u64,
    /// The range-repair operations in flight.
    operations: u64,
    /// The topics pulled, each by one session.
    pulls: BTreeMap<RoomScopeId, SessionKey>,
    /// A driver task runs.
    driver: bool,
    /// The deadline the driver sleeps until, as it last looked.
    armed: Option<Instant>,
    /// An earlier deadline was set since: the driver must wake.
    wake: bool,
    #[cfg(test)]
    stats: RepairStats,
}

impl RepairState {
    /// Notes a deadline at `at`, waking the driver when it sleeps longer.
    fn arm(&mut self, at: Instant) {
        if self.armed.is_none_or(|armed| at < armed) {
            self.armed = Some(at);
            self.wake = true;
        }
    }

    /// Opens `repair` as `key`, making room past [`REPAIR_MAX_REPAIRS`] by
    /// giving up the oldest one not in flight, or the oldest.
    fn insert(&mut self, key: RepairKey, repair: Repair, now: Instant) {
        while self.repairs.len() >= REPAIR_MAX_REPAIRS {
            let oldest = self
                .order
                .values()
                .find(|key| {
                    self.repairs
                        .get(*key)
                        .is_some_and(|repair| repair.flight.is_none())
                })
                .or_else(|| self.order.values().next())
                .copied();
            match oldest {
                Some(oldest) => {
                    self.remove(&oldest);
                }
                None => break,
            }
        }
        if repair.not_before > now {
            self.arm(repair.not_before);
        }
        for operation_id in repair.target.names() {
            self.name(operation_id, key);
        }
        self.order.insert(repair.created, key);
        self.repairs.insert(key, repair);
        #[cfg(test)]
        {
            self.stats.opened += 1;
        }
    }

    /// Closes `key`'s repair.
    fn remove(&mut self, key: &RepairKey) -> Option<Repair> {
        let mut repair = self.repairs.remove(key)?;
        self.order.remove(&repair.created);
        let flight = repair.flight.take();
        let named = flight.iter().flat_map(|flight| flight.named.iter());
        for operation_id in repair.target.names().iter().chain(named) {
            if self.named.get(operation_id) == Some(key) {
                self.named.remove(operation_id);
            }
        }
        if let Some(flight) = &flight {
            self.unfly(flight);
        }
        Some(repair)
    }

    /// Names `operation_id` as `key`'s: a range naming what an operation
    /// repair wants brings it, so that repair closes.
    fn name(&mut self, operation_id: RoomOperationId, key: RepairKey) {
        if let Some(other @ RepairKey::Operation(_)) = self.named.get(&operation_id).copied()
            && other != key
        {
            self.remove(&other);
        }
        self.named.insert(operation_id, key);
    }

    /// Moves `key`'s name `old` to `new`; `old` stays named while a request
    /// in flight names it.
    fn rename(&mut self, key: RepairKey, old: RoomOperationId, new: RoomOperationId) {
        let flying = self
            .repairs
            .get(&key)
            .and_then(|repair| repair.flight.as_ref())
            .is_some_and(|flight| flight.named.contains(&old));
        if !flying && self.named.get(&old) == Some(&key) {
            self.named.remove(&old);
        }
        self.name(new, key);
    }

    /// Takes `flight`, just ended, out of the counts, and forgets the names
    /// only it kept.
    fn unfly(&mut self, flight: &Flight) {
        self.operations = self.operations.saturating_sub(flight.operations);
        if let Some(session) = self.sessions.get_mut(&flight.session) {
            session.operations = session.operations.saturating_sub(flight.operations);
        }
    }

    /// Ends `key`'s flight, `progressed` or not, and forgets the names only
    /// it kept.
    fn ground(&mut self, key: RepairKey) -> Option<Flight> {
        let repair = self.repairs.get_mut(&key)?;
        let flight = repair.flight.take()?;
        let names = repair.target.names();
        for operation_id in &flight.named {
            if !names.contains(operation_id) && self.named.get(operation_id) == Some(&key) {
                self.named.remove(operation_id);
            }
        }
        self.unfly(&flight);
        Some(flight)
    }

    /// `key`'s page landed: its session is asked first for the next.
    fn land(&mut self, key: RepairKey) {
        if let Some(flight) = self.ground(key)
            && let Some(repair) = self.repairs.get_mut(&key)
        {
            repair.prefer(flight.session);
            repair.attempts = 0;
            repair.last_failed = None;
        }
    }

    /// Samples the round trip of `key`'s flight when what it asked for came
    /// from its own session's peer, `origin`, for the first time.
    fn sample(&mut self, key: &RepairKey, now: Instant, origin: Option<AccountId>) {
        let Some(flight) = self
            .repairs
            .get_mut(key)
            .and_then(|repair| repair.flight.as_mut())
        else {
            return;
        };
        let Some(session) = self.sessions.get_mut(&flight.session) else {
            return;
        };
        if flight.sampled || origin != Some(session.peer) {
            return;
        }
        flight.sampled = true;
        session.sample(now.saturating_duration_since(flight.sent_at));
    }

    /// Wants the positions of `chain` up to `upto`: opens its range repair,
    /// or widens the one open, from `tip`, this device's stored tip when
    /// read, with `lowest` the least position known missing, and asks
    /// `advertisers` first, not before `not_before`.
    #[allow(clippy::too_many_arguments)]
    fn want_lane(
        &mut self,
        now: Instant,
        chain: LaneChain,
        topic: Option<RoomScopeId>,
        tip: Option<(u64, RoomOperationId)>,
        lowest: (u64, RoomOperationId),
        upto: (u64, RoomOperationId),
        advertisers: &[SessionKey],
        not_before: Instant,
    ) {
        let key = RepairKey::Lane(chain.key());
        let Some(repair) = self.repairs.get_mut(&key) else {
            if tip.is_some_and(|tip| tip.0 >= upto.0) {
                return;
            }
            let created = self.next_created;
            self.next_created += 1;
            let mut repair = Repair {
                target: RepairTarget::Lane { tip, upto, lowest },
                topic,
                governance: false,
                created,
                candidates: VecDeque::new(),
                attempts: 0,
                last_failed: None,
                not_before,
                flight: None,
            };
            for advertiser in advertisers {
                repair.add_candidate(*advertiser);
            }
            self.insert(key, repair, now);
            return;
        };
        for advertiser in advertisers {
            repair.add_candidate(*advertiser);
        }
        let earlier = not_before < repair.not_before;
        if earlier {
            repair.not_before = not_before;
        }
        let mut renames = Vec::new();
        if let RepairTarget::Lane {
            tip: known_tip,
            upto: known_upto,
            lowest: known_lowest,
        } = &mut repair.target
        {
            if let Some(tip) = tip
                && known_tip.is_none_or(|known| tip.0 > known.0)
            {
                *known_tip = Some(tip);
            }
            if upto.0 > known_upto.0 {
                renames.push((known_upto.1, upto.1));
                *known_upto = upto;
            }
            if lowest.0 < known_lowest.0 {
                renames.push((known_lowest.1, lowest.1));
                *known_lowest = lowest;
            }
        }
        let done = repair.target.is_done();
        for (old, new) in renames {
            self.rename(key, old, new);
        }
        if done {
            self.remove(&key);
        } else if earlier && not_before > now {
            self.arm(not_before);
        }
    }

    /// Wants `operation_id`, of `topic`: joins the repair naming it, or
    /// opens an operation repair, asking `advertisers` first, not before
    /// `not_before`.
    #[allow(clippy::too_many_arguments)]
    fn want_operation(
        &mut self,
        now: Instant,
        operation_id: RoomOperationId,
        topic: Option<RoomScopeId>,
        governance: bool,
        advertisers: &[SessionKey],
        not_before: Instant,
    ) {
        if let Some(key) = self.named.get(&operation_id).copied()
            && let Some(repair) = self.repairs.get_mut(&key)
        {
            for advertiser in advertisers {
                repair.add_candidate(*advertiser);
            }
            repair.not_before = repair.not_before.min(not_before);
            return;
        }
        let created = self.next_created;
        self.next_created += 1;
        let mut repair = Repair {
            target: RepairTarget::Operation(operation_id),
            topic,
            governance,
            created,
            candidates: VecDeque::new(),
            attempts: 0,
            last_failed: None,
            not_before,
            flight: None,
        };
        for advertiser in advertisers {
            repair.add_candidate(*advertiser);
        }
        self.insert(RepairKey::Operation(operation_id), repair, now);
    }

    /// `session`'s peer pushed position `head` of the chain `chain`: it holds
    /// the chain up to it, so it is asked for the chain's range when that
    /// goes past this device's tip. Whether the chain's range is open.
    fn advertised(
        &mut self,
        chain: [u8; LANE_CHAIN_KEY_BYTES],
        head: u64,
        session: SessionKey,
    ) -> bool {
        let Some(repair) = self.repairs.get_mut(&RepairKey::Lane(chain)) else {
            return false;
        };
        if let RepairTarget::Lane { tip, .. } = &repair.target
            && tip.is_none_or(|tip| head > tip.0)
        {
            repair.add_candidate(session);
        }
        true
    }

    /// `positions`, each an admitted operation's chain (for a writer-lane
    /// one), position and id, landed here, arriving from `origin`: the
    /// operation repairs of them close, and the ranges of their chains move
    /// on -- closing once stored whole, asking for their next page once the
    /// page in flight landed.
    fn admitted(
        &mut self,
        now: Instant,
        positions: &[(Option<[u8; LANE_CHAIN_KEY_BYTES]>, u64, RoomOperationId)],
        origin: Option<AccountId>,
    ) {
        let mut closed = Vec::new();
        let mut moved = BTreeSet::new();
        for (chain, seq, operation_id) in positions {
            if let Some(key @ RepairKey::Operation(_)) = self.named.get(operation_id).copied() {
                closed.push(key);
            }
            let Some(chain) = chain else {
                continue;
            };
            let key = RepairKey::Lane(*chain);
            if let Some(Repair {
                target: RepairTarget::Lane { tip, .. },
                ..
            }) = self.repairs.get_mut(&key)
                && tip.is_none_or(|tip| *seq > tip.0)
            {
                *tip = Some((*seq, *operation_id));
                moved.insert(key);
            }
        }
        if closed.is_empty() && moved.is_empty() {
            return;
        }
        for key in closed {
            self.sample(&key, now, origin);
            self.remove(&key);
        }
        for key in moved {
            self.sample(&key, now, origin);
            let Some(repair) = self.repairs.get_mut(&key) else {
                continue;
            };
            if repair.target.is_done() {
                self.remove(&key);
                continue;
            }
            let RepairTarget::Lane { tip: Some(tip), .. } = repair.target else {
                continue;
            };
            let landed = repair.flight.as_mut().is_some_and(|flight| {
                flight.progressed = true;
                tip.0 >= flight.page_end
            });
            if landed {
                self.land(key);
            }
        }
        self.dispatch(now);
    }

    /// `operation_ids` arrived, admitted or not: the operation repairs of
    /// them close, and a range of a chain this device stores nothing of,
    /// whose request named one, asks for the next position down.
    fn arrived(&mut self, now: Instant, operation_ids: &[RoomOperationId]) {
        let mut changed = false;
        for operation_id in operation_ids {
            let Some(key) = self.named.get(operation_id).copied() else {
                continue;
            };
            match key {
                RepairKey::Operation(_) => {
                    self.remove(&key);
                    changed = true;
                }
                RepairKey::Lane(_) => {
                    let landed = self.repairs.get(&key).is_some_and(|repair| {
                        matches!(repair.target, RepairTarget::Lane { tip: None, .. })
                            && repair
                                .flight
                                .as_ref()
                                .is_some_and(|flight| flight.named.contains(operation_id))
                    });
                    if landed {
                        self.land(key);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.dispatch(now);
        }
    }

    /// Ends every flight whose deadline passed: one that made progress
    /// leaves its session first for the next request, one that made none
    /// counts an attempt and leaves it last, and a repair past
    /// [`REPAIR_MAX_ATTEMPTS`] is given up. Then asks for what waits.
    fn expire(&mut self, now: Instant) {
        let expired: Vec<RepairKey> = self
            .repairs
            .iter()
            .filter(|(_, repair)| {
                repair
                    .flight
                    .as_ref()
                    .is_some_and(|flight| flight.deadline <= now)
            })
            .map(|(key, _)| *key)
            .collect();
        for key in expired {
            let Some(flight) = self.ground(key) else {
                continue;
            };
            let Some(repair) = self.repairs.get_mut(&key) else {
                continue;
            };
            if flight.progressed {
                repair.prefer(flight.session);
                continue;
            }
            repair.attempts += 1;
            repair.demote(flight.session);
            repair.last_failed = Some(flight.session);
            #[cfg(test)]
            {
                self.stats.timeouts += 1;
            }
            if repair.attempts > REPAIR_MAX_ATTEMPTS {
                match key {
                    RepairKey::Lane(chain) => tracing::debug!(
                        ?chain,
                        "scoped repair: giving a chain's range up, no peer brought it"
                    ),
                    RepairKey::Operation(operation) => tracing::debug!(
                        ?operation,
                        "scoped repair: giving an operation up, no peer brought it"
                    ),
                }
                self.remove(&key);
            }
        }
        self.dispatch(now);
    }

    /// `session` ended: its requests in flight wait for another session,
    /// nothing counted against them, and its pulls end.
    fn leave(&mut self, now: Instant, session: SessionKey) {
        self.pulls.retain(|_, owner| *owner != session);
        let flying: Vec<RepairKey> = self
            .repairs
            .iter()
            .filter(|(_, repair)| {
                repair
                    .flight
                    .as_ref()
                    .is_some_and(|flight| flight.session == session)
            })
            .map(|(key, _)| *key)
            .collect();
        for key in flying {
            self.ground(key);
        }
        for repair in self.repairs.values_mut() {
            repair.candidates.retain(|candidate| *candidate != session);
        }
        self.sessions.remove(&session);
        if self.sessions.is_empty() {
            self.wake = true;
        }
        self.dispatch(now);
    }

    /// The session `repair` goes to next: its first candidate with room for
    /// `operations` more range-repair operations (any, for an operation
    /// repair, `None`); while a candidate lives and the repair never failed,
    /// none but a candidate; else the least loaded session whose peer reads
    /// its topic, past the one that failed last.
    fn choose(&self, repair: &Repair, operations: Option<u64>) -> Option<SessionKey> {
        let fits = |session: &RepairPeer| {
            operations.is_none_or(|operations| {
                session.operations.saturating_add(operations) <= REPAIR_SESSION_OPERATIONS
            })
        };
        let mut waiting = false;
        for candidate in &repair.candidates {
            if let Some(session) = self.sessions.get(candidate) {
                if fits(session) {
                    return Some(*candidate);
                }
                waiting = true;
            }
        }
        if waiting && repair.attempts == 0 {
            return None;
        }
        self.sessions
            .iter()
            .filter(|&(key, session)| {
                Some(*key) != repair.last_failed && session.reads(repair.topic) && fits(session)
            })
            .min_by_key(|(_, session)| session.operations)
            .map(|(key, _)| *key)
    }

    /// Asks for every repair not in flight whose time came -- governance
    /// first, then the oldest first -- each of its chosen session
    /// ([`Self::choose`]), within the room's and each session's bound on
    /// range-repair operations in flight: operation repairs in `WantOps`
    /// frames of their own, ranges packed a page to a frame. A frame its
    /// session could not take leaves its repairs waiting a little.
    fn dispatch(&mut self, now: Instant) {
        if self.sessions.is_empty() {
            return;
        }
        let mut ready = Vec::new();
        for governance in [true, false] {
            ready.extend(
                self.order
                    .values()
                    .filter(|key| {
                        self.repairs.get(*key).is_some_and(|repair| {
                            repair.governance == governance
                                && repair.flight.is_none()
                                && repair.not_before <= now
                        })
                    })
                    .copied(),
            );
        }
        let mut frames: Vec<WantFrame> = Vec::new();
        for key in ready {
            let Some(repair) = self.repairs.get(&key) else {
                continue;
            };
            let lane = matches!(repair.target, RepairTarget::Lane { .. });
            let (named, page_end, operations) = repair.target.request();
            if lane && self.operations.saturating_add(operations) > REPAIR_ROOM_OPERATIONS {
                continue;
            }
            let Some(session_key) = self.choose(repair, lane.then_some(operations)) else {
                continue;
            };
            let Some(session) = self.sessions.get_mut(&session_key) else {
                continue;
            };
            let backoff = 1_u32 << repair.attempts.min(REPAIR_BACKOFF_DOUBLINGS);
            let deadline = now
                + session
                    .timeout()
                    .saturating_mul(backoff)
                    .min(REPAIR_TIMEOUT_MAX);
            if lane {
                session.operations = session.operations.saturating_add(operations);
                self.operations = self.operations.saturating_add(operations);
            }
            let frame = match frames.iter_mut().position(|frame| {
                frame.session == session_key
                    && frame.lane == lane
                    && frame.ids.len() + named.len() <= ROOM_SCOPED_SESSION_WANT_OPERATIONS
                    && (!lane || frame.operations + operations <= REPAIR_PAGE_OPERATIONS)
            }) {
                Some(position) => &mut frames[position],
                None => {
                    frames.push(WantFrame {
                        session: session_key,
                        lane,
                        ids: Vec::new(),
                        operations: 0,
                        keys: Vec::new(),
                    });
                    let last = frames.len() - 1;
                    &mut frames[last]
                }
            };
            frame.ids.extend(named.iter().copied());
            frame.operations += operations;
            frame.keys.push(key);
            if let Some(repair) = self.repairs.get_mut(&key) {
                repair.flight = Some(Flight {
                    session: session_key,
                    sent_at: now,
                    deadline,
                    named,
                    page_end,
                    operations: if lane { operations } else { 0 },
                    progressed: false,
                    sampled: false,
                });
            }
            self.arm(deadline);
        }
        for mut frame in frames {
            frame.ids.sort_unstable();
            frame.ids.dedup();
            let sent = self
                .sessions
                .get(&frame.session)
                .and_then(|session| session.queue.upgrade())
                .is_some_and(|queue| sync::send_want_ops(&queue, &frame.ids).is_ok());
            if sent {
                #[cfg(test)]
                {
                    self.stats.requests += 1;
                }
                continue;
            }
            let retry = now + REPAIR_RETRY_DELAY;
            for key in frame.keys {
                self.ground(key);
                if let Some(repair) = self.repairs.get_mut(&key) {
                    repair.not_before = retry;
                }
            }
            self.arm(retry);
        }
        #[cfg(test)]
        {
            self.stats.in_flight_peak = self.stats.in_flight_peak.max(self.operations);
        }
    }

    /// The earliest deadline the driver must wake for: a flight's, or a
    /// waiting repair's time to be asked for.
    fn next_deadline(&self, now: Instant) -> Option<Instant> {
        self.repairs
            .values()
            .filter_map(|repair| match &repair.flight {
                Some(flight) => Some(flight.deadline),
                None if repair.not_before > now => Some(repair.not_before),
                None => None,
            })
            .min()
    }

    /// Lets `session` pull `topic` unless another session pulls it or the
    /// room runs its most pulls.
    fn claim_pull(&mut self, session: SessionKey, topic: RoomScopeId) -> PullClaim {
        match self.pulls.get(&topic) {
            Some(owner) if *owner == session => PullClaim::Granted,
            Some(_) => PullClaim::Elsewhere,
            None if self.pulls.len() >= REPAIR_ROOM_PULLS => PullClaim::Full,
            None => {
                self.pulls.insert(topic, session);
                #[cfg(test)]
                {
                    self.stats.pulls_peak = self.stats.pulls_peak.max(self.pulls.len());
                }
                PullClaim::Granted
            }
        }
    }
}

/// One `WantOps` frame [`RepairState::dispatch`] builds.
struct WantFrame {
    session: SessionKey,
    /// Ranges, rather than operation repairs.
    lane: bool,
    ids: Vec<RoomOperationId>,
    operations: u64,
    keys: Vec<RepairKey>,
}

/// One room's [`RepairState`], and the notification its driver waits on.
#[derive(Default)]
struct RoomRepairs {
    state: Mutex<RepairState>,
    wake: Notify,
}

impl RoomRepairs {
    fn lock(&self) -> MutexGuard<'_, RepairState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `change` over the state now, then wakes the driver when the
    /// change set a deadline earlier than it sleeps until.
    fn change<R>(&self, change: impl FnOnce(&mut RepairState, Instant) -> R) -> R {
        let now = Instant::now();
        let (result, wake) = {
            let mut state = self.lock();
            let result = change(&mut state, now);
            (result, std::mem::take(&mut state.wake))
        };
        if wake {
            self.wake.notify_one();
        }
        result
    }
}

/// The room's driver: fires every deadline, sleeping until the earliest, and
/// ends once the room has no session.
async fn drive(room: Arc<RoomRepairs>) {
    loop {
        let deadline = {
            let mut state = room.lock();
            if state.sessions.is_empty() {
                state.driver = false;
                state.armed = None;
                return;
            }
            let now = Instant::now();
            state.expire(now);
            let deadline = state.next_deadline(now);
            state.armed = deadline;
            state.wake = false;
            deadline
        };
        match deadline {
            Some(deadline) => {
                tokio::select! {
                    () = room.wake.notified() => {}
                    () = tokio::time::sleep_until(deadline) => {}
                }
            }
            None => room.wake.notified().await,
        }
    }
}

/// SR-A1: every room's repairs and topic pulls (see the module doc), held by
/// the app's `super::registry::ScopedRoomRuntime`.
#[derive(Default)]
pub(super) struct Repairs {
    rooms: Mutex<BTreeMap<RoomId, Arc<RoomRepairs>>>,
}

impl Repairs {
    fn rooms(&self) -> MutexGuard<'_, BTreeMap<RoomId, Arc<RoomRepairs>>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn room(&self, room_id: RoomId) -> Arc<RoomRepairs> {
        Arc::clone(self.rooms().entry(room_id).or_default())
    }

    fn existing(&self, room_id: RoomId) -> Option<Arc<RoomRepairs>> {
        self.rooms().get(&room_id).cloned()
    }

    /// Registers a session of `room_id` with `peer`, which the room's repairs
    /// send their requests through `queue`, held weakly; `readers` tells
    /// what the peer may read. Starts the room's driver when none runs, and
    /// asks for what waits. The session leaves when the returned
    /// [`RepairSession`] drops.
    pub(super) fn join(
        &self,
        room_id: RoomId,
        peer: AccountId,
        queue: &WriterQueue,
        readers: Option<GossipReaders>,
    ) -> RepairSession {
        let room = self.room(room_id);
        let queue = queue.downgrade();
        let (key, start) = room.change(|state, now| {
            let key = state.next_session;
            state.next_session += 1;
            state.sessions.insert(
                key,
                RepairPeer {
                    peer,
                    queue,
                    readers,
                    operations: 0,
                    srtt: None,
                    rttvar: Duration::ZERO,
                },
            );
            let start = !state.driver;
            state.driver = true;
            state.dispatch(now);
            (key, start)
        });
        if start {
            tokio::spawn(drive(Arc::clone(&room)));
        }
        RepairSession { room, key }
    }

    /// `operations`, just admitted into `room_id` from `origin`'s session,
    /// if any, move the room's repairs on ([`RepairState::admitted`]).
    pub(super) fn admitted(
        &self,
        room_id: RoomId,
        operations: &[SignedRoomScopedOperation],
        origin: Option<AccountId>,
    ) {
        let Some(room) = self.existing(room_id) else {
            return;
        };
        let positions: Vec<(Option<[u8; LANE_CHAIN_KEY_BYTES]>, u64, RoomOperationId)> = operations
            .iter()
            .map(|operation| {
                let chain = LaneChain::of(operation).ok().flatten();
                (
                    chain.map(|chain| chain.key()),
                    operation.unsigned.id_body.author_seq,
                    operation.unsigned.operation_id,
                )
            })
            .collect();
        room.change(|state, now| state.admitted(now, &positions, origin));
    }

    /// `operations`, which `room_id`'s pending buffer dropped for want of
    /// room, are wanted again: each chain's range from its stored tip up to
    /// the greatest of them, and the rest by id, asking the sessions with
    /// `origin`, whose batch the drop came with, first.
    pub(super) fn dropped(
        &self,
        store: &Store,
        room_id: RoomId,
        operations: &[SignedRoomScopedOperation],
        origin: Option<AccountId>,
    ) -> Result<(), ScopedRoomError> {
        if operations.is_empty() {
            return Ok(());
        }
        type DroppedRange = (
            LaneChain,
            Option<RoomScopeId>,
            (u64, RoomOperationId),
            (u64, RoomOperationId),
        );
        let mut lanes: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], DroppedRange> = BTreeMap::new();
        let mut others = Vec::new();
        for operation in operations {
            let body = &operation.unsigned.id_body;
            let topic = derive_room_scoped_gossip_topic(&body.scope)?;
            let position = (body.author_seq, operation.unsigned.operation_id);
            match LaneChain::of(operation)? {
                Some(chain) => {
                    lanes
                        .entry(chain.key())
                        .and_modify(|range| {
                            range.2 = range.2.min(position);
                            range.3 = range.3.max(position);
                        })
                        .or_insert((chain, topic, position, position));
                }
                None => others.push((topic, operation.unsigned.operation_id)),
            }
        }
        let mut tips = BTreeMap::new();
        for (key, (chain, ..)) in &lanes {
            tips.insert(*key, chain.stored_tip(store)?);
        }
        let room = self.room(room_id);
        room.change(|state, now| {
            let advertisers: Vec<SessionKey> = state
                .sessions
                .iter()
                .filter(|(_, session)| origin == Some(session.peer))
                .map(|(key, _)| *key)
                .collect();
            for (key, (chain, topic, lowest, upto)) in lanes {
                let tip = tips.get(&key).copied().flatten();
                state.want_lane(now, chain, topic, tip, lowest, upto, &advertisers, now);
            }
            for (topic, operation_id) in others {
                state.want_operation(now, operation_id, topic, true, &advertisers, now);
            }
            state.dispatch(now);
        });
        Ok(())
    }

    /// Test-only: what `room_id`'s repairs did so far.
    #[cfg(test)]
    pub(super) fn stats(&self, room_id: RoomId) -> RepairStats {
        self.existing(room_id)
            .map(|room| room.lock().stats)
            .unwrap_or_default()
    }
}

/// One session's registration with its room's repairs ([`Repairs::join`]),
/// withdrawn when dropped, however the session ends.
pub(super) struct RepairSession {
    room: Arc<RoomRepairs>,
    key: SessionKey,
}

impl Drop for RepairSession {
    fn drop(&mut self) {
        let key = self.key;
        self.room.change(|state, now| state.leave(now, key));
    }
}

impl RepairSession {
    /// `operations`, a push this session's peer sent, less every one lying
    /// more than [`REPAIR_LIVE_WINDOW`] positions past its chain's tip --
    /// counting the positions the push itself brings in a row -- whose
    /// chain's range this session's peer is asked for instead, up to the
    /// farthest. A chain this device stores nothing of keeps its operations
    /// waiting in the pending buffer. Every chain whose range is open counts
    /// this session's peer, which showed it holds the chain up to what it
    /// pushed, among the peers to ask.
    pub(super) fn screen(
        &self,
        store: &Store,
        operations: Vec<SignedRoomScopedOperation>,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedSyncError> {
        type ChainBatch = (LaneChain, Option<RoomScopeId>, Vec<(u64, RoomOperationId)>);
        let mut chains: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], ChainBatch> = BTreeMap::new();
        for operation in &operations {
            let Some(chain) = LaneChain::of(operation)? else {
                continue;
            };
            let body = &operation.unsigned.id_body;
            let topic = derive_room_scoped_gossip_topic(&body.scope)?;
            chains
                .entry(chain.key())
                .or_insert_with(|| (chain, topic, Vec::new()))
                .2
                .push((body.author_seq, operation.unsigned.operation_id));
        }
        if chains.is_empty() {
            return Ok(operations);
        }
        let mut far: BTreeSet<RoomOperationId> = BTreeSet::new();
        let mut ranges = Vec::new();
        let mut heads = Vec::with_capacity(chains.len());
        for (key, (chain, topic, mut positions)) in chains {
            positions.sort_unstable();
            let Some(head) = positions.last().copied() else {
                continue;
            };
            heads.push((key, head.0));
            let Some(tip) = chain.stored_tip(store)? else {
                continue;
            };
            let mut reach = tip.0;
            for (seq, _) in &positions {
                if *seq == reach.saturating_add(1) {
                    reach = *seq;
                }
            }
            let limit = reach.saturating_add(REPAIR_LIVE_WINDOW);
            let beyond: Vec<(u64, RoomOperationId)> = positions
                .into_iter()
                .filter(|(seq, _)| *seq > limit)
                .collect();
            if let Some(upto) = beyond.last().copied() {
                far.extend(beyond.iter().map(|(_, operation_id)| *operation_id));
                ranges.push((chain, topic, tip, upto));
            }
        }
        let session = self.key;
        #[cfg(test)]
        let dropped = u64::try_from(far.len()).unwrap_or(u64::MAX);
        self.room.change(|state, now| {
            let mut open = false;
            for (key, head) in heads {
                open |= state.advertised(key, head, session);
            }
            #[cfg(test)]
            {
                state.stats.live_dropped += dropped;
            }
            // A push of no chain under repair changes nothing to ask for.
            if !open && ranges.is_empty() {
                return;
            }
            for (chain, topic, tip, upto) in ranges {
                state.want_lane(now, chain, topic, Some(tip), upto, upto, &[session], now);
            }
            state.dispatch(now);
        });
        Ok(operations
            .into_iter()
            .filter(|operation| !far.contains(&operation.unsigned.operation_id))
            .collect())
    }

    /// Wants the positions `gaps` name, each the previous position of a
    /// pending operation's chain, as ranges of their chains from this
    /// device's stored tips: this session's peer is asked first for those it
    /// `advertised`, and one whose missing operation gossip is bringing
    /// (`arriving`) waits [`REPAIR_ARRIVING_GRACE`] first.
    pub(super) fn want_lanes(
        &self,
        store: &Store,
        gaps: &[&ScopedLaneGap],
        advertised: impl Fn(&ScopedLaneGap) -> bool,
        arriving: impl Fn(&RoomOperationId) -> bool,
    ) -> Result<(), ScopedSyncError> {
        if gaps.is_empty() {
            return Ok(());
        }
        let mut wants = Vec::with_capacity(gaps.len());
        for gap in gaps {
            let chain = LaneChain {
                lane_scope: derive_room_scope_id(&gap.scope)?,
                device_id: gap.device_id,
                device_generation: gap.device_generation,
            };
            let topic = derive_room_scoped_gossip_topic(&gap.scope)?;
            let position = (gap.seq, gap.operation_id);
            wants.push((
                chain,
                topic,
                position,
                advertised(*gap),
                arriving(&gap.operation_id),
            ));
        }
        // Only a chain no range is open of needs its tip read.
        let fresh: BTreeSet<[u8; LANE_CHAIN_KEY_BYTES]> = {
            let state = self.room.lock();
            wants
                .iter()
                .map(|(chain, ..)| chain.key())
                .filter(|key| !state.repairs.contains_key(&RepairKey::Lane(*key)))
                .collect()
        };
        let mut tips = BTreeMap::new();
        for (chain, ..) in &wants {
            let key = chain.key();
            if fresh.contains(&key) && !tips.contains_key(&key) {
                tips.insert(key, chain.stored_tip(store)?);
            }
        }
        let session = [self.key];
        self.room.change(|state, now| {
            for (chain, topic, position, advertised, arriving) in wants {
                let tip = tips.get(&chain.key()).copied().flatten();
                let advertisers: &[SessionKey] = if advertised { &session } else { &[] };
                let not_before = if arriving {
                    now + REPAIR_ARRIVING_GRACE
                } else {
                    now
                };
                state.want_lane(
                    now,
                    chain,
                    topic,
                    tip,
                    position,
                    position,
                    advertisers,
                    not_before,
                );
            }
            state.dispatch(now);
        });
        Ok(())
    }

    /// Wants `operations`, each with its scope when known, asking this
    /// session's peer first: a governance scope's before content.
    pub(super) fn want_operations(
        &self,
        operations: impl IntoIterator<Item = (Option<RoomScopeIdBody>, RoomOperationId)>,
    ) {
        let wants: Vec<(Option<RoomScopeId>, bool, RoomOperationId)> = operations
            .into_iter()
            .map(|(scope, operation_id)| {
                let topic =
                    scope.and_then(|scope| derive_room_scoped_gossip_topic(&scope).ok().flatten());
                let governance =
                    scope.is_some_and(|scope| scope.kind != RoomScopeKind::WRITER_LANE);
                (topic, governance, operation_id)
            })
            .collect();
        if wants.is_empty() {
            return;
        }
        let session = [self.key];
        self.room.change(|state, now| {
            for (topic, governance, operation_id) in wants {
                state.want_operation(now, operation_id, topic, governance, &session, now);
            }
            state.dispatch(now);
        });
    }

    /// `operation_ids` arrived over this session, admitted or not
    /// ([`RepairState::arrived`]).
    pub(super) fn arrived(&self, operation_ids: &[RoomOperationId]) {
        if operation_ids.is_empty() {
            return;
        }
        self.room
            .change(|state, now| state.arrived(now, operation_ids));
    }

    /// Asks to pull `topic`'s operations on this session (see the module
    /// doc's "Topic pulls").
    pub(super) fn claim_pull(&self, topic: RoomScopeId) -> PullClaim {
        let session = self.key;
        self.room
            .change(|state, _| state.claim_pull(session, topic))
    }

    /// This session's pull of `topic` ended, if it ran one.
    pub(super) fn release_pull(&self, topic: &RoomScopeId) {
        let session = self.key;
        self.room.change(|state, _| {
            if state.pulls.get(topic) == Some(&session) {
                state.pulls.remove(topic);
            }
        });
    }

    /// The topics other sessions of the room pull now.
    pub(super) fn pulls_elsewhere(&self) -> BTreeSet<RoomScopeId> {
        let state = self.room.lock();
        state
            .pulls
            .iter()
            .filter(|(_, owner)| **owner != self.key)
            .map(|(topic, _)| *topic)
            .collect()
    }

    /// Test-only: counts what one `OpsPush`, `operations` with `objects`,
    /// brought over this session.
    #[cfg(test)]
    pub(super) fn note_pulled(
        &self,
        operations: &[SignedRoomScopedOperation],
        objects: &[RoomScopedObjectPush],
    ) {
        let encoded: usize = operations
            .iter()
            .map(|operation| encode_canonical_body(operation).map_or(0, |body| body.len()))
            .sum();
        let ciphertext: usize = objects.iter().map(|object| object.ciphertext.len()).sum();
        let bytes = u64::try_from(encoded.saturating_add(ciphertext)).unwrap_or(u64::MAX);
        let count = u64::try_from(operations.len()).unwrap_or(u64::MAX);
        let mut state = self.room.lock();
        state.stats.pulled_operations += count;
        state.stats.pulled_bytes += bytes;
    }
}
