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
//!   one `WantOps` naming the tip's operation and the wanted one -- or the
//!   farthest position the peer asked showed it holds, when that lies lower
//!   -- which the responder answers with the chain's positions from the tip
//!   on, oldest first, at most [`REPAIR_PAGE_OPERATIONS`] of them
//!   (`super::sync`'s `serve_want_ops`). Once a page has landed, the next is
//!   asked for from the new tip, so a range resumes wherever it stopped. A
//!   chain this device stores nothing of is asked for by the lowest position
//!   it knows missing, which the responder answers from the chain's start
//!   once asked again.
//! - An **operation repair** of one operation by id: a reference of a
//!   pending operation that no chain's range brings, a head of a peer's heads
//!   round this device lacks, the create a stored touch names.
//!
//! A gap opens a repair wherever it shows: a pending operation waiting for its
//! chain's previous position or another reference; an operation a peer
//! brought, its signature verified, that lies more than
//! [`REPAIR_LIVE_WINDOW`] positions past its chain's tip, which admission
//! leaves out of the pending buffer ([`Repairs::far_ahead`]), since the range
//! brings it in order; a head this device lacks; and every operation the
//! pending buffer drops for want of room ([`Repairs::dropped`]), so an
//! overflow never loses anything for good. Only operations whose signatures
//! verified open ranges or name the peers to ask, so a forged position steers
//! nothing.
//!
//! Each repair is in flight on exactly one session at a time. It prefers the
//! peers that showed they hold what it wants, and governance goes before
//! content. A repair that makes no progress within its session's timeout
//! goes to a peer that has not failed it, while one is left; one that lands,
//! by any path, closes. A session's timeout follows its round trips as TCP
//! reckons one: the smoothed round trip plus four times its variation,
//! doubled for each of the session's timeouts without progress since its
//! last round trip was timed (RFC 6298, section 5.5). PB-E: a round trip is
//! timed by the first admission answering a request of the session, however
//! late -- after its flight timed out and went elsewhere too -- and never by
//! a request asked of the same session again before an answer (Karn's rule);
//! before any, by the session's digest and the heads answering it. A lane gap
//! of at most [`REPAIR_REORDER_POSITIONS`] positions waits a little for the
//! live path's reordering first ([`reorder_grace`]). The operations in
//! flight are bounded per session and per room, and the operation ids per
//! session, so what the repairs bring never outruns what the pending buffer
//! and admission take.
//!
//! ## Topic pulls
//!
//! A topic pull (`super::sync`'s "Topic pulls") runs on one session of the
//! room at a time, and the room runs at most [`REPAIR_ROOM_PULLS`] at once
//! ([`RepairSession::claim_pull`]). Another session wanting the same topic
//! leaves it to the one pulling, and its heads of the topic wait for that
//! pull's end, so a returning device pulls what it missed once, not once per
//! session. A pull one of whose windows, asked for, does not end within
//! [`REPAIR_PULL_GRACE`] -- or [`REPAIR_PULL_ROUND_TRIPS`] of its session's
//! round trips, when longer, at most [`REPAIR_PULL_PATIENCE_MAX`] -- loses
//! its claim: its session gives it up, the other sessions' heads of the
//! topic go ahead, and another session may pull it instead. How much a
//! window brings does not matter, so a slow pull of large operations keeps
//! its claim, and while the room's pending buffer takes nothing no claim
//! ages ([`RepairSession::pull_paused`]). Every claim given back -- a pull
//! that ended, or one whose session ended with it running, as a double
//! dial's losing link does -- tells the room's sessions at once
//! ([`RepairSession::claims_returned`]): the heads they parked behind it go
//! ahead then, not at their next frame or anti-entropy round, which a quiet
//! session sees only an interval later.
//!
//! ## Bounds
//!
//! A room keeps at most [`REPAIR_MAX_REPAIRS`] repairs, the oldest leaving
//! first, and a repair is counted against [`REPAIR_OPENER_OPENS`] for the
//! account of the session actually asked; each repair keeps at most
//! [`REPAIR_MAX_CANDIDATES`] peers to ask. The ranges asked of an account
//! have at most [`REPAIR_OPENER_OPERATIONS`] in flight, charged to that
//! account alone; only advertising accounts' sessions are asked, rotating
//! among those with budget, and the range is given up after
//! [`REPAIR_MAX_ATTEMPTS`] failures (G1/G2): a peer pushing far-ahead
//! positions of chains nobody else holds costs its own requests, never the
//! honest sessions' attempts and timeouts. A peer that shows the gap later
//! reopens it. A repair that
//! fails more than [`REPAIR_MAX_ATTEMPTS`] times is given up, remembering the
//! peers that failed it ([`RepairState::holds`]). A peer outside them showing
//! the gap, by a push or a heads round, opens it again at once, and so does
//! any progress of its chain admitted, such as a digest's topic pull brings,
//! which also forgets that it was given up. Else it stays shut for a hold
//! that doubles with each time it was given up while remembered:
//! [`REPAIR_ABANDON_HOLD`], then twice, four times that, at most
//! [`REPAIR_ABANDON_RECALL`] ([`abandon_hold`]). Past its hold, a want only the
//! peers that failed it showed opens it again for one more round of
//! requests: an honest peer that was slow -- a joiner's sessions under its
//! cold join, say -- brings the gap an interval later, not minutes later,
//! while a position nobody holds, a forged one's, costs one round per hold,
//! rising to one per [`REPAIR_ABANDON_RECALL`]. A repair given up is forgotten
//! [`REPAIR_ABANDON_RECALL`] after its hold ended without its being given up
//! again. While a chain's range stays shut, what lies far past its tip waits
//! in the pending buffer rather than for the range. One driver task per room
//! with a session fires the timeouts, sleeping until the earliest and woken
//! when an earlier one is set; it ends with the room's last session. Nothing
//! here ever closes a session.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

#[cfg(test)]
use hub_core::{
    codec::encode_canonical_body,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedObjectPush},
};
use hub_core::{
    ids::{AccountId, DeviceId, RoomId, RoomOperationId, RoomScopeId},
    limits::ROOM_SCOPED_SESSION_WANT_OPERATIONS,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{RoomScopedNotHeld, derive_room_scoped_gossip_topic},
};
use hub_store::{LANE_CHAIN_KEY_BYTES, Store, lane_chain_key};
use tokio::{
    sync::{Notify, watch},
    time::Instant,
};

use super::{
    ScopedRoomError,
    admission::ScopedLaneGap,
    gossip::GossipReaders,
    index,
    sync::{self, ScopedSyncError, WeakWriterQueue, WriterQueue},
};

/// SR-A1 (W): how many positions past its chain's stored tip an operation a
/// peer brought may lie and still wait in the pending buffer for the
/// positions below it. One farther is left to the chain's range repair,
/// which brings it in order: at 50 messages a second from 100 senders, a
/// chain moves about one position every two seconds, so 64 positions are
/// minutes of a live chain, far more than any reordering of the live path,
/// while a chain that far behind is a catch-up, which a range serves in a few
/// round trips.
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

/// SR-A1: the most operation-repair ids one session has in flight: one
/// `WantOps` frame's worth, whose answers are each bounded like a page.
const REPAIR_SESSION_OPERATION_IDS: usize = ROOM_SCOPED_SESSION_WANT_OPERATIONS;

/// SR-A1: the most repairs one room keeps, the oldest leaving first: as
/// many chains as a session tracks positions of
/// (`super::sync::SCOPED_SYNC_MAX_TRACKED_CHAINS`).
const REPAIR_MAX_REPAIRS: usize = sync::SCOPED_SYNC_MAX_TRACKED_CHAINS;

/// SR-A1: the most repairs one advertising account may have open at once: a
/// quarter of the room's, so it takes four accounts to crowd out the rest,
/// and one returning device's heads of a 500-member channel fit.
const REPAIR_OPENER_OPENS: usize = REPAIR_MAX_REPAIRS / 4;

/// M6: the most repairs the gossip backstop keeps open at once, a quarter of
/// the room's.
const REPAIR_ANNOUNCED_REPAIRS: usize = REPAIR_MAX_REPAIRS / 4;

/// SR-A1: the most peers one repair keeps to ask, in the order it asks them.
const REPAIR_MAX_CANDIDATES: usize = 4;

/// M5: the most range-repair operations the ranges one account advertised
/// may have in flight at once, on any session: two pages, half the room's.
const REPAIR_OPENER_OPERATIONS: u64 = REPAIR_SESSION_OPERATIONS;

/// SR-A1: how many of the sessions that failed a repair it remembers, the
/// oldest forgotten first.
const REPAIR_FAILED_MEMORY: usize = 8;

/// SR-A1: how many times a repair may make no progress before it is given
/// up: every candidate once, and two more.
const REPAIR_MAX_ATTEMPTS: u32 = REPAIR_MAX_CANDIDATES as u32 + 2;

/// SR-A1: how long a repair given up for the first time while remembered
/// stays shut to every want but one a peer that did not fail it showed: one
/// anti-entropy interval (`super::sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`),
/// after which the next heads round may open it again. Each further give-up
/// doubles it ([`abandon_hold`]).
const REPAIR_ABANDON_HOLD: Duration = sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL;

/// SR-A1: the longest hold of a repair given up ([`abandon_hold`]), and how
/// long past its hold one is remembered -- the peers that failed it, and how
/// often it was given up -- without being given up again: ten anti-entropy
/// intervals, so a position nobody holds -- a forged one's, say -- costs one
/// round of requests every five minutes at most rather than without end.
const REPAIR_ABANDON_RECALL: Duration = Duration::from_secs(300);

/// SR-A1: how long a repair given up for the `given_up`-th time while
/// remembered stays shut to the peers that failed it: [`REPAIR_ABANDON_HOLD`],
/// doubled for each give-up before it, at most [`REPAIR_ABANDON_RECALL`] --
/// 30, 60, 120, 240 and then 300 seconds.
pub(super) fn abandon_hold(given_up: u32) -> Duration {
    REPAIR_ABANDON_HOLD
        .saturating_mul(1 << given_up.saturating_sub(1).min(16))
        .min(REPAIR_ABANDON_RECALL)
}

/// SR-A1: a session's timeout before any of its round trips was timed.
const REPAIR_TIMEOUT_INITIAL: Duration = Duration::from_secs(2);

/// SR-A1: the least timeout a session's round trips may bring it to: past
/// the retransmission of a lost packet at a 100 ms round trip.
const REPAIR_TIMEOUT_MIN: Duration = Duration::from_millis(500);

/// SR-A1: the most a timeout, backed off or not, may reach.
const REPAIR_TIMEOUT_MAX: Duration = Duration::from_secs(30);

/// SR-A1: how many times a session's timeout doubles over its timeouts
/// without progress (PB-E: RFC 6298, section 5.5).
const REPAIR_BACKOFF_DOUBLINGS: u32 = 3;

/// PB-E: how many of its requests a session remembers, answered or not, to
/// time their answers, the oldest forgotten first: as many as the room keeps
/// repairs. One older than [`REPAIR_TIMEOUT_MAX`] is forgotten too.
const REPAIR_SESSION_OUTSTANDING: usize = REPAIR_MAX_REPAIRS;

/// PB-E: the most positions a lane gap may span and still wait for the live
/// path's reordering ([`reorder_grace`]).
const REPAIR_REORDER_POSITIONS: u64 = 2;

/// PB-E: the least a lane gap waits for reordering.
const REPAIR_REORDER_MIN: Duration = Duration::from_millis(100);

/// PB-E: the most a lane gap waits for reordering: every lost push nobody
/// announced waits this long at most before it is asked for.
const REPAIR_REORDER_MAX: Duration = Duration::from_millis(500);

/// SR-A1: how long a gap whose missing operation gossip is bringing waits
/// before it is asked for: gossip's own grace for an announcement's grafts,
/// so a range does not race a leaf's second graft.
const REPAIR_ARRIVING_GRACE: Duration = super::gossip::GOSSIP_ANNOUNCED_GRACE;

/// SR-A1: how long a repair waits before it is asked for again when the
/// session it went to could not take the request.
const REPAIR_RETRY_DELAY: Duration = Duration::from_secs(1);

/// SR-A1: the most topic pulls one room runs at once, across its sessions:
/// as many as one session ran before (`super::sync`'s
/// `SCOPED_SYNC_MAX_PULLS`).
const REPAIR_ROOM_PULLS: usize = 4;

/// SR-A1: the least time a topic pull may wait for a window it asked for to
/// end and keep its claim: a hundred round trips at 100 ms, time for a window
/// of large operations over a slow link.
const REPAIR_PULL_GRACE: Duration = Duration::from_secs(10);

/// SR-A1: how many of its session's smoothed round trips a topic pull may
/// wait for a window to end, when longer than [`REPAIR_PULL_GRACE`].
const REPAIR_PULL_ROUND_TRIPS: u32 = 8;

/// PB-E: the most a topic pull may wait for a window to end, however slow
/// its session's round trips: a stalled pull gives its claim up within it.
const REPAIR_PULL_PATIENCE_MAX: Duration = Duration::from_secs(60);

/// H1: the longest one session holds a topic pull's claim, however its
/// windows end: then the claim goes back to the room, and that session may
/// not take it again for as long while another could.
const REPAIR_PULL_CLAIM_BUDGET: Duration = Duration::from_secs(300);

/// H1: how many windows of a topic pull in a row may end with nothing new
/// stored before the pull loses its claim, whatever the peer says it sent.
const REPAIR_PULL_IDLE_WINDOWS: u8 = 4;

/// One session of a room, as its repairs know it.
type SessionKey = u64;

/// PB-E: how long a lane gap of at most [`REPAIR_REORDER_POSITIONS`]
/// positions waits for reordering before it is asked for, in the manner of
/// TCP RACK: half the smoothed round trip of the session that showed it, at
/// least [`REPAIR_REORDER_MIN`] and at most [`REPAIR_REORDER_MAX`] -- short,
/// since every lost push nobody announced waits it.
fn reorder_grace(srtt: Option<Duration>) -> Duration {
    (srtt.unwrap_or_default() / 2).clamp(REPAIR_REORDER_MIN, REPAIR_REORDER_MAX)
}

/// R8: the sessions to ask for what `announcers` announced, the first
/// announcer's sessions before the second's.
fn announcer_sessions(
    sessions: &BTreeMap<SessionKey, RepairPeer>,
    announcers: &[AccountId],
) -> Vec<SessionKey> {
    let mut seen = BTreeSet::new();
    let mut advertisers = Vec::new();
    for announcer in announcers {
        if !seen.insert(*announcer) {
            continue;
        }
        advertisers.extend(
            sessions
                .iter()
                .filter(|(_, session)| session.peer == *announcer)
                .map(|(key, _)| *key),
        );
    }
    advertisers
}

/// The accounts of `advertisers`, the peers whose sessions showed a repair.
fn advertiser_accounts(
    sessions: &BTreeMap<SessionKey, RepairPeer>,
    advertisers: &[SessionKey],
) -> BTreeSet<AccountId> {
    advertisers
        .iter()
        .filter_map(|key| sessions.get(key))
        .map(|session| session.peer)
        .collect()
}

/// L7: a random index below `count` (at least one), or `0` when the
/// operating system gives no entropy: which of equally fit sessions a repair
/// goes to is then the first, as before.
fn random_below(count: usize) -> usize {
    let mut bytes = [0_u8; 8];
    if count <= 1
        || hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut bytes).is_err()
    {
        return 0;
    }
    usize::try_from(u64::from_le_bytes(bytes) % u64::try_from(count).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// What one repair repairs: a writer-lane chain by its key, or one operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RepairKey {
    Lane([u8; LANE_CHAIN_KEY_BYTES]),
    Operation(RoomOperationId),
}

impl RepairKey {
    /// What it repairs, as the log lines name it.
    fn kind(&self) -> &'static str {
        match self {
            Self::Lane(_) => "lane",
            Self::Operation(_) => "operation",
        }
    }
}

/// An id as the log lines name it: its first four bytes in hexadecimal, as
/// `crate::latency_trace::Short` writes them, or `-` for none.
struct ShortId<'a>(Option<&'a [u8; 32]>);

impl std::fmt::Display for ShortId<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(id) => crate::latency_trace::Short(id).fmt(formatter),
            None => formatter.write_str("-"),
        }
    }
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

    /// P-RANGED-HISTORY part 1: whether `seq` lies below the floor this
    /// device holds the chain from, where no gap is ever repaired.
    fn below_floor(&self, store: &Store, seq: u64) -> Result<bool, ScopedRoomError> {
        Ok(store
            .room_scoped_lane_floor(self.lane_scope, self.device_id, self.device_generation)?
            .is_some_and(|floor| seq < floor.seq))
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

/// Where a range from `tip` up to `upto` is asked up to of a peer that showed
/// it holds the chain up to `head`: the lesser of `upto` and a head past the
/// tip (m2), so the peer is never asked past what it holds.
fn range_bound(
    tip: (u64, RoomOperationId),
    upto: (u64, RoomOperationId),
    head: Option<(u64, RoomOperationId)>,
) -> (u64, RoomOperationId) {
    match head {
        Some(head) if head > tip && head < upto => head,
        _ => upto,
    }
}

impl RepairTarget {
    /// Where the page its next request asks for ends on its chain, asked of
    /// a peer that showed it holds the chain up to `head`, and how many
    /// operations the answer may bring; `(0, 0)` for an operation.
    fn page(&self, head: Option<(u64, RoomOperationId)>) -> (u64, u64) {
        match self {
            // The answer may bring the tip itself again, so a page ends one
            // position short of a whole answer past it.
            Self::Lane {
                tip: Some(tip),
                upto,
                ..
            } => {
                let bound = range_bound(*tip, *upto, head);
                if bound.0 == tip.0 && bound > *tip {
                    return (bound.0, REPAIR_PAGE_OPERATIONS);
                }
                let bound = bound.0;
                let page_end = bound.min(tip.0.saturating_add(REPAIR_PAGE_OPERATIONS - 1));
                (page_end, page_end.saturating_sub(tip.0).saturating_add(1))
            }
            Self::Lane {
                tip: None, lowest, ..
            } => (lowest.0, REPAIR_PAGE_OPERATIONS),
            Self::Operation(_) => (0, 0),
        }
    }

    /// The operation ids its next request names, asked of a peer that showed
    /// it holds the chain up to `head`: a range's tip and its bound
    /// ([`range_bound`]).
    fn named(&self, head: Option<(u64, RoomOperationId)>) -> Vec<RoomOperationId> {
        match self {
            Self::Lane {
                tip: Some(tip),
                upto,
                ..
            } => vec![tip.1, range_bound(*tip, *upto, head).1],
            Self::Lane {
                tip: None, lowest, ..
            } => vec![lowest.1],
            Self::Operation(operation_id) => vec![*operation_id],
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

    /// Whether its declared missing endpoints were admitted. TopicPull owns
    /// full-scope completeness; a range does not prove every fork is present.
    fn is_done(&self, confirmed: &BTreeSet<RoomOperationId>) -> bool {
        matches!(self, Self::Lane { upto,lowest,.. } if confirmed.contains(&upto.1) && confirmed.contains(&lowest.1))
    }
}

/// One peer a repair may ask: its session, and the farthest position of the
/// repair's chain it showed it holds, when known.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    session: SessionKey,
    head: Option<(u64, RoomOperationId)>,
}

/// One repair.
struct Repair {
    /// At most the two declared missing endpoints, confirmed by durable
    /// admission. A higher operation on another fork proves neither.
    confirmed: BTreeSet<RoomOperationId>,
    target: RepairTarget,
    /// The topic what it wants travels on: only a session whose peer reads it
    /// is asked unless it named itself; `None` for an operation of a scope
    /// not known, which only its candidates are asked for.
    topic: Option<RoomScopeId>,
    /// Governance, asked for before content.
    governance: bool,
    /// When it opened, in the room's order.
    created: u64,
    /// The accounts whose peers showed it; a range is asked only of their
    /// sessions.
    advertisers: BTreeSet<AccountId>,
    /// G2: the account of the session actually asked, which this repair
    /// counts against [`REPAIR_OPENER_OPENS`]; `None` until one is asked.
    open_charged: Option<AccountId>,
    /// The peers to ask, in turn.
    candidates: VecDeque<Candidate>,
    /// Its requests that made no progress.
    attempts: u32,
    /// The sessions a request of it made no progress on, the oldest first.
    failed: VecDeque<SessionKey>,
    /// Not asked for before.
    not_before: Instant,
    flight: Option<Flight>,
    /// PB-A: for a range of a chain this device stores nothing of, the
    /// session last asked again at once for the position it had just
    /// answered ([`RepairState::arrived`]).
    chased: Option<SessionKey>,
    /// PB-D: opened by the gossip backstop ([`Repairs::want_announced`]) and
    /// wanted by nothing else yet. Asked once: a request of it that makes no
    /// progress drops it, holding nothing back and backing no session off,
    /// so it never shuts out the ranges and heads rounds that bring the same
    /// operation. Another want of it makes it an ordinary repair.
    announced: bool,
}

impl Repair {
    /// Adds `session` as a peer to ask, after those known, or raises the head
    /// it showed.
    fn add_candidate(&mut self, session: SessionKey, head: Option<(u64, RoomOperationId)>) {
        if let Some(candidate) = self
            .candidates
            .iter_mut()
            .find(|candidate| candidate.session == session)
        {
            if head.is_some_and(|head| candidate.head.is_none_or(|known| head > known)) {
                candidate.head = head;
            }
            return;
        }
        if self.candidates.len() < REPAIR_MAX_CANDIDATES {
            self.candidates.push_back(Candidate { session, head });
        }
    }

    /// The head `session` showed of the repair's chain, if it is a candidate
    /// that showed one.
    fn head_of(&self, session: SessionKey) -> Option<(u64, RoomOperationId)> {
        self.candidates
            .iter()
            .find(|candidate| candidate.session == session)
            .and_then(|candidate| candidate.head)
    }

    /// Its request on `session` made progress: that session is asked first
    /// from now on, and no longer counts as failed.
    fn prefer(&mut self, session: SessionKey) {
        self.failed.retain(|failed| *failed != session);
        if let Some(position) = self
            .candidates
            .iter()
            .position(|candidate| candidate.session == session)
            && let Some(candidate) = self.candidates.remove(position)
        {
            self.candidates.push_front(candidate);
        }
    }

    /// Its request on `session` made no progress: that session is asked last
    /// from now on, and only once no other is left.
    fn fail(&mut self, session: SessionKey) {
        self.attempts += 1;
        self.failed.retain(|failed| *failed != session);
        self.failed.push_back(session);
        while self.failed.len() > REPAIR_FAILED_MEMORY {
            self.failed.pop_front();
        }
        if let Some(position) = self
            .candidates
            .iter()
            .position(|candidate| candidate.session == session)
            && let Some(candidate) = self.candidates.remove(position)
        {
            self.candidates.push_back(candidate);
        }
    }
}

/// One repair's request in flight.
struct Flight {
    /// Equal-sequence alternatives consume a real operation page, not one
    /// numeric sequence step. Partial OpsPush batches do not end that page.
    same_sequence: bool,
    landed_records: u64,
    session: SessionKey,
    deadline: Instant,
    /// The operation ids it named.
    named: Vec<RoomOperationId>,
    /// Where the page it asked for ends on the chain; `0` for an operation.
    page_end: u64,
    /// The range-repair operations it may bring.
    operations: u64,
    /// Whether it is an operation repair's, counted against
    /// [`REPAIR_SESSION_OPERATION_IDS`].
    by_id: bool,
    /// G2: the account of the session actually asked, whose
    /// [`OpenerUsage::operations`] these `operations` count against; `None`
    /// for an operation repair.
    opener: Option<AccountId>,
    /// Something it asked for landed.
    progressed: bool,
}

/// PB-E: one request a session's peer was sent and has not answered.
#[derive(Clone, Copy, Debug)]
struct Outstanding {
    sent_at: Instant,
    /// For a range, the positions of its chain an answer brings: past the
    /// first, up to the second.
    span: (u64, u64),
    /// It was asked of the session again before an answer, which then times
    /// nothing (Karn's rule).
    repeated: bool,
}

/// One account's open repairs and range-repair operations in flight, on any
/// of its sessions (M5/G2): the budget follows the account, and only the
/// session actually asked charges it.
#[derive(Default)]
struct OpenerUsage {
    /// The open repairs actually asked of its sessions.
    opened: usize,
    /// The range-repair operations in flight on the sessions actually asked.
    operations: u64,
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
    /// The operation-repair ids in flight on it.
    ids: usize,
    /// Its smoothed round trip, once sampled, and its variation.
    srtt: Option<Duration>,
    rttvar: Duration,
    /// PB-E: how many times its timeout doubled since its last sample.
    backoff: u32,
    /// PB-E: its requests not yet answered, by what they ask for, and by
    /// when each was sent, the oldest first.
    outstanding: BTreeMap<RepairKey, Outstanding>,
    outstanding_order: VecDeque<(Instant, RepairKey)>,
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

    /// Whether it has room for one more request: `operations` more
    /// range-repair operations, or, for an operation repair (`None`), one
    /// more id.
    fn fits(&self, operations: Option<u64>) -> bool {
        match operations {
            Some(operations) => {
                self.operations.saturating_add(operations) <= REPAIR_SESSION_OPERATIONS
            }
            None => self.ids < REPAIR_SESSION_OPERATION_IDS,
        }
    }

    /// How long a request of its may make no progress: its smoothed round
    /// trip plus four times the variation -- [`REPAIR_TIMEOUT_INITIAL`]
    /// before any was timed -- doubled for each of its timeouts without
    /// progress since, at most [`REPAIR_BACKOFF_DOUBLINGS`] times.
    fn timeout(&self) -> Duration {
        self.srtt
            .map_or(REPAIR_TIMEOUT_INITIAL, |srtt| {
                srtt.saturating_add(self.rttvar.saturating_mul(4))
            })
            .clamp(REPAIR_TIMEOUT_MIN, REPAIR_TIMEOUT_MAX)
            .saturating_mul(1 << self.backoff)
            .min(REPAIR_TIMEOUT_MAX)
    }

    /// Takes one round trip, `rtt`, into its estimate (RFC 6298), which
    /// ends its backoff.
    fn sample(&mut self, rtt: Duration) {
        self.backoff = 0;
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

    /// Forgets the requests sent [`REPAIR_TIMEOUT_MAX`] or longer before
    /// `now`: an answer that late times nothing.
    fn forget_outstanding(&mut self, now: Instant) {
        while let Some((sent_at, oldest)) = self.outstanding_order.front().copied()
            && now.saturating_duration_since(sent_at) >= REPAIR_TIMEOUT_MAX
        {
            self.outstanding_order.pop_front();
            self.forget(sent_at, &oldest);
        }
    }

    /// Forgets the request for `key` sent at `sent_at`, if still outstanding.
    fn forget(&mut self, sent_at: Instant, key: &RepairKey) {
        if self
            .outstanding
            .get(key)
            .is_some_and(|outstanding| outstanding.sent_at == sent_at)
        {
            self.outstanding.remove(key);
        }
    }

    /// Notes a request for `key` sent now, whose answer brings its chain's
    /// positions in `span`; one asked again before an answer times nothing.
    fn asked(&mut self, key: RepairKey, span: (u64, u64), now: Instant) {
        self.forget_outstanding(now);
        if let Some(outstanding) = self.outstanding.get_mut(&key) {
            outstanding.repeated = true;
            outstanding.span = (
                outstanding.span.0.min(span.0),
                outstanding.span.1.max(span.1),
            );
            return;
        }
        self.outstanding.insert(
            key,
            Outstanding {
                sent_at: now,
                span,
                repeated: false,
            },
        );
        self.outstanding_order.push_back((now, key));
        // The order keeps answered requests too, until they age or crowd
        // out: its own length is the bound.
        while self.outstanding_order.len() > REPAIR_SESSION_OUTSTANDING
            && let Some((sent_at, oldest)) = self.outstanding_order.pop_front()
        {
            self.forget(sent_at, &oldest);
        }
    }

    /// Takes its request for `key` that position `seq` of a range's chain
    /// (`None` for an operation), just admitted, answers out of those
    /// outstanding: `None` for no such request, else the round trip it
    /// times, if any. A live push from the same peer lying within a range's
    /// span counts as the range's answer too, which reads the round trip
    /// short; the timeout's floor, [`REPAIR_TIMEOUT_MIN`], and the pulls'
    /// [`REPAIR_PULL_PATIENCE_MAX`] bound the harm.
    fn answer(
        &mut self,
        key: &RepairKey,
        seq: Option<u64>,
        now: Instant,
    ) -> Option<Option<Duration>> {
        self.forget_outstanding(now);
        let outstanding = *self.outstanding.get(key)?;
        if seq.is_some_and(|seq| seq <= outstanding.span.0 || seq > outstanding.span.1) {
            return None;
        }
        self.outstanding.remove(key);
        Some((!outstanding.repeated).then(|| now.saturating_duration_since(outstanding.sent_at)))
    }
}

/// One repair given up: when last, the peers whose sessions the requests of
/// its last round made no progress on, how many times it was given up while
/// remembered, how many wants its hold has kept shut since, and whether a
/// want opened it again past that hold.
struct Abandoned {
    since: Instant,
    failed: BTreeSet<AccountId>,
    given_up: u32,
    refused: u32,
    reopened: bool,
}

impl Abandoned {
    /// How long it stays shut to the peers that failed it ([`abandon_hold`]).
    fn hold(&self) -> Duration {
        abandon_hold(self.given_up)
    }

    /// Whether its hold still runs at `now`.
    fn holding(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) < self.hold()
    }

    /// Whether it is forgotten at `now`: [`REPAIR_ABANDON_RECALL`] passed
    /// since its hold ended, and it was not given up again meanwhile.
    fn forgotten(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= self.hold() + REPAIR_ABANDON_RECALL
    }
}

/// One topic pull's claim: the session pulling, how many of its windows are
/// asked for and not ended, and when one was last asked for with none
/// outstanding, or last ended.
#[derive(Clone, Copy, Debug)]
struct PullHold {
    session: SessionKey,
    asked: u32,
    last: Instant,
    /// H1: when the session took the claim ([`REPAIR_PULL_CLAIM_BUDGET`]).
    granted: Instant,
    /// H1: the windows in a row that ended with nothing new stored.
    idle: u8,
}

impl PullHold {
    /// Whether it lost its claim at `now`: a window it asked for did not end
    /// within [`REPAIR_PULL_GRACE`], or [`REPAIR_PULL_ROUND_TRIPS`] of its
    /// session's smoothed round trips when longer, and at most
    /// [`REPAIR_PULL_PATIENCE_MAX`].
    fn is_stale(&self, now: Instant, sessions: &BTreeMap<SessionKey, RepairPeer>) -> bool {
        let srtt = sessions
            .get(&self.session)
            .and_then(|session| session.srtt)
            .unwrap_or(Duration::ZERO);
        let patience = REPAIR_PULL_GRACE
            .max(srtt.saturating_mul(REPAIR_PULL_ROUND_TRIPS))
            .min(REPAIR_PULL_PATIENCE_MAX);
        (self.asked > 0 && now.saturating_duration_since(self.last) >= patience)
            || now.saturating_duration_since(self.granted) >= REPAIR_PULL_CLAIM_BUDGET
    }
}

/// Test-only (SR-A1): what one room's repairs did, for the G2 harness and
/// the repair tests.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RepairStats {
    /// Repairs opened.
    pub(super) opened: u64,
    /// Repairs given up after too many requests made no progress.
    pub(super) given_up: u64,
    /// `WantOps` frames the repairs sent.
    pub(super) requests: u64,
    /// Requests sent again after one made no progress within its timeout.
    pub(super) timeouts: u64,
    /// Operations admission left to their chain's range for lying too far
    /// past its tip.
    pub(super) live_dropped: u64,
    /// The most range-repair operations in flight at once.
    pub(super) in_flight_peak: u64,
    /// The most topic pulls running at once.
    pub(super) pulls_peak: usize,
    /// Operations, and their encoded bytes with their channel objects, that
    /// answers to `WantOps` and topic pulls brought.
    pub(super) pulled_operations: u64,
    pub(super) pulled_bytes: u64,
    /// The encoded bytes of the frames the room's sessions read: those
    /// carrying operations or channel objects (`OpsPush`, `GossipPush`,
    /// `Objects`), and every other.
    pub(super) carrying_frame_bytes: u64,
    pub(super) other_frame_bytes: u64,
}

/// What a session asking to pull a topic is told ([`RepairSession::claim_pull`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PullClaim {
    /// The session pulls it.
    Granted,
    /// Another session of the room pulls it.
    Elsewhere,
    /// S6: another session wants it, and this one lost the claim recently.
    Barred,
    /// The room runs its most pulls; it waits for one to end.
    Full,
}

/// One room's repairs, sessions and topic pulls.
#[derive(Default)]
struct RepairState {
    #[cfg(feature = "scale-lab")]
    lab_reported: std::cell::RefCell<BTreeSet<(SessionKey, RoomOperationId)>>,
    /// The room, which its log lines name; `None` for a state a unit test
    /// builds alone.
    room_id: Option<RoomId>,
    sessions: BTreeMap<SessionKey, RepairPeer>,
    /// The open-repair and range-operation budgets of each opener account
    /// (M5), kept while it has either.
    openers: BTreeMap<AccountId, OpenerUsage>,
    /// The announced repairs now open, so the backstop's cap costs no scan.
    announced_repairs: usize,
    next_session: SessionKey,
    repairs: BTreeMap<RepairKey, Repair>,
    /// Every repair by when it opened, the oldest first.
    order: BTreeMap<u64, RepairKey>,
    /// The repairs not in flight, governance first, then the oldest first:
    /// the queue [`Self::dispatch`] reads.
    waiting: BTreeSet<(bool, u64)>,
    /// The repair each operation id names -- a range's bound, the position a
    /// request of it names, an operation -- so a want of it joins that one.
    named: HashMap<RoomOperationId, RepairKey>,
    /// The repairs given up and not forgotten yet ([`Abandoned::forgotten`]),
    /// and when each was last, the oldest first ([`Self::holds`]).
    abandoned: BTreeMap<RepairKey, Abandoned>,
    abandoned_order: VecDeque<(Instant, RepairKey)>,
    next_created: u64,
    /// The range-repair operations in flight.
    operations: u64,
    /// The topics pulled, each by one session.
    pulls: BTreeMap<RoomScopeId, PullHold>,
    /// H1: each topic whose claim its session lost without ending the pull
    /// (stale, out of budget or idle), with that session and when: it may not
    /// claim the topic again within [`REPAIR_PULL_CLAIM_BUDGET`].
    pull_losers: BTreeMap<RoomScopeId, (SessionKey, Instant)>,
    /// S6: the sessions waiting to pull each topic. A loser is barred only
    /// while another of them really wants it.
    pull_wants: BTreeMap<RoomScopeId, BTreeSet<SessionKey>>,
    /// ADR 0062 R6: operations this device refused for good (a removed
    /// device's), the newest [`MAX_REMEMBERED_REFUSALS`], never wanted again.
    refused: VecDeque<RoomOperationId>,
    refused_ids: BTreeSet<RoomOperationId>,
    /// A claim of `pulls` was given back since the state was last changed:
    /// the room's sessions must hear of it.
    returned: bool,
    /// Webxdc S6r2: the app room topics opened lately, each with its serial,
    /// the newest [`MAX_LANE_REQUESTS`]: every session of the room asks its
    /// peer for their lanes ([`RepairSession::lane_requests_after`]).
    lane_requests: VecDeque<(u64, RoomScopeId)>,
    lane_request_serial: u64,
    /// A driver task runs.
    driver: bool,
    /// The deadline the driver sleeps until, as it last looked.
    armed: Option<Instant>,
    /// An earlier deadline was set since: the driver must wake.
    wake: bool,
    #[cfg(test)]
    stats: RepairStats,
}

/// Where a repair queues in [`RepairState::waiting`]: governance first.
fn queue_place(repair: &Repair) -> (bool, u64) {
    (!repair.governance, repair.created)
}

impl RepairState {
    /// The room, as the log lines name it.
    fn room_label(&self) -> ShortId<'_> {
        ShortId(self.room_id.as_ref().map(RoomId::as_bytes))
    }

    /// Notes a deadline at `at`, waking the driver when it sleeps longer.
    fn arm(&mut self, at: Instant) {
        if self.armed.is_none_or(|armed| at < armed) {
            self.armed = Some(at);
            self.wake = true;
        }
    }

    /// Whether a want of `key` that the sessions `advertisers` showed stays
    /// shut at `now`: `key` was given up and is not forgotten, its hold
    /// ([`abandon_hold`]) still runs, and no advertiser's peer is outside
    /// those that failed it.
    fn holds(&self, key: &RepairKey, now: Instant, advertisers: &[SessionKey]) -> bool {
        let Some(abandoned) = self.abandoned.get(key) else {
            return false;
        };
        if abandoned.forgotten(now) {
            return false;
        }
        let heard_anew = self.heard_anew(abandoned, advertisers);
        let held = !heard_anew && abandoned.holding(now);
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::sync_trace_enabled() {
            let context = self
                .sessions
                .values()
                .find_map(|session| session.queue.upgrade()?.trace_context());
            super::sync_trace::state(
                context.map(|context| context.room),
                None,
                "repair_hold_decision",
                &(
                    key,
                    now.saturating_duration_since(abandoned.since).as_millis(),
                    &abandoned.failed,
                    advertisers,
                    heard_anew,
                    held,
                ),
            );
        }
        held
    }

    /// Whether one of `advertisers` is a session whose peer did not fail
    /// `abandoned`.
    fn heard_anew(&self, abandoned: &Abandoned, advertisers: &[SessionKey]) -> bool {
        advertisers.iter().any(|advertiser| {
            self.sessions
                .get(advertiser)
                .is_some_and(|session| !abandoned.failed.contains(&session.peer))
        })
    }

    /// Whether a want of `key` that `advertisers` showed stays shut
    /// ([`Self::holds`]). One that does not opens it again, remembering it
    /// was given up, so a further give-up holds it for longer
    /// ([`abandon_hold`]); one forgotten is dropped. Forgets, oldest first,
    /// what [`Abandoned::forgotten`] says is.
    fn held_back(&mut self, key: &RepairKey, now: Instant, advertisers: &[SessionKey]) -> bool {
        while let Some((since, oldest)) = self.abandoned_order.front().copied() {
            match self.abandoned.get(&oldest) {
                Some(abandoned) if abandoned.since == since => {
                    if !abandoned.forgotten(now) {
                        break;
                    }
                    self.abandoned.remove(&oldest);
                }
                // Given up again since, or opened by progress.
                _ => {}
            }
            self.abandoned_order.pop_front();
        }
        if self.holds(key, now, advertisers) {
            if let Some(abandoned) = self.abandoned.get_mut(key) {
                abandoned.refused = abandoned.refused.saturating_add(1);
            }
            return true;
        }
        let Some(abandoned) = self.abandoned.get(key) else {
            return false;
        };
        if abandoned.forgotten(now) {
            self.abandoned.remove(key);
            return false;
        }
        if !abandoned.reopened {
            let why = if self.heard_anew(abandoned, advertisers) {
                "advertised_anew"
            } else {
                "hold_ended"
            };
            // Joiner visibility (2026-10-13): how long a hold kept a gap shut
            // and how many wants it refused, which nothing told before.
            tracing::info!(
                room = %self.room_label(),
                kind = key.kind(),
                why,
                given_up = abandoned.given_up,
                held_ms = now.saturating_duration_since(abandoned.since).as_millis(),
                refused = abandoned.refused,
                "scoped repair: a repair given up opens again"
            );
        }
        if let Some(abandoned) = self.abandoned.get_mut(key) {
            abandoned.reopened = true;
            abandoned.refused = 0;
        }
        false
    }

    /// Forgets that `key` was given up, since its gap moved: `why` names the
    /// progress, logged with how long its hold lasted and how many wants it
    /// kept shut.
    fn lift(&mut self, key: &RepairKey, now: Instant, why: &'static str) {
        if let Some(abandoned) = self.abandoned.remove(key) {
            tracing::info!(
                room = %self.room_label(),
                kind = key.kind(),
                why,
                given_up = abandoned.given_up,
                held_ms = now.saturating_duration_since(abandoned.since).as_millis(),
                refused = abandoned.refused,
                "scoped repair: a repair given up is forgotten, its gap moved"
            );
        }
    }

    /// The sessions whose peer is `origin`.
    fn sessions_of(&self, origin: Option<AccountId>) -> Vec<SessionKey> {
        self.sessions
            .iter()
            .filter(|(_, session)| origin == Some(session.peer))
            .map(|(key, _)| *key)
            .collect()
    }

    /// The accounts of `advertisers`, the peers whose sessions showed a
    /// repair.
    fn accounts_of(&self, advertisers: &[SessionKey]) -> BTreeSet<AccountId> {
        advertiser_accounts(&self.sessions, advertisers)
    }

    /// The tip the open range of `chain` knows, if it knows one.
    fn lane_tip(&self, chain: &[u8; LANE_CHAIN_KEY_BYTES]) -> Option<(u64, RoomOperationId)> {
        match self.repairs.get(&RepairKey::Lane(*chain))?.target {
            RepairTarget::Lane { tip, .. } => tip,
            RepairTarget::Operation(_) => None,
        }
    }

    /// Whether a repair advertised by `advertisers` finds room: at least one
    /// account has not opened its most (G2). An empty set is a local want and
    /// has no account to charge.
    fn may_open(&self, advertisers: &BTreeSet<AccountId>) -> bool {
        advertisers.is_empty()
            || advertisers.iter().any(|advertiser| {
                self.openers
                    .get(advertiser)
                    .is_none_or(|usage| usage.opened < REPAIR_OPENER_OPENS)
            })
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
        if repair.announced {
            self.announced_repairs += 1;
        }
        self.order.insert(repair.created, key);
        self.waiting.insert(queue_place(&repair));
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
        self.waiting.remove(&queue_place(&repair));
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
        if let Some(advertiser) = repair.open_charged {
            let unused = if let Some(usage) = self.openers.get_mut(&advertiser) {
                usage.opened = usage.opened.saturating_sub(1);
                usage.opened == 0 && usage.operations == 0
            } else {
                false
            };
            if unused {
                self.openers.remove(&advertiser);
            }
        }
        if repair.announced {
            self.announced_repairs = self.announced_repairs.saturating_sub(1);
        }
        Some(repair)
    }

    /// Gives `key`'s repair up, holding it back from opening again with the
    /// peers that failed it ([`Self::holds`]).
    fn abandon(&mut self, key: RepairKey, now: Instant) {
        let Some(repair) = self.remove(&key) else {
            return;
        };
        let failed: BTreeSet<AccountId> = repair
            .failed
            .iter()
            .filter_map(|session| self.sessions.get(session))
            .map(|session| session.peer)
            .collect();
        // Given up again while remembered: its next hold doubles.
        let given_up = self
            .abandoned
            .get(&key)
            .filter(|abandoned| !abandoned.forgotten(now))
            .map_or(1, |abandoned| abandoned.given_up.saturating_add(1));
        // Joiner visibility (2026-10-13): a repair given up holds its gap shut
        // against the peers that failed it (`Self::holds`), which nothing at
        // info level told before.
        tracing::info!(
            room = %self.room_label(),
            kind = key.kind(),
            topic = %ShortId(repair.topic.as_ref().map(RoomScopeId::as_bytes)),
            attempts = repair.attempts,
            given_up,
            hold_ms = abandon_hold(given_up).as_millis(),
            failed_peers = failed.len(),
            sessions = self.sessions.len(),
            "scoped repair: giving a repair up, no peer brought it"
        );
        self.abandoned.insert(
            key,
            Abandoned {
                since: now,
                failed,
                given_up,
                refused: 0,
                reopened: false,
            },
        );
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::sync_trace_enabled() {
            let context = self
                .sessions
                .values()
                .find_map(|session| session.queue.upgrade()?.trace_context());
            super::sync_trace::state(
                context.map(|context| context.room),
                None,
                "repair_abandoned",
                &(
                    key,
                    self.abandoned.get(&key).map(|abandoned| &abandoned.failed),
                ),
            );
        }
        self.abandoned_order.push_back((now, key));
        while self.abandoned_order.len() > REPAIR_MAX_REPAIRS
            && let Some((since, oldest)) = self.abandoned_order.pop_front()
        {
            if self.abandoned.get(&oldest).map(|abandoned| abandoned.since) == Some(since) {
                self.abandoned.remove(&oldest);
            }
        }
        #[cfg(test)]
        {
            self.stats.given_up += 1;
        }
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

    /// Takes `flight`, just ended, out of the counts.
    fn unfly(&mut self, flight: &Flight) {
        self.operations = self.operations.saturating_sub(flight.operations);
        if let Some(opener) = flight.opener {
            let unused = if let Some(usage) = self.openers.get_mut(&opener) {
                usage.operations = usage.operations.saturating_sub(flight.operations);
                usage.opened == 0 && usage.operations == 0
            } else {
                false
            };
            if unused {
                self.openers.remove(&opener);
            }
        }
        if let Some(session) = self.sessions.get_mut(&flight.session) {
            session.operations = session.operations.saturating_sub(flight.operations);
            if flight.by_id {
                session.ids = session.ids.saturating_sub(1);
            }
        }
    }

    /// Ends `key`'s flight, `progressed` or not, forgets the names only it
    /// kept, and queues the repair again.
    fn ground(&mut self, key: RepairKey) -> Option<Flight> {
        let repair = self.repairs.get_mut(&key)?;
        let flight = repair.flight.take()?;
        let names = repair.target.names();
        let place = queue_place(repair);
        for operation_id in &flight.named {
            if !names.contains(operation_id) && self.named.get(operation_id) == Some(&key) {
                self.named.remove(operation_id);
            }
        }
        self.waiting.insert(place);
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
        }
    }

    /// R6: the asked session answered with operations this device already
    /// holds: the page lands, so its flight does not wait for a timeout, but
    /// nothing changed and its attempts stay.
    fn land_held(&mut self, key: RepairKey) {
        if let Some(flight) = self.ground(key)
            && let Some(repair) = self.repairs.get_mut(&key)
        {
            repair.prefer(flight.session);
        }
    }

    /// PB-E: times the round trips `positions`, just admitted, arriving from
    /// `origin`, answer: the first admission answering a request of a
    /// session whose peer is `origin` samples its round trip, however late
    /// ([`RepairPeer::answer`]), unless two such sessions wait for it.
    fn sample_answers(
        &mut self,
        now: Instant,
        positions: &[(Option<[u8; LANE_CHAIN_KEY_BYTES]>, u64, RoomOperationId)],
        origin: Option<AccountId>,
    ) {
        let sessions = self.sessions_of(origin);
        if sessions.is_empty() {
            return;
        }
        for (chain, seq, operation_id) in positions {
            let lane = chain.map(|chain| (RepairKey::Lane(chain), Some(*seq)));
            let keys = std::iter::once((RepairKey::Operation(*operation_id), None)).chain(lane);
            for (key, seq) in keys {
                let answered: Vec<(SessionKey, Option<Duration>)> = sessions
                    .iter()
                    .filter_map(|session| {
                        let rtt = self.sessions.get_mut(session)?.answer(&key, seq, now)?;
                        Some((*session, rtt))
                    })
                    .collect();
                if let &[(session, Some(rtt))] = answered.as_slice()
                    && let Some(peer) = self.sessions.get_mut(&session)
                {
                    peer.sample(rtt);
                }
            }
        }
    }

    /// Wants the positions of `chain` up to `upto`: opens its range repair,
    /// or widens the one open, from `tip`, this device's stored tip when
    /// read, with `lowest` the least position known missing, and asks
    /// `advertisers` first -- peers that showed they hold the chain up to
    /// `upto` -- not before `not_before`. A repair given up lately stays shut
    /// unless an advertiser lifts its hold ([`Self::held_back`]), and one an
    /// advertiser has no room to open is not opened. Only the advertising
    /// accounts' sessions are ever asked.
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
        let accounts = self.accounts_of(advertisers);
        let Some(repair) = self.repairs.get_mut(&key) else {
            if tip.is_some_and(|tip| tip.1 == upto.1 && tip.1 == lowest.1)
                || self.held_back(&key, now, advertisers)
                || !self.may_open(&accounts)
            {
                return;
            }
            let created = self.next_created;
            self.next_created += 1;
            let mut repair = Repair {
                confirmed: tip
                    .into_iter()
                    .map(|tip| tip.1)
                    .filter(|id| *id == upto.1 || *id == lowest.1)
                    .collect(),
                target: RepairTarget::Lane { tip, upto, lowest },
                topic,
                governance: false,
                created,
                advertisers: accounts,
                open_charged: None,
                candidates: VecDeque::new(),
                attempts: 0,
                failed: VecDeque::new(),
                not_before,
                flight: None,
                chased: None,
                announced: false,
            };
            for advertiser in advertisers {
                repair.add_candidate(*advertiser, Some(upto));
            }
            self.insert(key, repair, now);
            return;
        };
        for advertiser in advertisers {
            repair.add_candidate(*advertiser, Some(upto));
        }
        let fresh: Vec<AccountId> = accounts.difference(&repair.advertisers).copied().collect();
        repair.advertisers.extend(fresh.iter().copied());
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
                && known_tip.is_none_or(|known| tip > known)
            {
                *known_tip = Some(tip);
            }
            if upto > *known_upto {
                renames.push((known_upto.1, upto.1));
                *known_upto = upto;
            }
            if lowest < *known_lowest {
                renames.push((known_lowest.1, lowest.1));
                *known_lowest = lowest;
            }
        }
        let names = repair.target.names();
        repair.confirmed.retain(|id| names.contains(id));
        if let Some(tip) = tip.filter(|tip| names.contains(&tip.1)) {
            repair.confirmed.insert(tip.1);
        }
        let done = repair.target.is_done(&repair.confirmed);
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
    /// `not_before`, unless it was given up lately and no advertiser lifts
    /// its hold ([`Self::held_back`]), or the first advertiser's session has
    /// no room to open it.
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
        if self.refused_ids.contains(&operation_id) {
            return;
        }
        let accounts = self.accounts_of(advertisers);
        if let Some(key) = self.named.get(&operation_id).copied()
            && let Some(repair) = self.repairs.get_mut(&key)
        {
            for advertiser in advertisers {
                repair.add_candidate(*advertiser, None);
            }
            let fresh: Vec<AccountId> = accounts.difference(&repair.advertisers).copied().collect();
            repair.advertisers.extend(fresh.iter().copied());
            repair.not_before = repair.not_before.min(not_before);
            if repair.announced {
                repair.announced = false;
                self.announced_repairs = self.announced_repairs.saturating_sub(1);
            }
            return;
        }
        let key = RepairKey::Operation(operation_id);
        if self.held_back(&key, now, advertisers) || !self.may_open(&accounts) {
            return;
        }
        let created = self.next_created;
        self.next_created += 1;
        let mut repair = Repair {
            confirmed: BTreeSet::new(),
            target: RepairTarget::Operation(operation_id),
            topic,
            governance,
            created,
            advertisers: accounts,
            open_charged: None,
            candidates: VecDeque::new(),
            attempts: 0,
            failed: VecDeque::new(),
            not_before,
            flight: None,
            chased: None,
            announced: false,
        };
        for advertiser in advertisers {
            repair.add_candidate(*advertiser, None);
        }
        self.insert(key, repair, now);
    }

    /// PB-D: the gossip backstop's want of `operation_id`, of `topic`,
    /// announced by `announcers`, whose sessions are `advertisers`. It only
    /// adds them as candidates to a repair already naming it; otherwise it
    /// opens a repair asked once ([`Repair::announced`]), unless the
    /// operation's hold stands, or the room's repairs are full, since opening
    /// one then would give up another. It counts against no session's
    /// openings. M6: announcements are unsigned, so it opens one only when two
    /// peers announced it, and at most [`REPAIR_ANNOUNCED_REPAIRS`] are open.
    #[allow(clippy::too_many_arguments)]
    fn want_announced(
        &mut self,
        now: Instant,
        operation_id: RoomOperationId,
        topic: RoomScopeId,
        governance: bool,
        announcers: &[AccountId],
        advertisers: &[SessionKey],
    ) {
        if let Some(key) = self.named.get(&operation_id).copied()
            && let Some(repair) = self.repairs.get_mut(&key)
        {
            for advertiser in advertisers {
                repair.add_candidate(*advertiser, None);
            }
            return;
        }
        let key = RepairKey::Operation(operation_id);
        let distinct: BTreeSet<&AccountId> = announcers.iter().collect();
        // F3: two distinct reader ACCOUNTS need a second announcer, unless
        // one of the announcing accounts has no session left to ask. One
        // reader account -- however many devices it has -- makes one
        // announcer enough.
        let readers: BTreeSet<AccountId> = self
            .sessions
            .values()
            .filter(|session| session.reads(Some(topic)))
            .map(|session| session.peer)
            .collect();
        let live_announcers: BTreeSet<AccountId> = advertisers
            .iter()
            .filter_map(|key| self.sessions.get(key))
            .filter(|session| session.reads(Some(topic)))
            .map(|session| session.peer)
            .collect();
        // G5: every session of the only announcer ended, so one announcer is
        // enough even with two or more reader accounts.
        let announcer_gone = !announcers.is_empty() && live_announcers.is_empty();
        let required = if readers.len() >= 2
            && !announcer_gone
            && !(distinct.len() >= 2 && live_announcers.len() < 2)
        {
            2
        } else {
            1
        };
        if distinct.len() < required
            || self.holds(&key, now, advertisers)
            || self.repairs.len() >= REPAIR_MAX_REPAIRS
            || self.announced_repairs >= REPAIR_ANNOUNCED_REPAIRS
        {
            return;
        }
        let created = self.next_created;
        self.next_created += 1;
        let mut repair = Repair {
            confirmed: BTreeSet::new(),
            target: RepairTarget::Operation(operation_id),
            topic: Some(topic),
            governance,
            created,
            advertisers: BTreeSet::new(),
            open_charged: None,
            candidates: VecDeque::new(),
            attempts: 0,
            failed: VecDeque::new(),
            not_before: now,
            flight: None,
            chased: None,
            announced: true,
        };
        for advertiser in advertisers {
            repair.add_candidate(*advertiser, None);
        }
        self.insert(key, repair, now);
    }

    /// `positions`, each an admitted operation's chain (for a writer-lane
    /// one), position and id, landed here, arriving from `origin`: the
    /// operation repairs of them close, and the ranges of their chains move
    /// on -- closing once stored whole, asking for their next page once the
    /// page in flight landed. A chain's progress, or an operation, lifts the
    /// hold of what was given up of it.
    fn admitted(
        &mut self,
        now: Instant,
        positions: &[(Option<[u8; LANE_CHAIN_KEY_BYTES]>, u64, RoomOperationId)],
        origin: Option<AccountId>,
    ) {
        #[cfg(feature = "scale-lab")]
        self.lab_note_admitted_answers(now, positions, origin);
        self.sample_answers(now, positions, origin);
        let mut closed = Vec::new();
        let mut moved = BTreeSet::new();
        for (chain, seq, operation_id) in positions {
            if !self.abandoned.is_empty() {
                self.lift(&RepairKey::Operation(*operation_id), now, "admitted");
                if let Some(chain) = chain {
                    self.lift(&RepairKey::Lane(*chain), now, "progressed");
                }
            }
            if let Some(key @ RepairKey::Operation(_)) = self.named.get(operation_id).copied() {
                closed.push(key);
            }
            let Some(chain) = chain else {
                continue;
            };
            let key = RepairKey::Lane(*chain);
            if let Some(repair) = self.repairs.get_mut(&key) {
                if repair.target.names().contains(operation_id)
                    && repair.confirmed.insert(*operation_id)
                {
                    moved.insert(key);
                }
                if let RepairTarget::Lane { tip, .. } = &mut repair.target
                    && tip.is_none_or(|tip| (*seq, *operation_id) > tip)
                {
                    *tip = Some((*seq, *operation_id));
                    moved.insert(key);
                }
                if let Some(flight) = repair.flight.as_mut().filter(|flight| flight.same_sequence) {
                    flight.landed_records = flight.landed_records.saturating_add(1);
                    flight.progressed = true;
                    moved.insert(key);
                }
            }
        }
        if closed.is_empty() && moved.is_empty() {
            return;
        }
        for key in closed {
            self.remove(&key);
        }
        for key in moved {
            let Some(repair) = self.repairs.get_mut(&key) else {
                continue;
            };
            if repair.target.is_done(&repair.confirmed) {
                self.remove(&key);
                continue;
            }
            let RepairTarget::Lane { tip: Some(tip), .. } = repair.target else {
                continue;
            };
            let landed = repair.flight.as_mut().is_some_and(|flight| {
                flight.progressed = true;
                if flight.same_sequence {
                    flight.landed_records >= flight.operations
                } else {
                    tip.0 >= flight.page_end
                }
            });
            if landed {
                self.land(key);
            }
        }
        self.dispatch(now);
    }

    /// `held`, operations that arrived over `session`, are held here now,
    /// stored or pending, of which `stored` are the ones this arrival
    /// stored or left pending itself: the operation repairs of `held` close,
    /// and a range of a chain this device stores nothing of, whose request
    /// on `session` named one of `stored`, asks for the next position down.
    /// PB-A: or, with none lower known missing, for the same position once
    /// more of the same session, whose peer then answers from the chain's
    /// start; asked yet again at once, it would bring the same again with no
    /// time passing -- what it brings waits on something no position names,
    /// an author's authority say -- so that request waits for its deadline.
    /// M4: only an arrival over the session asked that changed what this
    /// device holds lands a range's page and resets its attempts: another
    /// session's copy, or the asked session's repeat of what is held
    /// already, moves nothing. R6: the asked session answering with the
    /// page's operations all held already still lands the page -- no timeout
    /// is spent waiting for what it already has -- but resets no attempts.
    fn arrived(
        &mut self,
        now: Instant,
        session: SessionKey,
        held: &[RoomOperationId],
        stored: &[RoomOperationId],
    ) {
        let mut changed = false;
        for operation_id in held {
            let Some(key) = self.named.get(operation_id).copied() else {
                continue;
            };
            match key {
                RepairKey::Operation(wanted) if wanted == *operation_id => {
                    // The scale lab's repair counter: the operation the ask
                    // wanted arrived, by its answer or any other path.
                    #[cfg(feature = "scale-lab")]
                    if self
                        .repairs
                        .get(&key)
                        .and_then(|repair| repair.flight.as_ref())
                        .is_some_and(|flight| flight.session == session)
                    {
                        self.lab_note_answer(
                            session,
                            wanted,
                            crate::lab_support::LabRepairAnswer::IdsReturned,
                            1,
                            now,
                        );
                    }
                    self.remove(&key);
                    changed = true;
                }
                RepairKey::Operation(_) => {}
                RepairKey::Lane(_) => {
                    let Some(repair) = self.repairs.get_mut(&key) else {
                        continue;
                    };
                    let Some(flight) = repair.flight.as_ref() else {
                        continue;
                    };
                    let answered = flight.session == session && flight.named.contains(operation_id);
                    let stored_now = stored.contains(operation_id);
                    // R6: every operation the page named is held already.
                    let held_page =
                        answered && flight.named.iter().all(|named| held.contains(named));
                    if !matches!(repair.target, RepairTarget::Lane { tip: None, .. })
                        || !answered
                        || !(stored_now || held_page)
                    {
                        continue;
                    }
                    let asked_session = flight.session;
                    let again = repair.target.named(None) == flight.named;
                    if !stored_now && again && repair.chased == Some(asked_session) {
                        continue;
                    }
                    if !stored_now {
                        repair.chased = again.then_some(asked_session);
                    }
                    if stored_now {
                        self.land(key);
                    } else {
                        self.land_held(key);
                    }
                    changed = true;
                }
            }
        }
        if changed {
            self.dispatch(now);
        }
    }

    /// Ends every flight whose deadline passed: one that made progress
    /// leaves its session first for the next request, one that made none
    /// counts an attempt against its session and doubles the session's
    /// timeout (PB-E), once however many of its flights ended so, and a
    /// repair past [`REPAIR_MAX_ATTEMPTS`] is given up. Then asks for what
    /// waits.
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
        let mut backed_off = BTreeSet::new();
        for key in expired {
            let Some(flight) = self.ground(key) else {
                continue;
            };
            // The scale lab's repair counter: the ask timed out with no
            // answer, the announced backstop's one ask included.
            #[cfg(feature = "scale-lab")]
            if !flight.progressed
                && let Some(operation) = flight.named.last().copied()
            {
                self.lab_note_answer(
                    flight.session,
                    operation,
                    crate::lab_support::LabRepairAnswer::Timeout,
                    0,
                    now,
                );
            }
            let Some(repair) = self.repairs.get_mut(&key) else {
                continue;
            };
            if flight.progressed {
                repair.prefer(flight.session);
                continue;
            }
            if repair.announced {
                // PB-D: the backstop's one request made no progress; it is
                // dropped without a trace (see `Repair::announced`).
                self.remove(&key);
                continue;
            }
            repair.fail(flight.session);
            backed_off.insert(flight.session);
            let give_up = repair.attempts > REPAIR_MAX_ATTEMPTS;
            #[cfg(test)]
            {
                self.stats.timeouts += 1;
            }
            if give_up {
                self.abandon(key, now);
            }
        }
        for session in backed_off {
            if let Some(session) = self.sessions.get_mut(&session) {
                session.backoff = (session.backoff + 1).min(REPAIR_BACKOFF_DOUBLINGS);
            }
        }
        self.dispatch(now);
    }

    /// `session` ended: its requests in flight wait for another session,
    /// nothing counted against them, and its pulls end.
    fn leave(&mut self, now: Instant, session: SessionKey) {
        let claims = self.pulls.len();
        self.pulls.retain(|_, hold| hold.session != session);
        self.pull_losers.retain(|_, (loser, _)| *loser != session);
        self.pull_wants.retain(|_, wanters| {
            wanters.remove(&session);
            !wanters.is_empty()
        });
        if self.pulls.len() < claims {
            self.returned = true;
            // Joiner visibility (2026-10-13): a pull cut short by its
            // session's end -- a double dial's losing link, say -- is what the
            // room's other sessions then take on.
            tracing::info!(
                room = %self.room_label(),
                pulls = claims - self.pulls.len(),
                sessions = self.sessions.len().saturating_sub(1),
                "scoped repair: a session ended with topic pulls running; the room's other \
                 sessions take their topics on"
            );
        }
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
            repair
                .candidates
                .retain(|candidate| candidate.session != session);
            repair.failed.retain(|failed| *failed != session);
        }
        self.sessions.remove(&session);
        if self.sessions.is_empty() {
            self.wake = true;
        }
        self.dispatch(now);
    }

    /// P-RANGED-HISTORY D3: `session`'s peer holds `chain` only from
    /// `held_from`: a range of it wanting a position below that ends its
    /// flight there, unanswered, drops that session from the peers to ask
    /// and counts it failed, so the next request goes to another peer.
    /// Honoured only as the answer to the range's flight on `session`: a
    /// peer naming a chain it was not asked for, or answering twice, moves
    /// nothing, so it cannot spend a range's attempts.
    fn not_held(
        &mut self,
        now: Instant,
        session: SessionKey,
        chain: [u8; LANE_CHAIN_KEY_BYTES],
        held_from: u64,
    ) {
        let key = RepairKey::Lane(chain);
        let wants_below = match self.repairs.get(&key).map(|repair| &repair.target) {
            Some(RepairTarget::Lane { tip: Some(tip), .. }) => tip.0.saturating_add(1) < held_from,
            Some(RepairTarget::Lane {
                tip: None, lowest, ..
            }) => lowest.0 < held_from,
            _ => false,
        };
        if !wants_below {
            return;
        }
        let flying = self.repairs.get(&key).is_some_and(|repair| {
            repair
                .flight
                .as_ref()
                .is_some_and(|flight| flight.session == session)
        });
        if !flying {
            return;
        }
        #[cfg(feature = "scale-lab")]
        let wanted = self
            .repairs
            .get(&key)
            .and_then(|repair| repair.flight.as_ref())
            .and_then(|flight| flight.named.last().copied());
        self.ground(key);
        // The scale lab's repair counter: the peer answered that it holds
        // the chain only from a floor above the ask.
        #[cfg(feature = "scale-lab")]
        if let Some(operation) = wanted {
            self.lab_note_answer(
                session,
                operation,
                crate::lab_support::LabRepairAnswer::NotHeldFloor,
                0,
                now,
            );
        }
        let Some(repair) = self.repairs.get_mut(&key) else {
            return;
        };
        repair
            .candidates
            .retain(|candidate| candidate.session != session);
        repair.fail(session);
        let give_up = repair.attempts > REPAIR_MAX_ATTEMPTS;
        if give_up {
            self.abandon(key, now);
        }
    }

    /// Observe related payload on the actual requesting session before admission can remove
    /// its flight. A pending/duplicate reply still answered a network ask.
    #[cfg(feature = "scale-lab")]
    fn lab_received(
        &self,
        now: Instant,
        session: SessionKey,
        operations: &[SignedRoomScopedOperation],
    ) {
        for (key, repair) in &self.repairs {
            let Some(flight) = repair
                .flight
                .as_ref()
                .filter(|flight| flight.session == session)
            else {
                continue;
            };
            let Some(wanted) = flight.named.last().copied() else {
                continue;
            };
            let relevant: Vec<_> = operations
                .iter()
                .filter(|operation| match key {
                    RepairKey::Operation(id) => operation.unsigned.operation_id == *id,
                    RepairKey::Lane(chain) => LaneChain::of(operation)
                        .ok()
                        .flatten()
                        .is_some_and(|held| held.key() == *chain),
                })
                .collect();
            if relevant.is_empty() {
                continue;
            }
            let carried = relevant
                .iter()
                .any(|operation| operation.unsigned.operation_id == wanted);
            self.lab_note_answer(
                session,
                wanted,
                if carried {
                    crate::lab_support::LabRepairAnswer::IdsReturned
                } else {
                    crate::lab_support::LabRepairAnswer::Empty
                },
                relevant.len(),
                now,
            );
        }
    }

    /// Capture successful replies before completion removes their flight/context.
    #[cfg(feature = "scale-lab")]
    fn lab_note_admitted_answers(
        &self,
        now: Instant,
        positions: &[(Option<[u8; LANE_CHAIN_KEY_BYTES]>, u64, RoomOperationId)],
        origin: Option<AccountId>,
    ) {
        for (key, repair) in &self.repairs {
            let Some(flight) = &repair.flight else {
                continue;
            };
            if self
                .sessions
                .get(&flight.session)
                .is_none_or(|peer| Some(peer.peer) != origin)
            {
                continue;
            }
            let Some(wanted) = flight.named.last().copied() else {
                continue;
            };
            let (ends, brought, carried) = match key {
                RepairKey::Operation(operation) => {
                    let carried = positions.iter().any(|(_, _, id)| id == operation);
                    (carried, usize::from(carried), carried)
                }
                RepairKey::Lane(chain) => {
                    let landed: Vec<_> = positions
                        .iter()
                        .filter(|(asked, _, _)| *asked == Some(*chain))
                        .collect();
                    (
                        if flight.same_sequence {
                            flight.landed_records.saturating_add(landed.len() as u64)
                                >= flight.operations
                                || landed.iter().any(|(_, _, id)| *id == wanted)
                        } else {
                            landed.iter().any(|(_, seq, _)| *seq >= flight.page_end)
                        },
                        landed.len(),
                        landed.iter().any(|(_, _, id)| *id == wanted),
                    )
                }
            };
            if ends {
                self.lab_note_answer(
                    flight.session,
                    wanted,
                    if carried {
                        crate::lab_support::LabRepairAnswer::IdsReturned
                    } else {
                        crate::lab_support::LabRepairAnswer::Empty
                    },
                    brought,
                    now,
                );
            }
        }
    }

    /// The scale lab: one repair answer, as the liveness-tail counter reads
    /// it (`crate::lab_support`): the operation the ended request named,
    /// asked of the peer whose session carried it. No record when the peer's
    /// session is already gone.
    #[cfg(feature = "scale-lab")]
    fn lab_note_answer(
        &self,
        session: SessionKey,
        wanted: RoomOperationId,
        class: crate::lab_support::LabRepairAnswer,
        ids: usize,
        now: Instant,
    ) {
        let Some((device, room, peer)) = self.sessions.get(&session).and_then(|peer| {
            peer.readers
                .as_ref()
                .and_then(GossipReaders::lab_context)
                .map(|(device, room)| (device, room, peer.peer))
        }) else {
            return;
        };
        let mut reported = self.lab_reported.borrow_mut();
        if !reported.insert((session, wanted)) {
            return;
        }
        if reported.len() > 65_536 {
            reported.pop_first();
        }
        drop(reported);
        crate::lab_support::record(crate::lab_support::LabCounterEvent::RepairAnswered {
            device,
            room,
            peer,
            operation: wanted,
            class,
            ids: u32::try_from(ids).unwrap_or(u32::MAX),
            at: now.into_std(),
        });
    }

    /// The session `repair` goes to next, with room for `operations` more
    /// range-repair operations (one more id, for an operation repair,
    /// `None`): its first candidate that has not failed it; none while such a
    /// candidate lives but has no room and the repair never failed; else the
    /// least loaded session whose peer reads its topic that has not failed
    /// it, drawn at random among the equally loaded (L7), so no peer can
    /// count on being the one asked; else the one that failed it longest
    /// ago. A candidate that showed the chain only up to this device's tip or
    /// below (m7) is none of the first two: it holds nothing the range wants.
    /// F1: a range is asked only of its advertising accounts' sessions, and
    /// never retried on one that failed it; once every advertiser failed it,
    /// `expire` gives it up.
    fn choose(&self, repair: &Repair, operations: Option<u64>) -> Option<SessionKey> {
        let failed = |key: &SessionKey| repair.failed.contains(key);
        let advertised =
            matches!(repair.target, RepairTarget::Lane { .. }) && !repair.advertisers.is_empty();
        let allowed = |key: &SessionKey| {
            !advertised
                || self
                    .sessions
                    .get(key)
                    .is_some_and(|session| repair.advertisers.contains(&session.peer))
        };
        // G2: the account of the session actually asked pays for the open
        // (until one is charged) and for the flight.
        let need_open = repair.open_charged.is_none();
        let budget = |key: &SessionKey| {
            let Some(session) = self.sessions.get(key) else {
                return false;
            };
            let usage = self.openers.get(&session.peer);
            let open_ok =
                !need_open || usage.is_none_or(|usage| usage.opened < REPAIR_OPENER_OPENS);
            let flight_ok = operations.is_none_or(|operations| {
                usage.is_none_or(|usage| {
                    usage.operations.saturating_add(operations) <= REPAIR_OPENER_OPERATIONS
                })
            });
            open_ok && flight_ok
        };
        let tip = match repair.target {
            RepairTarget::Lane { tip: Some(tip), .. } => Some(tip),
            _ => None,
        };
        let behind = |key: &SessionKey| {
            tip.is_some_and(|tip| repair.head_of(*key).is_some_and(|head| head <= tip))
        };
        let mut waiting = false;
        for candidate in &repair.candidates {
            if failed(&candidate.session)
                || behind(&candidate.session)
                || !allowed(&candidate.session)
                || !budget(&candidate.session)
            {
                continue;
            }
            if let Some(session) = self.sessions.get(&candidate.session) {
                if session.fits(operations) {
                    return Some(candidate.session);
                }
                waiting = true;
            }
        }
        if waiting && repair.attempts == 0 {
            return None;
        }
        let reads = |key: &SessionKey, session: &RepairPeer| {
            session.reads(repair.topic)
                || repair
                    .candidates
                    .iter()
                    .any(|candidate| candidate.session == *key)
        };
        let fresh: Vec<(SessionKey, (u64, usize))> = self
            .sessions
            .iter()
            .filter(|&(key, session)| {
                !failed(key)
                    && !behind(key)
                    && allowed(key)
                    && budget(key)
                    && reads(key, session)
                    && session.fits(operations)
            })
            .map(|(key, session)| (*key, (session.operations, session.ids)))
            .collect();
        if let Some(least) = fresh.iter().map(|(_, load)| *load).min() {
            let ties: Vec<SessionKey> = fresh
                .iter()
                .filter(|(_, load)| *load == least)
                .map(|(key, _)| *key)
                .collect();
            return ties.get(random_below(ties.len())).copied();
        }
        repair.failed.iter().copied().find(|key| {
            allowed(key)
                && budget(key)
                && self
                    .sessions
                    .get(key)
                    .is_some_and(|session| reads(key, session) && session.fits(operations))
        })
    }

    /// Asks for every repair not in flight whose time came, in the waiting
    /// queue's order -- governance first, then the oldest first -- each of
    /// its chosen session ([`Self::choose`]), within the room's and each
    /// session's bounds on what is in flight: operation repairs in `WantOps`
    /// frames of their own, ranges packed a page to a frame. A frame its
    /// session did not queue leaves its repairs waiting a little.
    fn dispatch(&mut self, now: Instant) {
        if self.sessions.is_empty() || self.waiting.is_empty() {
            return;
        }
        let queued: Vec<(bool, u64)> = self.waiting.iter().copied().collect();
        let mut frames: Vec<WantFrame> = Vec::new();
        let mut dropped: Vec<RepairKey> = Vec::new();
        for place in queued {
            let lanes_full = self.operations >= REPAIR_ROOM_OPERATIONS;
            let ids_full = self
                .sessions
                .values()
                .all(|session| session.ids >= REPAIR_SESSION_OPERATION_IDS);
            if lanes_full && ids_full {
                break;
            }
            let Some(key) = self.order.get(&place.1).copied() else {
                continue;
            };
            let Some(repair) = self.repairs.get(&key) else {
                continue;
            };
            let lane = matches!(repair.target, RepairTarget::Lane { .. });
            if repair.not_before > now || (lane && lanes_full) || (!lane && ids_full) {
                continue;
            }
            // F1: a range is dropped once none of its advertisers has a
            // session left to ask.
            if lane
                && !repair.advertisers.is_empty()
                && !self
                    .sessions
                    .values()
                    .any(|session| repair.advertisers.contains(&session.peer))
            {
                dropped.push(key);
                continue;
            }
            // The most a page may bring, before its bound is set by the peer.
            let (_, estimate) = repair.target.page(None);
            if lane && self.operations.saturating_add(estimate) > REPAIR_ROOM_OPERATIONS {
                continue;
            }
            let Some(session_key) = self.choose(repair, lane.then_some(estimate)) else {
                continue;
            };
            let asked_account = self.sessions.get(&session_key).map(|session| session.peer);
            let charge_open = self
                .repairs
                .get(&key)
                .is_some_and(|repair| repair.open_charged.is_none());
            let head = repair.head_of(session_key);
            let named = repair.target.named(head);
            let (page_end, operations) = repair.target.page(head);
            let span = match repair.target {
                RepairTarget::Lane { tip: Some(tip), .. } => (tip.0, page_end),
                _ => (0, u64::MAX),
            };
            let held_tip = match (repair.topic, &repair.target) {
                (Some(topic), RepairTarget::Lane { tip: Some(tip), .. }) => Some((topic, tip.1)),
                _ => None,
            };
            let Some(session) = self.sessions.get_mut(&session_key) else {
                continue;
            };
            let deadline = now + session.timeout();
            if lane {
                session.operations = session.operations.saturating_add(operations);
                self.operations = self.operations.saturating_add(operations);
            } else {
                session.ids += 1;
            }
            if let Some(account) = asked_account {
                let usage = self.openers.entry(account).or_default();
                if charge_open {
                    usage.opened += 1;
                }
                if lane {
                    usage.operations = usage.operations.saturating_add(operations);
                }
            }
            let frame = match frames.iter().position(|frame| {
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
                        held_tips: Vec::new(),
                        operations: 0,
                        keys: Vec::new(),
                    });
                    let last = frames.len() - 1;
                    &mut frames[last]
                }
            };
            frame.ids.extend(named.iter().copied());
            if let Some(tip) = held_tip {
                frame.held_tips.push(tip);
            }
            frame.operations += operations;
            frame.keys.push((key, span));
            self.waiting.remove(&place);
            if let Some(repair) = self.repairs.get_mut(&key) {
                if charge_open {
                    repair.open_charged = asked_account;
                }
                repair.flight = Some(Flight {
                    same_sequence: matches!(repair.target,RepairTarget::Lane{tip:Some(tip),upto,..} if tip.0==range_bound(tip,upto,head).0 && tip<range_bound(tip,upto,head)),
                    landed_records: 0,
                    session: session_key,
                    deadline,
                    named,
                    page_end,
                    operations: if lane { operations } else { 0 },
                    by_id: !lane,
                    opener: asked_account,
                    progressed: false,
                });
            }
            self.arm(deadline);
        }
        for key in dropped {
            self.remove(&key);
        }
        for mut frame in frames {
            frame.ids.sort_unstable();
            frame.ids.dedup();
            let sent = self
                .sessions
                .get(&frame.session)
                .and_then(|session| session.queue.upgrade())
                .is_some_and(|queue| {
                    matches!(
                        sync::send_want_ops_with_held_tips(&queue, &frame.ids, &frame.held_tips),
                        Ok(true)
                    )
                });
            #[cfg(feature = "swarm-hooks")]
            if crate::swarm_hooks::sync_trace_enabled() {
                let context = self
                    .sessions
                    .get(&frame.session)
                    .and_then(|session| session.queue.upgrade()?.trace_context());
                let ids: Vec<_> = frame
                    .ids
                    .iter()
                    .map(|id| crate::swarm_hooks::sync_trace_hex(id.as_bytes()))
                    .collect();
                super::sync_trace::state(
                    context.map(|context| context.room),
                    None,
                    "repair_assignment",
                    &(
                        context.map(|context| context.queue),
                        frame.session,
                        &frame.keys,
                        ids,
                        sent,
                    ),
                );
            }
            if sent {
                #[cfg(feature = "scale-lab")]
                let lab_peer = self.sessions.get(&frame.session).and_then(|session| {
                    session
                        .readers
                        .as_ref()
                        .and_then(GossipReaders::lab_context)
                        .map(|(device, room)| (device, room, session.peer))
                });
                if let Some(session) = self.sessions.get_mut(&frame.session) {
                    for (key, span) in frame.keys {
                        // The scale lab's repair counter: the ask about to
                        // go out, naming the operation its request named and
                        // the lane range it spans.
                        #[cfg(feature = "scale-lab")]
                        let lab_ask = lab_peer.map(|(device, room, peer)| {
                            let operation = self
                                .repairs
                                .get(&key)
                                .and_then(|repair| repair.flight.as_ref())
                                .and_then(|flight| flight.named.last().copied());
                            let (from, to) = match key {
                                RepairKey::Lane(_) => (span.0, span.1),
                                RepairKey::Operation(_) => (0, 0),
                            };
                            (device, room, peer, operation, from, to)
                        });
                        session.asked(key, span, now);
                        #[cfg(feature = "scale-lab")]
                        if let Some((device, room, peer, Some(operation), from, to)) = lab_ask {
                            self.lab_reported
                                .borrow_mut()
                                .remove(&(frame.session, operation));
                            crate::lab_support::record(
                                crate::lab_support::LabCounterEvent::RepairAsked {
                                    device,
                                    room,
                                    peer,
                                    operation,
                                    from,
                                    to,
                                    at: now.into_std(),
                                },
                            );
                        }
                    }
                }
                #[cfg(test)]
                {
                    self.stats.requests += 1;
                }
                continue;
            }
            let retry = now + REPAIR_RETRY_DELAY;
            for (key, _) in frame.keys {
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

    /// Lets `session` pull `topic` unless another session pulls it, or the
    /// room runs its most pulls; stale claims ([`PullHold::is_stale`]) go
    /// first.
    fn claim_pull(&mut self, session: SessionKey, topic: RoomScopeId, now: Instant) -> PullClaim {
        let stale: Vec<RoomScopeId> = self
            .pulls
            .iter()
            .filter(|(_, hold)| hold.is_stale(now, &self.sessions))
            .map(|(topic, _)| *topic)
            .collect();
        for stale in stale {
            self.lose_pull(stale, now);
        }
        self.pull_losers
            .retain(|_, (_, at)| now.saturating_duration_since(*at) < REPAIR_PULL_CLAIM_BUDGET);
        let barred = self.pull_losers.get(&topic).is_some_and(|(loser, _)| {
            *loser == session
                && self
                    .pull_wants
                    .get(&topic)
                    .is_some_and(|wanters| wanters.iter().any(|other| *other != session))
        });
        match self.pulls.get(&topic) {
            Some(hold) if hold.session == session => PullClaim::Granted,
            Some(_) => PullClaim::Elsewhere,
            None if barred => PullClaim::Barred,
            None if self.pulls.len() >= REPAIR_ROOM_PULLS => PullClaim::Full,
            None => {
                self.pulls.insert(
                    topic,
                    PullHold {
                        session,
                        asked: 0,
                        last: now,
                        granted: now,
                        idle: 0,
                    },
                );
                #[cfg(test)]
                {
                    self.stats.pulls_peak = self.stats.pulls_peak.max(self.pulls.len());
                }
                PullClaim::Granted
            }
        }
    }

    /// H1: `topic`'s claim goes back to the room without its pull ending,
    /// and its session may not take it again for a while.
    fn lose_pull(&mut self, topic: RoomScopeId, now: Instant) {
        if let Some(hold) = self.pulls.remove(&topic) {
            self.pull_losers.insert(topic, (hold.session, now));
            self.returned = true;
        }
    }
}

/// One `WantOps` frame [`RepairState::dispatch`] builds.
struct WantFrame {
    session: SessionKey,
    /// Ranges, rather than operation repairs.
    lane: bool,
    ids: Vec<RoomOperationId>,
    /// Actual locally held range tips, announced before the request.
    held_tips: Vec<(RoomScopeId, RoomOperationId)>,
    operations: u64,
    /// Its repairs, each with the span of its chain an answer brings.
    keys: Vec<(RepairKey, (u64, u64))>,
}

/// One room's [`RepairState`], the notification its driver waits on, and how
/// many topic pull claims were given back, which the room's sessions follow
/// ([`RepairSession::claims_returned`]).
/// ADR 0062 R6: the refused operations one room remembers.
const MAX_REMEMBERED_REFUSALS: usize = 4_096;
/// Webxdc S6r2: the app room openings one room remembers for its sessions.
const MAX_LANE_REQUESTS: usize = 64;

struct RoomRepairs {
    state: Mutex<RepairState>,
    wake: Notify,
    returned: watch::Sender<u64>,
}

impl RoomRepairs {
    fn new(room_id: RoomId) -> Self {
        Self {
            state: Mutex::new(RepairState {
                room_id: Some(room_id),
                ..RepairState::default()
            }),
            wake: Notify::new(),
            returned: watch::Sender::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, RepairState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `change` over the state now, then wakes the driver when the
    /// change set a deadline earlier than it sleeps until, and the room's
    /// sessions when it gave a pull's claim back.
    fn change<R>(&self, change: impl FnOnce(&mut RepairState, Instant) -> R) -> R {
        let now = Instant::now();
        let (result, wake, returned) = {
            let mut state = self.lock();
            let result = change(&mut state, now);
            (
                result,
                std::mem::take(&mut state.wake),
                std::mem::take(&mut state.returned),
            )
        };
        if wake {
            self.wake.notify_one();
        }
        if returned {
            self.returned
                .send_modify(|count| *count = count.wrapping_add(1));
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
    /// Webxdc S6r2: an app room of `room_id` was just opened: every session of
    /// the room asks its peer for the lanes of `topic` now, woken as by a
    /// returned claim, instead of at its next anti-entropy round. Nothing
    /// happens without a session; the room's next one pulls them anyway.
    pub(super) fn request_lanes(&self, room_id: RoomId, topic: RoomScopeId) {
        let Some(room) = self.existing(room_id) else {
            return;
        };
        {
            let mut state = room.lock();
            state.lane_request_serial += 1;
            let serial = state.lane_request_serial;
            state.lane_requests.push_back((serial, topic));
            while state.lane_requests.len() > MAX_LANE_REQUESTS {
                state.lane_requests.pop_front();
            }
        }
        room.returned
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    fn rooms(&self) -> MutexGuard<'_, BTreeMap<RoomId, Arc<RoomRepairs>>> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn room(&self, room_id: RoomId) -> Arc<RoomRepairs> {
        Arc::clone(
            self.rooms()
                .entry(room_id)
                .or_insert_with(|| Arc::new(RoomRepairs::new(room_id))),
        )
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
                    ids: 0,
                    srtt: None,
                    rttvar: Duration::ZERO,
                    backoff: 0,
                    outstanding: BTreeMap::new(),
                    outstanding_order: VecDeque::new(),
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

    /// ADR 0062 R6: `operations` of `room_id` were refused for good, so they
    /// are never wanted again and the repairs asking for them end, as if
    /// they had arrived: a refused record is not fetched on every sync.
    pub(super) fn refused(&self, room_id: RoomId, operations: &[SignedRoomScopedOperation]) {
        if operations.is_empty() {
            return;
        }
        let room = self.room(room_id);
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
        room.change(|state, now| {
            for (_, _, operation_id) in &positions {
                if state.refused_ids.insert(*operation_id) {
                    state.refused.push_back(*operation_id);
                }
                if state.refused.len() > MAX_REMEMBERED_REFUSALS
                    && let Some(oldest) = state.refused.pop_front()
                {
                    state.refused_ids.remove(&oldest);
                }
            }
            state.admitted(now, &positions, None);
        });
    }

    /// ADR 0062 H5: a fix of a removed device's past landed in `room_id`, so what the room
    /// refused may be that fix's past now: it is forgotten, and wanted again when advertised.
    pub(super) fn forgive_refused(&self, room_id: RoomId) {
        self.room(room_id).change(|state, _| {
            state.refused.clear();
            state.refused_ids.clear();
        });
    }

    /// SR-A1: of `waiting`, operations an admission of `room_id` leaves
    /// pending, the ids of the writer-lane ones lying more than
    /// [`REPAIR_LIVE_WINDOW`] positions past their chain's tip -- this
    /// device's stored one, or the farthest position of `stored`, what the
    /// same admission stores -- which wait for their chain's range repair
    /// rather than in the pending buffer. A chain this device stores nothing
    /// of keeps its operations waiting there, and so does one whose range
    /// was given up lately and stays shut to `origin`, whose batch brought
    /// them ([`RepairState::holds`]), since no range would bring them.
    /// Admission passes only operations whose signatures verified.
    pub(super) fn far_ahead(
        &self,
        store: &Store,
        room_id: RoomId,
        waiting: &[SignedRoomScopedOperation],
        stored: &[SignedRoomScopedOperation],
        origin: Option<AccountId>,
    ) -> Result<BTreeSet<RoomOperationId>, ScopedRoomError> {
        if waiting.is_empty() {
            return Ok(BTreeSet::new());
        }
        let mut stored_tips: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], u64> = BTreeMap::new();
        for operation in stored {
            if let Some(chain) = LaneChain::of(operation)? {
                let seq = operation.unsigned.id_body.author_seq;
                let tip = stored_tips.entry(chain.key()).or_insert(seq);
                *tip = (*tip).max(seq);
            }
        }
        let mut tips: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], Option<u64>> = BTreeMap::new();
        let mut far = Vec::new();
        for operation in waiting {
            let Some(chain) = LaneChain::of(operation)? else {
                continue;
            };
            let key = chain.key();
            let tip = match tips.get(&key) {
                Some(tip) => *tip,
                None => {
                    let held = chain.stored_tip(store)?.map(|(seq, _)| seq);
                    let tip = held.max(stored_tips.get(&key).copied());
                    tips.insert(key, tip);
                    tip
                }
            };
            if let Some(tip) = tip
                && operation.unsigned.id_body.author_seq > tip.saturating_add(REPAIR_LIVE_WINDOW)
            {
                far.push((key, operation.unsigned.operation_id));
            }
        }
        let Some(room) = self.existing(room_id).filter(|_| !far.is_empty()) else {
            return Ok(far
                .into_iter()
                .map(|(_, operation_id)| operation_id)
                .collect());
        };
        let now = Instant::now();
        let state = room.lock();
        let advertisers = state.sessions_of(origin);
        Ok(far
            .into_iter()
            .filter(|(key, _)| !state.holds(&RepairKey::Lane(*key), now, &advertisers))
            .map(|(_, operation_id)| operation_id)
            .collect())
    }

    /// Operations whose signatures verified that an admission of `room_id`
    /// did not keep are wanted again: `dropped`, which its pending buffer
    /// dropped for want of room, and `far`, which lie too far past their
    /// chain's tip to wait there ([`Self::far_ahead`]). Each chain's range
    /// goes from its stored tip up to the greatest of them, and the rest are
    /// wanted by id, asking the sessions with `origin`, whose batch brought
    /// them, first. Only the tips of chains whose range may open are read
    /// (m5).
    pub(super) fn dropped(
        &self,
        store: &Store,
        room_id: RoomId,
        dropped: &[SignedRoomScopedOperation],
        far: &[SignedRoomScopedOperation],
        origin: Option<AccountId>,
    ) -> Result<(), ScopedRoomError> {
        if dropped.is_empty() && far.is_empty() {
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
        for operation in dropped.iter().chain(far) {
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
        let room = self.room(room_id);
        let shut: BTreeSet<[u8; LANE_CHAIN_KEY_BYTES]> = room.change(|state, now| {
            let advertisers = state.sessions_of(origin);
            let accounts = state.accounts_of(&advertisers);
            lanes
                .keys()
                .copied()
                .filter(|key| {
                    let key = RepairKey::Lane(*key);
                    !state.repairs.contains_key(&key)
                        && (state.held_back(&key, now, &advertisers) || !state.may_open(&accounts))
                })
                .collect()
        });
        lanes.retain(|key, _| !shut.contains(key));
        let mut tips = BTreeMap::new();
        for (key, (chain, ..)) in &lanes {
            tips.insert(*key, chain.stored_tip(store)?);
        }
        #[cfg(test)]
        let far_count = u64::try_from(far.len()).unwrap_or(u64::MAX);
        room.change(|state, now| {
            let advertisers = state.sessions_of(origin);
            for (key, (chain, topic, lowest, upto)) in lanes {
                let tip = tips.get(&key).copied().flatten();
                state.want_lane(now, chain, topic, tip, lowest, upto, &advertisers, now);
            }
            for (topic, operation_id) in others {
                state.want_operation(now, operation_id, topic, true, &advertisers, now);
            }
            #[cfg(test)]
            {
                state.stats.live_dropped += far_count;
            }
            state.dispatch(now);
        });
        Ok(())
    }

    /// PB-A (review m3): wants what an admission of `room_id` no session
    /// consumed left missing -- a sweep of its pending buffer the room ran on
    /// its own (`super::admission`'s trailing sweep) -- asking no session
    /// first: each of `gaps`, the previous position of a pending operation's
    /// chain, as a range of its chain from this device's stored tip, and each
    /// of `references` by id, a governance scope's before content.
    pub(super) fn want_unclaimed(
        &self,
        store: &Store,
        room_id: RoomId,
        gaps: &[ScopedLaneGap],
        references: &[(RoomScopeIdBody, RoomOperationId)],
    ) -> Result<(), ScopedRoomError> {
        if gaps.is_empty() && references.is_empty() {
            return Ok(());
        }
        let mut lanes = Vec::with_capacity(gaps.len());
        for gap in gaps {
            let chain = LaneChain {
                lane_scope: derive_room_scope_id(&gap.scope)?,
                device_id: gap.device_id,
                device_generation: gap.device_generation,
            };
            if chain.below_floor(store, gap.seq)? {
                continue;
            }
            if store
                .room_scoped_durable_operation(chain.lane_scope, gap.operation_id)
                .map_err(ScopedRoomError::from)?
                .is_some()
            {
                continue;
            }
            let topic = derive_room_scoped_gossip_topic(&gap.scope)?;
            let tip = chain.stored_tip(store)?;
            lanes.push((chain, topic, tip, (gap.seq, gap.operation_id)));
        }
        let mut operations = Vec::with_capacity(references.len());
        for (scope, operation_id) in references {
            let topic = derive_room_scoped_gossip_topic(scope)?;
            let governance = scope.kind != RoomScopeKind::WRITER_LANE;
            operations.push((topic, governance, *operation_id));
        }
        let room = self.room(room_id);
        room.change(|state, now| {
            for (chain, topic, tip, position) in lanes {
                state.want_lane(now, chain, topic, tip, position, position, &[], now);
            }
            for (topic, governance, operation_id) in operations {
                state.want_operation(now, operation_id, topic, governance, &[], now);
            }
            state.dispatch(now);
        });
        Ok(())
    }

    /// PB-D: wants `announced`, operations of `room_id` neighbours
    /// announced to this device on a topic and that are still missing past
    /// the pull path's grace -- each with its topic, whether that is the
    /// Space's governance topic, and its announcers -- by id, asking the
    /// announcers' sessions first. The backstop for what live gossip
    /// announced and never delivered, whose chain may show no gap: the tail
    /// of a burst toward a congested device. It never makes delivery worse
    /// than without it ([`RepairState::want_announced`]).
    pub(super) fn want_announced(
        &self,
        room_id: RoomId,
        announced: &[(RoomOperationId, RoomScopeId, bool, Vec<AccountId>)],
    ) {
        if announced.is_empty() {
            return;
        }
        let room = self.room(room_id);
        room.change(|state, now| {
            for (operation_id, topic, governance, announcers) in announced {
                // R8: ask the first announcer's sessions, then the second's.
                let advertisers = announcer_sessions(&state.sessions, announcers);
                state.want_announced(
                    now,
                    *operation_id,
                    *topic,
                    *governance,
                    announcers,
                    &advertisers,
                );
            }
            state.dispatch(now);
        });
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
    /// Wants the positions `gaps` name, each the previous position of a
    /// pending operation's chain, its signature verified, as ranges of their
    /// chains from this device's stored tips: this session's peer is asked
    /// first for those it `advertised`, and one whose missing operation
    /// gossip is bringing (`arriving`) waits [`REPAIR_ARRIVING_GRACE`] first.
    /// PB-E: a gap of at most [`REPAIR_REORDER_POSITIONS`] positions past its
    /// chain's tip waits for the live path's reordering first, by this
    /// session's round trip ([`reorder_grace`]). The peer's push showed each
    /// gap, so it lifts the hold of a range given up that the peer did not
    /// fail ([`RepairState::held_back`]). L6: a gap stored meanwhile -- after
    /// its chain's tip was read, its admission's landing reported before the
    /// range opened -- is found stored once the range is open, which closes
    /// it, rather than waiting for a landing that already happened.
    pub(super) fn want_lanes(
        &self,
        store: &Store,
        gaps: &[&ScopedLaneGap],
        advertised: impl Fn(&ScopedLaneGap) -> bool,
        arriving: impl Fn(&RoomOperationId) -> bool,
    ) -> Result<(), ScopedSyncError> {
        self.want_lanes_checked(store, gaps, advertised, arriving, |chain, operation_id| {
            Ok(store
                .room_scoped_durable_operation(chain.lane_scope, operation_id)
                .map_err(ScopedRoomError::from)?
                .is_some())
        })
    }

    /// [`Self::want_lanes`], with `stored` telling whether a gap's operation
    /// is stored now.
    fn want_lanes_checked(
        &self,
        store: &Store,
        gaps: &[&ScopedLaneGap],
        advertised: impl Fn(&ScopedLaneGap) -> bool,
        arriving: impl Fn(&RoomOperationId) -> bool,
        stored: impl Fn(&LaneChain, RoomOperationId) -> Result<bool, ScopedRoomError>,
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
            if chain.below_floor(store, gap.seq)? {
                continue;
            }
            let topic = derive_room_scoped_gossip_topic(&gap.scope)?;
            let position = (gap.seq, gap.operation_id);
            wants.push((
                chain,
                topic,
                position,
                advertised(gap),
                arriving(&gap.operation_id),
            ));
        }
        // SR-A1 (m5): only a chain no range is open of needs its tip read,
        // and only once its range may open: not held back, every advertiser
        // with room.
        let session = [self.key];
        let (fresh, shut) = self.room.change(|state, now| {
            let mut fresh = BTreeSet::new();
            let mut shut = BTreeSet::new();
            for (chain, _, _, advertised, _) in &wants {
                let key = chain.key();
                let repair_key = RepairKey::Lane(key);
                if state.repairs.contains_key(&repair_key) || fresh.contains(&key) {
                    continue;
                }
                if !state.held_back(&repair_key, now, &session)
                    && state.may_open(&if *advertised {
                        state.accounts_of(&session)
                    } else {
                        BTreeSet::new()
                    })
                {
                    fresh.insert(key);
                    shut.remove(&key);
                } else {
                    shut.insert(key);
                }
            }
            (fresh, shut)
        });
        wants.retain(|(chain, ..)| !shut.contains(&chain.key()));
        if wants.is_empty() {
            return Ok(());
        }
        let mut tips = BTreeMap::new();
        for (chain, ..) in &wants {
            let key = chain.key();
            if fresh.contains(&key) && !tips.contains_key(&key) {
                tips.insert(key, chain.stored_tip(store)?);
            }
        }
        let opened: Vec<(LaneChain, (u64, RoomOperationId))> = wants
            .iter()
            .filter(|(chain, ..)| fresh.contains(&chain.key()))
            .map(|(chain, _, position, ..)| (*chain, *position))
            .collect();
        self.room.change(|state, now| {
            let srtt = state.sessions.get(&session[0]).and_then(|peer| peer.srtt);
            for (chain, topic, position, advertised, arriving) in wants {
                let tip = tips.get(&chain.key()).copied().flatten();
                let advertisers: &[SessionKey] = if advertised { &session } else { &[] };
                let known = tip.or_else(|| state.lane_tip(&chain.key()));
                let reordering = position.0.saturating_sub(known.map_or(0, |tip| tip.0))
                    <= REPAIR_REORDER_POSITIONS;
                let mut grace = if reordering {
                    reorder_grace(srtt)
                } else {
                    Duration::ZERO
                };
                if arriving {
                    grace = grace.max(REPAIR_ARRIVING_GRACE);
                }
                let not_before = now + grace;
                if known.is_some_and(|tip| tip >= position && tip.1 != position.1) {
                    state.want_operation(now, position.1, topic, false, advertisers, not_before);
                    continue;
                }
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
        let mut filled = Vec::new();
        for (chain, position) in opened {
            if stored(&chain, position.1)? {
                filled.push((Some(chain.key()), position.0, position.1));
            }
        }
        if !filled.is_empty() {
            self.room
                .change(|state, now| state.admitted(now, &filled, None));
        }
        Ok(())
    }

    /// PB-E: the round trip from this session's heads digest to its peer's
    /// heads answering it, which times the session's requests until an
    /// answer to one of them does ([`REPAIR_TIMEOUT_INITIAL`] before either).
    pub(super) fn seed_round_trip(&self, rtt: Duration) {
        let session = self.key;
        self.room.change(|state, _| {
            if let Some(peer) = state.sessions.get_mut(&session)
                && peer.srtt.is_none()
            {
                peer.sample(rtt);
            }
        });
    }

    /// Test-only: how long a request of this session may make no progress
    /// now.
    #[cfg(test)]
    pub(super) fn timeout(&self) -> Duration {
        self.room
            .lock()
            .sessions
            .get(&self.key)
            .map_or(Duration::ZERO, RepairPeer::timeout)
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

    /// P-RANGED-HISTORY D3: this session's peer holds `chains` only from
    /// their floors ([`RepairState::not_held`]); what it was asked below one
    /// goes to another peer at once.
    pub(super) fn not_held(&self, chains: &[RoomScopedNotHeld]) {
        if chains.is_empty() {
            return;
        }
        let session = self.key;
        self.room.change(|state, now| {
            for chain in chains {
                let key =
                    lane_chain_key(chain.lane_scope, chain.device_id, chain.device_generation);
                state.not_held(now, session, key, chain.held_from);
            }
            state.dispatch(now);
        });
    }

    #[cfg(feature = "scale-lab")]
    pub(super) fn lab_received(&self, operations: &[SignedRoomScopedOperation]) {
        let state = self.room.lock();
        state.lab_received(Instant::now(), self.key, operations);
    }

    /// `held` arrived over this session and are held here, `stored` of them
    /// stored or left pending by this arrival ([`RepairState::arrived`]).
    pub(super) fn arrived(&self, held: &[RoomOperationId], stored: &[RoomOperationId]) {
        if held.is_empty() {
            return;
        }
        let session = self.key;
        self.room
            .change(|state, now| state.arrived(now, session, held, stored));
    }

    /// Asks to pull `topic`'s operations on this session (see the module
    /// doc's "Topic pulls").
    pub(super) fn claim_pull(&self, topic: RoomScopeId) -> PullClaim {
        let session = self.key;
        self.room
            .change(|state, now| state.claim_pull(session, topic, now))
    }

    /// S6: replaces what this session waits to pull, so another session's
    /// claim knows whether it is wanted by anyone but its loser.
    pub(super) fn set_pull_wants(&self, topics: impl IntoIterator<Item = RoomScopeId>) {
        let session = self.key;
        let topics: BTreeSet<RoomScopeId> = topics.into_iter().collect();
        self.room.change(|state, _| {
            state.pull_wants.retain(|topic, wanters| {
                if topics.contains(topic) {
                    return true;
                }
                wanters.remove(&session);
                !wanters.is_empty()
            });
            for topic in topics {
                state.pull_wants.entry(topic).or_default().insert(session);
            }
        });
    }

    /// Whether this session's pull of `topic` still holds its claim; a stale
    /// one ([`PullHold::is_stale`]) loses it here, and its session gives the
    /// pull up.
    pub(super) fn pull_holds(&self, topic: &RoomScopeId) -> bool {
        let session = self.key;
        self.room.change(|state, now| {
            let Some(hold) = state.pulls.get(topic).copied() else {
                return false;
            };
            if hold.session != session {
                return false;
            }
            if hold.is_stale(now, &state.sessions) {
                state.lose_pull(*topic, now);
                return false;
            }
            true
        })
    }

    /// This session's pull of `topic` asked for one more window.
    pub(super) fn pull_asked(&self, topic: &RoomScopeId) {
        let session = self.key;
        self.room.change(|state, now| {
            if let Some(hold) = state.pulls.get_mut(topic)
                && hold.session == session
            {
                if hold.asked == 0 {
                    hold.last = now;
                }
                hold.asked = hold.asked.saturating_add(1);
            }
        });
    }

    /// One window of this session's pull of `topic` ended, having stored
    /// something new or not. H1: [`REPAIR_PULL_IDLE_WINDOWS`] in a row with
    /// nothing new lose the claim, whatever the peer said it sent. Whether
    /// the claim still holds.
    pub(super) fn pull_progress(&self, topic: &RoomScopeId, stored: bool) -> bool {
        let session = self.key;
        self.room.change(|state, now| {
            let Some(hold) = state.pulls.get_mut(topic) else {
                return false;
            };
            if hold.session != session {
                return false;
            }
            hold.asked = hold.asked.saturating_sub(1);
            hold.last = now;
            hold.idle = if stored {
                0
            } else {
                hold.idle.saturating_add(1)
            };
            if hold.idle >= REPAIR_PULL_IDLE_WINDOWS {
                state.lose_pull(*topic, now);
                return false;
            }
            true
        })
    }

    /// The room's pending buffer takes nothing, so this session's pulls ask
    /// for no window: their claims do not age meanwhile.
    pub(super) fn pull_paused(&self) {
        let session = self.key;
        self.room.change(|state, now| {
            for hold in state.pulls.values_mut() {
                if hold.session == session {
                    hold.last = now;
                }
            }
        });
    }

    /// This session's pull of `topic` ended, if it ran one.
    pub(super) fn release_pull(&self, topic: &RoomScopeId) {
        let session = self.key;
        self.room.change(|state, _| {
            if state
                .pulls
                .get(topic)
                .is_some_and(|hold| hold.session == session)
            {
                state.pulls.remove(topic);
                state.returned = true;
            }
        });
    }

    /// Follows the topic pull claims the room gives back from now on -- a
    /// pull that ended, or one whose session ended with it -- which changes
    /// at each: the heads this session parked behind another session's pull
    /// go ahead then ([`Self::pulls_elsewhere`]). Never closes while this
    /// session lives, which holds the room's sender.
    pub(super) fn claims_returned(&self) -> watch::Receiver<u64> {
        self.room.returned.subscribe()
    }

    /// Webxdc S6r2: the app room topics opened after serial `after`, and the
    /// newest serial, which the session passes next time.
    pub(super) fn lane_requests_after(&self, after: u64) -> (u64, Vec<RoomScopeId>) {
        let state = self.room.lock();
        let topics = state
            .lane_requests
            .iter()
            .filter(|(serial, _)| *serial > after)
            .map(|(_, topic)| *topic)
            .collect();
        (state.lane_request_serial, topics)
    }

    /// The topics other sessions of the room pull now; a stale claim
    /// ([`PullHold::is_stale`]) no longer holds heads back.
    pub(super) fn pulls_elsewhere(&self) -> BTreeSet<RoomScopeId> {
        let now = Instant::now();
        let state = self.room.lock();
        state
            .pulls
            .iter()
            .filter(|(_, hold)| hold.session != self.key && !hold.is_stale(now, &state.sessions))
            .map(|(topic, _)| *topic)
            .collect()
    }

    /// Test-only: counts the encoded bytes of `frame`, read over this
    /// session ([`RepairStats::carrying_frame_bytes`]).
    #[cfg(test)]
    pub(super) fn note_frame(&self, frame: &RoomScopedFrame) {
        let bytes = encode_canonical_body(frame).map_or(0, |body| body.len());
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        let carrying = matches!(
            frame.kind,
            RoomScopedFrameKind::OpsPush { .. } | RoomScopedFrameKind::GossipPush { .. }
        );
        let mut state = self.room.lock();
        if carrying {
            state.stats.carrying_frame_bytes += bytes;
        } else {
            state.stats.other_frame_bytes += bytes;
        }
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

#[cfg(test)]
mod not_held_tests {
    use super::*;

    /// A session of the state, reading every topic, over a test queue.
    fn session(state: &mut RepairState, peer: u8, queue: &WriterQueue) -> SessionKey {
        let key = state.next_session;
        state.next_session += 1;
        state.sessions.insert(
            key,
            RepairPeer {
                peer: AccountId::from_bytes([peer; 32]),
                queue: queue.downgrade(),
                readers: None,
                operations: 0,
                ids: 0,
                srtt: None,
                rttvar: Duration::ZERO,
                backoff: 0,
                outstanding: BTreeMap::new(),
                outstanding_order: VecDeque::new(),
            },
        );
        key
    }

    #[cfg(feature = "scale-lab")]
    #[tokio::test]
    async fn unsolicited_or_other_session_arrivals_are_not_repair_answers() {
        let device = AccountId::from_bytes([0xe1; 32]);
        let room = RoomId::from_bytes([0xe2; 32]);
        let topic = RoomScopeId::from_bytes([0xe3; 32]);
        let (queue, _frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let first = session(&mut state, 31, &queue);
        let second = session(&mut state, 32, &queue);
        state.sessions.get_mut(&first).unwrap().readers = Some(GossipReaders::lab_test_context(
            device,
            room,
            AccountId::from_bytes([31; 32]),
            topic,
        ));
        let now = Instant::now();
        for (marker, wait, arrived) in [(1, true, first), (2, false, second), (3, false, first)] {
            let operation = RoomOperationId::from_bytes([marker; 32]);
            state.want_operation(
                now,
                operation,
                Some(topic),
                false,
                &[first],
                if wait {
                    now + Duration::from_secs(10)
                } else {
                    now
                },
            );
            state.dispatch(now);
            state.arrived(now, arrived, &[operation], &[operation]);
            let records = crate::lab_support::drain_counters_for(&BTreeSet::from([device]));
            let answers = records
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        crate::lab_support::LabCounterEvent::RepairAnswered { .. }
                    )
                })
                .count();
            assert_eq!(answers, usize::from(marker == 3));
        }
    }

    #[cfg(feature = "scale-lab")]
    #[tokio::test]
    async fn admitted_reply_is_counted_before_completed_repair_is_removed() {
        let device = AccountId::from_bytes([0xe5; 32]);
        let room = RoomId::from_bytes([0xe6; 32]);
        let topic = RoomScopeId::from_bytes([0xe7; 32]);
        let operation = RoomOperationId::from_bytes([0xe8; 32]);
        let peer = AccountId::from_bytes([33; 32]);
        let (queue, _frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let session = session(&mut state, 33, &queue);
        state.sessions.get_mut(&session).unwrap().readers =
            Some(GossipReaders::lab_test_context(device, room, peer, topic));
        let now = Instant::now();
        state.want_operation(now, operation, Some(topic), false, &[session], now);
        state.dispatch(now);
        assert!(
            state
                .repairs
                .get(&RepairKey::Operation(operation))
                .unwrap()
                .flight
                .is_some()
        );
        state.admitted(now, &[(None, 0, operation)], Some(peer));
        assert!(!state.repairs.contains_key(&RepairKey::Operation(operation)));
        let records = crate::lab_support::drain_counters_for(&BTreeSet::from([device]));
        assert_eq!(
            records
                .iter()
                .filter(|event| matches!(
                    event,
                    crate::lab_support::LabCounterEvent::RepairAnswered {
                        class: crate::lab_support::LabRepairAnswer::IdsReturned,
                        ids: 1,
                        ..
                    }
                ))
                .count(),
            1
        );
        state.arrived(now, session, &[operation], &[operation]);
        assert!(crate::lab_support::drain_counters_for(&BTreeSet::from([device])).is_empty());
    }

    fn flying(state: &RepairState, key: RepairKey) -> Option<SessionKey> {
        state
            .repairs
            .get(&key)?
            .flight
            .as_ref()
            .map(|flight| flight.session)
    }

    /// P-RANGED-HISTORY D3: a peer that answers it holds a chain only from a
    /// floor above what a range wants ends that range's flight there, is no
    /// candidate of it any more and counts failed, and the next request goes
    /// to another peer at once; past its attempts the range is given up. A
    /// range wanting nothing below the floor is left alone.
    #[tokio::test]
    async fn a_range_below_a_peer_s_floor_goes_to_another_peer() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let first = session(&mut state, 1, &first_queue);
        let second = session(&mut state, 2, &second_queue);
        let chain = LaneChain {
            lane_scope: RoomScopeId::from_bytes([3; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let key = RepairKey::Lane(chain.key());
        let tip = (10, RoomOperationId::from_bytes([10; 32]));
        let upto = (20, RoomOperationId::from_bytes([20; 32]));
        let now = Instant::now();
        let topic = Some(RoomScopeId::from_bytes([5; 32]));
        state.want_lane(
            now,
            chain,
            topic,
            Some(tip),
            upto,
            upto,
            &[first, second],
            now,
        );
        state.dispatch(now);
        assert_eq!(flying(&state, key), Some(first));

        // A floor at the range's next position leaves it alone.
        state.not_held(now, first, chain.key(), 11);
        assert_eq!(flying(&state, key), Some(first));

        state.not_held(now, first, chain.key(), 15);
        state.dispatch(now);
        assert_eq!(flying(&state, key), Some(second), "asked of the other peer");
        let repair = state.repairs.get(&key).expect("the range stays");
        assert!(
            repair
                .candidates
                .iter()
                .all(|candidate| candidate.session != first)
        );
        assert!(repair.failed.contains(&first));
        assert_eq!(repair.attempts, 1);

        for _ in 0..REPAIR_MAX_ATTEMPTS {
            let Some(asked) = flying(&state, key) else {
                break;
            };
            state.not_held(now, asked, chain.key(), 15);
            state.dispatch(now);
        }
        assert!(
            !state.repairs.contains_key(&key),
            "given up past its attempts"
        );
        assert!(state.abandoned.contains_key(&key));
    }

    /// M4: a range of a chain this device stores nothing of lands its page,
    /// and forgets its failed attempts, only when the arrival changes what
    /// this device holds. Another session pushing the named position resets
    /// nothing. R6: the asked session repeating a position held already
    /// lands the page without resetting its attempts, so it does not wait for
    /// a timeout it already answered.
    #[tokio::test]
    async fn only_the_asked_session_s_new_arrival_resets_a_range() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let asked = session(&mut state, 1, &first_queue);
        let other = session(&mut state, 2, &second_queue);
        let chain = LaneChain {
            lane_scope: RoomScopeId::from_bytes([3; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let key = RepairKey::Lane(chain.key());
        let lowest = (5, RoomOperationId::from_bytes([5; 32]));
        let mut now = Instant::now();
        let topic = Some(RoomScopeId::from_bytes([5; 32]));
        state.want_lane(
            now,
            chain,
            topic,
            None,
            lowest,
            lowest,
            &[asked, other],
            now,
        );
        state.dispatch(now);
        assert_eq!(flying(&state, key), Some(asked));
        // One failed attempt.
        now += REPAIR_TIMEOUT_MAX;
        state.expire(now);
        let attempts = state.repairs.get(&key).expect("open").attempts;
        assert_eq!(attempts, 1);
        let on = flying(&state, key).expect("asked again");

        // Another session brings the named position: no landing.
        let bystander = if on == asked { other } else { asked };
        state.arrived(now, bystander, &[lowest.1], &[lowest.1]);
        assert_eq!(flying(&state, key), Some(on), "its flight stays");
        assert_eq!(state.repairs.get(&key).expect("open").attempts, attempts);
        // The asked session repeats a position already held: the page lands,
        // asking the same page once more, and its attempts stay.
        state.arrived(now, on, &[lowest.1], &[]);
        let repair = state.repairs.get(&key).expect("open");
        assert_eq!(repair.attempts, attempts, "no attempt reset");
        assert_eq!(repair.chased, Some(on), "the same page is asked once more");
        assert_eq!(flying(&state, key), Some(on), "asked again at once");
        // The asked session's new arrival lands it and resets its attempts.
        state.arrived(now, on, &[lowest.1], &[lowest.1]);
        assert_eq!(state.repairs.get(&key).expect("open").attempts, 0);
    }

    /// M5: a peer opens ranges of chains only it shows, far past their tips,
    /// and fails them all. Its ranges hold at most
    /// [`REPAIR_OPENER_OPERATIONS`] in flight, so an honest range still flies
    /// beside them; they are asked of its session alone until each is given
    /// up, never of the honest session, whose timeout never backs off.
    #[tokio::test]
    async fn junk_ranges_of_one_peer_cost_only_that_peer() {
        let (attacker_queue, _attacker_frames) = WriterQueue::new_for_test();
        let (honest_queue, _honest_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let attacker = session(&mut state, 1, &attacker_queue);
        let honest = session(&mut state, 2, &honest_queue);
        let topic = Some(RoomScopeId::from_bytes([5; 32]));
        let chain = |marker: u8| LaneChain {
            lane_scope: RoomScopeId::from_bytes([marker; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let tip = (10, RoomOperationId::from_bytes([10; 32]));
        let far = (5_000, RoomOperationId::from_bytes([50; 32]));
        let mut now = Instant::now();
        let junk: Vec<RepairKey> = (20..26)
            .map(|marker| {
                let chain = chain(marker);
                state.want_lane(now, chain, topic, Some(tip), far, far, &[attacker], now);
                RepairKey::Lane(chain.key())
            })
            .collect();
        state.dispatch(now);
        let junk_in_flight: u64 = junk
            .iter()
            .filter_map(|key| state.repairs.get(key)?.flight.as_ref())
            .map(|flight| flight.operations)
            .sum();
        assert!(junk_in_flight <= REPAIR_OPENER_OPERATIONS);
        // An honest range still finds room.
        let honest_chain = chain(30);
        let honest_key = RepairKey::Lane(honest_chain.key());
        state.want_lane(
            now,
            honest_chain,
            topic,
            Some(tip),
            far,
            far,
            &[honest],
            now,
        );
        state.dispatch(now);
        assert_eq!(flying(&state, honest_key), Some(honest));
        state.remove(&honest_key);

        for _ in 0..64 {
            now += REPAIR_TIMEOUT_MAX;
            state.expire(now);
            for key in &junk {
                assert_ne!(
                    flying(&state, *key),
                    Some(honest),
                    "a junk range is never asked of the honest session"
                );
            }
        }
        assert!(junk.iter().all(|key| !state.repairs.contains_key(key)));
        assert!(junk.iter().all(|key| state.abandoned.contains_key(key)));
        assert_eq!(state.sessions.get(&honest).expect("live").backoff, 0);
    }

    /// R1: the M5 opener belongs to the attacker's account, not one session.
    /// Closing the session that opened a junk range neither asks it of the
    /// honest peer nor drops it while another session of that account lives;
    /// once none is left, the range is dropped rather than handed to the
    /// honest peer.
    #[tokio::test]
    async fn closing_the_opener_session_keeps_its_ranges_off_the_honest_peer() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let (honest_queue, _honest_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let attacker = session(&mut state, 1, &first_queue);
        let honest = session(&mut state, 2, &honest_queue);
        let topic = Some(RoomScopeId::from_bytes([5; 32]));
        let chain = LaneChain {
            lane_scope: RoomScopeId::from_bytes([6; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let key = RepairKey::Lane(chain.key());
        let tip = (10, RoomOperationId::from_bytes([10; 32]));
        let far = (5_000, RoomOperationId::from_bytes([50; 32]));
        let now = Instant::now();
        state.want_lane(now, chain, topic, Some(tip), far, far, &[attacker], now);
        state.dispatch(now);
        assert_eq!(flying(&state, key), Some(attacker));

        // Another session of the same account takes it over, never the
        // honest peer.
        let attacker_again = session(&mut state, 1, &second_queue);
        state.leave(now, attacker);
        assert_eq!(flying(&state, key), Some(attacker_again));
        assert_ne!(flying(&state, key), Some(honest));

        // No session of the opener's account left: the range is dropped.
        state.leave(now, attacker_again);
        assert!(!state.repairs.contains_key(&key));
        assert_eq!(state.sessions.get(&honest).expect("live").backoff, 0);
    }

    /// L6: the gap a pending operation waits for is stored after its chain's
    /// tip was read, and its landing reported before the range opened. The
    /// range finds the gap stored once open and closes, instead of asking for
    /// what is held until it is given up.
    #[tokio::test]
    async fn a_range_for_a_gap_filled_meanwhile_closes() {
        let dir = tempfile::tempdir().expect("a store directory");
        let store = Store::open(Some(dir.path())).expect("open a store");
        let (queue, _frames) = WriterQueue::new_for_test();
        let repairs = Repairs::default();
        let room_id = RoomId::from_bytes([1; 32]);
        let session = repairs.join(room_id, AccountId::from_bytes([2; 32]), &queue, None);
        let gap = ScopedLaneGap {
            scope: super::super::authoring::writer_scope(
                room_id,
                hub_core::ids::RoomChannelId::from_bytes([3; 32]),
                AccountId::from_bytes([4; 32]),
                RoomOperationId::from_bytes([5; 32]),
            ),
            device_id: DeviceId::from_bytes([6; 32]),
            device_generation: 1,
            seq: 3,
            operation_id: RoomOperationId::from_bytes([7; 32]),
        };
        // Its chain's tip reads as nothing stored; the gap is stored by the
        // time the range opened.
        session
            .want_lanes_checked(&store, &[&gap], |_| true, |_| false, |_, _| Ok(true))
            .expect("want the gap");
        assert_eq!(repairs.stats(room_id).opened, 1, "the range opened");
        assert!(
            repairs.room(room_id).lock().repairs.is_empty(),
            "and closed at once"
        );
    }

    /// L7: a repair nobody advertised goes to one of the equally loaded
    /// sessions at random, never always the same one, so a peer that is
    /// first in the room's order cannot take every such request.
    #[tokio::test]
    async fn a_repair_with_no_candidate_goes_to_a_random_equal_session() {
        let queues: Vec<_> = (0..4).map(|_| WriterQueue::new_for_test()).collect();
        let mut state = RepairState::default();
        for (index, (queue, _)) in queues.iter().enumerate() {
            session(&mut state, u8::try_from(index).unwrap() + 1, queue);
        }
        let now = Instant::now();
        let operation = RoomOperationId::from_bytes([9; 32]);
        let topic = Some(RoomScopeId::from_bytes([5; 32]));
        state.want_operation(now, operation, topic, false, &[], now + REPAIR_TIMEOUT_MAX);
        let repair = state
            .repairs
            .get(&RepairKey::Operation(operation))
            .expect("open");
        let chosen: BTreeSet<SessionKey> =
            (0..64).filter_map(|_| state.choose(repair, None)).collect();
        assert!(chosen.len() > 1, "always the same session: {chosen:?}");
    }

    /// M6: one neighbour announcing operations nobody holds opens no repair:
    /// the backstop needs a second announcer. Two announcers open one, and
    /// the backstop's repairs never take more than their quarter of the
    /// room's.
    #[tokio::test]
    async fn one_announcer_alone_opens_no_backstop_repair() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let first = session(&mut state, 1, &first_queue);
        let second = session(&mut state, 2, &second_queue);
        let liar = AccountId::from_bytes([1; 32]);
        let honest = AccountId::from_bytes([2; 32]);
        let topic = RoomScopeId::from_bytes([5; 32]);
        let now = Instant::now();
        let operation = |index: u32| {
            let mut bytes = [0xab; 32];
            bytes[..4].copy_from_slice(&index.to_be_bytes());
            RoomOperationId::from_bytes(bytes)
        };
        for index in 0..u32::try_from(REPAIR_MAX_REPAIRS).unwrap() {
            state.want_announced(now, operation(index), topic, false, &[liar], &[first]);
        }
        assert!(state.repairs.is_empty(), "one announcer opens nothing");
        for index in 0..u32::try_from(REPAIR_MAX_REPAIRS).unwrap() {
            state.want_announced(
                now,
                operation(index),
                topic,
                false,
                &[liar, honest],
                &[first, second],
            );
        }
        assert_eq!(state.repairs.len(), REPAIR_ANNOUNCED_REPAIRS);
    }

    /// R2: with one neighbour reading the topic, one announcer opens the
    /// backstop; and once one of two announcers has no session left, the
    /// remaining one is enough.
    #[tokio::test]
    async fn one_announcer_opens_when_alone_or_the_other_is_gone() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let liar = AccountId::from_bytes([1; 32]);
        let honest = AccountId::from_bytes([2; 32]);
        let topic = RoomScopeId::from_bytes([5; 32]);
        let now = Instant::now();
        let operation = |index: u32| {
            let mut bytes = [0xac; 32];
            bytes[..4].copy_from_slice(&index.to_be_bytes());
            RoomOperationId::from_bytes(bytes)
        };
        // One neighbour: its one announcement is enough.
        let mut solo = RepairState::default();
        let only = session(&mut solo, 1, &first_queue);
        solo.want_announced(now, operation(1), topic, false, &[liar], &[only]);
        assert_eq!(solo.repairs.len(), 1, "one neighbour needs one announcer");

        // Two neighbours still need a second announcer when only one
        // announced.
        let mut state = RepairState::default();
        let first = session(&mut state, 1, &first_queue);
        let _other = session(&mut state, 2, &second_queue);
        state.want_announced(now, operation(2), topic, false, &[liar], &[first]);
        assert!(state.repairs.is_empty(), "a second announcer is needed");
        // The second announced, but its session is gone: one is enough.
        state.want_announced(now, operation(3), topic, false, &[liar, honest], &[first]);
        assert_eq!(state.repairs.len(), 1, "the remaining announcer is enough");
    }

    /// R8: the backstop asks the first announcer's sessions before the
    /// second's, whatever the room's session order.
    #[test]
    fn the_backstop_asks_the_first_announcer_then_the_second() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let first = session(&mut state, 1, &first_queue);
        let second = session(&mut state, 2, &second_queue);
        let ordered = announcer_sessions(
            &state.sessions,
            &[
                AccountId::from_bytes([2; 32]),
                AccountId::from_bytes([1; 32]),
            ],
        );
        assert_eq!(ordered, vec![second, first]);
    }

    /// G2: account X opens far-ahead ranges and account Y shows the same
    /// chains. Only their sessions are asked, never an honest session that
    /// did not show the gap, and each flight and open is charged to the
    /// account of the session actually asked. A range is given up only after
    /// its attempts; an honest peer that shows the gap later opens it again.
    #[tokio::test]
    async fn a_range_is_asked_only_of_its_advertisers_and_charges_the_asked_account() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let (honest_queue, _honest_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let first = session(&mut state, 1, &first_queue);
        let second = session(&mut state, 2, &second_queue);
        let honest = session(&mut state, 3, &honest_queue);
        let first_account = AccountId::from_bytes([1; 32]);
        let second_account = AccountId::from_bytes([2; 32]);
        let topic = Some(RoomScopeId::from_bytes([5; 32]));
        let tip = (10, RoomOperationId::from_bytes([10; 32]));
        let far = (5_000, RoomOperationId::from_bytes([50; 32]));
        let chain = |marker: u8| LaneChain {
            lane_scope: RoomScopeId::from_bytes([marker; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let mut now = Instant::now();
        let keys: Vec<RepairKey> = (20..25)
            .map(|marker| {
                let chain = chain(marker);
                state.want_lane(
                    now,
                    chain,
                    topic,
                    Some(tip),
                    far,
                    far,
                    &[first, second],
                    now,
                );
                RepairKey::Lane(chain.key())
            })
            .collect();
        state.dispatch(now);
        for key in &keys {
            let Some(flight) = state
                .repairs
                .get(key)
                .and_then(|repair| repair.flight.as_ref())
            else {
                continue;
            };
            assert_ne!(flight.session, honest, "the honest session was asked");
            let asked = if flight.session == first {
                first_account
            } else {
                second_account
            };
            assert_eq!(flight.opener, Some(asked), "the asked account is charged");
            let usage = state
                .openers
                .get(&asked)
                .expect("the asked account's budget");
            assert!(usage.operations <= REPAIR_OPENER_OPERATIONS);
            assert!(usage.opened > 0, "the open is charged to the asked account");
        }
        assert!(
            keys.iter()
                .any(|key| state.repairs.get(key).is_some_and(|r| r.flight.is_none())),
            "the per-account budget left a range waiting"
        );

        // X and Y each fail their turn; the range is given up only after its
        // attempts, and the honest session is never asked meanwhile.
        for _ in 0..64 {
            now += REPAIR_TIMEOUT_MAX;
            state.expire(now);
            for key in &keys {
                assert_ne!(flying(&state, *key), Some(honest));
            }
        }
        for key in &keys {
            assert!(!state.repairs.contains_key(key), "{key:?} still open");
            assert!(state.abandoned.contains_key(key), "{key:?} not given up");
        }

        // A peer that shows the gap later opens it again.
        let chain = chain(20);
        state.want_lane(now, chain, topic, Some(tip), far, far, &[honest], now);
        assert!(
            state.repairs.contains_key(&RepairKey::Lane(chain.key())),
            "the honest advertiser did not reopen the range"
        );
    }

    /// G2: an account whose own junk ranges fill its open and flight budgets
    /// does not block a real range it co-advertises while the honest
    /// co-advertiser still has budget.
    #[tokio::test]
    async fn a_junk_filled_advertiser_does_not_block_a_real_range() {
        let (junk_queue, _junk_frames) = WriterQueue::new_for_test();
        let (honest_queue, _honest_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let junk = session(&mut state, 1, &junk_queue);
        let honest = session(&mut state, 2, &honest_queue);
        let junk_account = AccountId::from_bytes([1; 32]);
        let honest_account = AccountId::from_bytes([2; 32]);
        let topic = Some(RoomScopeId::from_bytes([5; 32]));
        let tip = (10, RoomOperationId::from_bytes([10; 32]));
        let far = (5_000, RoomOperationId::from_bytes([50; 32]));
        let chain = |marker: u8| LaneChain {
            lane_scope: RoomScopeId::from_bytes([marker; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let now = Instant::now();
        // Two junk ranges fill the junk account's flight budget (2 × 64).
        for marker in [30, 31] {
            state.want_lane(now, chain(marker), topic, Some(tip), far, far, &[junk], now);
        }
        state.dispatch(now);
        assert_eq!(
            state
                .openers
                .get(&junk_account)
                .map_or(0, |usage| usage.operations),
            REPAIR_OPENER_OPERATIONS
        );
        // Its open budget is full too.
        state.openers.entry(junk_account).or_default().opened = REPAIR_OPENER_OPENS;

        let real = chain(32);
        state.want_lane(now, real, topic, Some(tip), far, far, &[junk, honest], now);
        state.dispatch(now);
        assert_eq!(
            flying(&state, RepairKey::Lane(real.key())),
            Some(honest),
            "the honest co-advertiser was not asked"
        );
        let usage = state
            .openers
            .get(&honest_account)
            .expect("the honest budget");
        assert_eq!(usage.opened, 1);
        assert!(usage.operations <= REPAIR_OPENER_OPERATIONS);
        assert_eq!(
            state
                .openers
                .get(&junk_account)
                .map_or(0, |usage| usage.operations),
            REPAIR_OPENER_OPERATIONS,
            "the junk range was charged again"
        );
    }

    /// G1: one honest advertiser that drops the first answer and answers the
    /// second ask completes the range; the range keeps its attempt budget and
    /// is not given up into a hold after a single timeout.
    #[tokio::test]
    async fn a_lone_advertiser_answers_its_second_ask() {
        let (queue, _frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let advertiser = session(&mut state, 1, &queue);
        let account = AccountId::from_bytes([1; 32]);
        let chain = LaneChain {
            lane_scope: RoomScopeId::from_bytes([6; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let key = RepairKey::Lane(chain.key());
        let lowest = (5, RoomOperationId::from_bytes([5; 32]));
        let mut now = Instant::now();
        state.want_lane(
            now,
            chain,
            Some(RoomScopeId::from_bytes([5; 32])),
            None,
            lowest,
            lowest,
            &[advertiser],
            now,
        );
        state.dispatch(now);
        assert_eq!(flying(&state, key), Some(advertiser));

        // The first ask goes unanswered: one attempt, still no hold.
        now += REPAIR_TIMEOUT_MAX;
        state.expire(now);
        assert_eq!(
            state.repairs.get(&key).expect("open").attempts,
            1,
            "one timeout, one attempt"
        );
        assert!(!state.abandoned.contains_key(&key), "given up too early");
        assert_eq!(flying(&state, key), Some(advertiser), "asked again");

        // The second ask is answered: the range completes at once.
        state.admitted(
            now,
            &[(Some(chain.key()), lowest.0, lowest.1)],
            Some(account),
        );
        assert!(!state.repairs.contains_key(&key), "the range completed");
        assert!(!state.abandoned.contains_key(&key));
    }

    /// F3: a two-member Space whose other member has two devices has one
    /// reader account, so its one announcement is enough.
    #[test]
    fn one_account_with_two_devices_needs_one_announcer() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let first = session(&mut state, 1, &first_queue);
        let second = session(&mut state, 1, &second_queue);
        let announcer = AccountId::from_bytes([1; 32]);
        let topic = RoomScopeId::from_bytes([5; 32]);
        let operation = RoomOperationId::from_bytes([0xad; 32]);
        state.want_announced(
            Instant::now(),
            operation,
            topic,
            false,
            &[announcer],
            &[first, second],
        );
        assert_eq!(state.repairs.len(), 1, "one reader account is enough");
    }

    /// G5: when every session of the only announcer has ended, one announcer
    /// is enough even with two reader accounts.
    #[test]
    fn one_announcer_whose_sessions_ended_is_enough() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let _first = session(&mut state, 1, &first_queue);
        let _second = session(&mut state, 2, &second_queue);
        let announcer = AccountId::from_bytes([3; 32]);
        let topic = RoomScopeId::from_bytes([5; 32]);
        let operation = RoomOperationId::from_bytes([0xae; 32]);
        state.want_announced(Instant::now(), operation, topic, false, &[announcer], &[]);
        assert_eq!(
            state.repairs.len(),
            1,
            "one announcer with no session left is enough"
        );
    }

    /// M1: a floor answer counts only from the session the range's flight is
    /// on. Another session's, however often repeated, and the asked
    /// session's second answer leave the range, its flight and its attempts
    /// alone.
    #[tokio::test]
    async fn an_unsolicited_floor_answer_spends_no_attempt() {
        let (first_queue, _first_frames) = WriterQueue::new_for_test();
        let (second_queue, _second_frames) = WriterQueue::new_for_test();
        let (third_queue, _third_frames) = WriterQueue::new_for_test();
        let mut state = RepairState::default();
        let first = session(&mut state, 1, &first_queue);
        let second = session(&mut state, 2, &second_queue);
        let attacker = session(&mut state, 3, &third_queue);
        let chain = LaneChain {
            lane_scope: RoomScopeId::from_bytes([3; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
        };
        let key = RepairKey::Lane(chain.key());
        let tip = (10, RoomOperationId::from_bytes([10; 32]));
        let upto = (20, RoomOperationId::from_bytes([20; 32]));
        let now = Instant::now();
        let topic = Some(RoomScopeId::from_bytes([5; 32]));
        state.want_lane(
            now,
            chain,
            topic,
            Some(tip),
            upto,
            upto,
            &[first, second],
            now,
        );
        state.dispatch(now);
        assert_eq!(flying(&state, key), Some(first));

        for _ in 0..=REPAIR_MAX_ATTEMPTS * 4 {
            state.not_held(now, attacker, chain.key(), 15);
            state.not_held(now, second, chain.key(), 15);
            state.dispatch(now);
        }
        let repair = state.repairs.get(&key).expect("the range stays open");
        assert_eq!(repair.attempts, 0, "no attempt spent");
        assert!(repair.failed.is_empty());
        assert_eq!(flying(&state, key), Some(first), "its flight stays");

        // The asked session's answer moves the range on, once.
        state.not_held(now, first, chain.key(), 15);
        state.dispatch(now);
        assert_eq!(flying(&state, key), Some(second));
        state.not_held(now, first, chain.key(), 15);
        let repair = state.repairs.get(&key).expect("the range stays open");
        assert_eq!(repair.attempts, 1, "a repeated answer counts nothing");
        assert_eq!(flying(&state, key), Some(second));
    }
}
