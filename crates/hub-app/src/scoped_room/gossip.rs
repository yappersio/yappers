//! ADR 0055 plan slices M11c and M11d (owner decisions 36-38): live fan-out
//! for a scoped Space, run by one gossip driver per room over the sessions
//! decision 24's runtime already keeps. It is the only live fan-out: every
//! session registers with its room's driver (`super::sync`'s step 6), and
//! nothing else pushes an admission to a peer.
//!
//! ## The driver
//!
//! Each room gets one driver task, owned by the registry
//! (`super::registry::ScopedRoomRuntime::gossip_room`) and started by the
//! room's first session. It owns one [`RoomGossipCore`] -- `hub_net`'s pure
//! PlumTree core, one tree per topic: the Space's governance scope, or one
//! channel with its writer lanes -- is the one subscriber of the room's
//! admission broadcast, receives the gossip frames sessions hand it over a
//! bounded channel, drives the core's timers and its own on tokio time, so a
//! paused test clock drives them too, and sends what the core asks for as
//! frames through each session's own writer queue. A session registers only
//! a weak handle to that queue: the session's end still ends its writer
//! task, and a handle that no longer upgrades counts as that session's end.
//! Sessions register, and unregister when dropped, through state the driver
//! applies before anything else it handles, so a session's registration
//! always precedes whatever its frames cause. The task holds the app weakly
//! too, and ends once the app and every session of the room are gone.
//!
//! A topic's neighbours are the live sessions whose peer may read it, by
//! this device's own state and the rule every heads round already follows
//! (`super::sync::visible_scopes_for_peer`). They are recomputed when a
//! session registers, when a Space-scope or channel-authority-scope
//! operation is admitted -- a membership, a denial, a channel or an access
//! grant, so a removed member leaves every topic in the admitting step --
//! and when the driver falls behind the broadcast, never otherwise. A topic a
//! peer loses is withheld from its sessions' writer queues then and there:
//! what they still hold of it is dropped, however it was queued (test round
//! 1, N2, `super::writer`'s module doc, "Authority loss"). A peer
//! whose visible scopes grow gets an immediate heads round (plan slice S16):
//! most commonly a channel it was just granted, whose history it then reads
//! at once instead of at its next anti-entropy round. Voice presence (plan
//! slice V4, `super::voice_presence`) forwards a voice channel's states to
//! the same neighbours ([`GossipReaders`]), and every session follows the
//! topics its own peer gains while it runs ([`PeerTopicsWatch`], plan slice
//! S44e), so what its voice and online presence parts send as it starts
//! also reaches a peer that may read their topics only later.
//!
//! ## What the core is fed
//!
//! The broadcast names how each operation was admitted
//! (`super::registry::ScopedAdmissionPath`). One authored here, or the
//! joiner's acceptance the issuer of a join exchange admitted, starts a
//! broadcast; one that arrived by eager push is forwarded as it was
//! received; one released from the pending buffer is forwarded with the
//! sender and round [`GossipSeen`] remembered from its push, if it arrived
//! by one. A push from a peer that is no neighbour of its topic -- one whose
//! session ended since -- is broadcast from here instead, so it still
//! spreads. A pulled
//! operation is never re-broadcast (see "Pulled operations"). The core
//! therefore only ever forwards what this device admitted.
//!
//! ## Pulled operations
//!
//! An operation pulled through anti-entropy never enters a tree (decision
//! 38), so nothing would tell the room's other peers of it before their own
//! next heads round. Instead, once an admission of pulled operations grows
//! what this device holds -- an `OpsPush` answering a `WantOps`, an import,
//! or an operation released from the pending buffer that did not arrive by
//! eager push -- the driver sends the Heads of every scope they grew to
//! every other registered peer that may read it, and that peer asks for
//! what it lacks with `WantOps`, as on any heads round. A scope's first such
//! admission starts a [`GOSSIP_PULL_NUDGE_DELAY`] (250 ms) wait, and every
//! one until it ends joins the same nudge; a scope is nudged at most once
//! per [`GOSSIP_PULL_NUDGE_WINDOW`] (5 s), a later admission waiting for the
//! window to end. A peer known to hold every operation a scope's nudge
//! answers -- one pulled from it, pushed by it or announced by it -- is left
//! out of that scope's Heads. The Heads travel on the control class.
//!
//! Plan slice P1 keeps the pull path from racing gossip and from feeding
//! itself. Heads a peer sends unprompted, outside the session's opening
//! round and the digest exchanges (`super::sync`'s step 5), are taken for a
//! nudge: what a session asks for on them, and what those operations still
//! miss, is noted for [`GOSSIP_PULL_NUDGE_WINDOW`], and an admission of any
//! of it within the window nudges nobody, so a nudge never sets off
//! another; the rest of the room hears of such an operation at its next
//! digest round. And no heads round, digest mismatch, nudge or missing
//! reference asks for an operation gossip is bringing: one a session is
//! admitting from a push, or one a neighbour announced within
//! [`GOSSIP_ANNOUNCED_GRACE`] (1.5 s), which the core grafts. Once the grace
//! has passed without it arriving, the next round asks for it, so the pull
//! path still recovers whatever gossip loses.
//!
//! ## Heads digests
//!
//! A session's anti-entropy round sends one digest per topic (plan slice
//! M11e, `super::sync`'s step 5) rather than one Heads frame per scope. A
//! topic's digest ([`super::sync::topic_heads_digest`]) is read from the
//! heads the store indexes, never from its operations, and the room caches
//! it by topic, shared by the driver and every session, so an idle room
//! computes each digest once however many sessions send or compare it. The
//! driver drops a topic's digest the moment it takes an admission in the
//! topic off the broadcast, before anything else it does with it, and every
//! digest when it falls behind the broadcast. A digest computed from the
//! store while an admission was dropped is never cached. Between an
//! admission's commit and the driver taking it, a cached digest may be one
//! admission old; the next round, or the peer's request, catches up.
//!
//! ## Duplicates before verification
//!
//! [`GossipSeen`], one per room and shared by the driver and the room's
//! sessions, keeps a verdict for up to 8 Ki operation ids -- in flight,
//! pending, admitted or rejected -- the least recently used leaving first,
//! and none past [`ROOM_GOSSIP_DUPLICATE_WINDOW`] since it was last used: a
//! verdict older than that prunes nobody, and the store answers for it. What
//! anti-entropy pulled is not entered, only an entry already there updated,
//! and the table empties when the room's driver ends. A
//! session consults it, then the store, for every pushed operation before
//! any signature is verified and before the room lock is taken: a known one
//! is never admitted again, and is reported to the core as a duplicate,
//! which prunes its sender from the tree, only within the core's window
//! ([`ROOM_GOSSIP_DUPLICATE_WINDOW`], 90 s) after it was admitted here; a
//! second copy of an operation another session is still admitting is handed
//! to the driver, which reports it once that copy is admitted, within
//! [`GOSSIP_VERDICT_WAIT`] -- no session ever waits on another's admission
//! while it could be reading. Admission's own duplicate check stays as the
//! backstop. The driver consults the same table, then the store, before an
//! announcement reaches the core, so nothing this device holds, pending
//! included, is ever grafted. A pull response is sorted the same way before
//! it reaches admission (plan slice P1,
//! [`SessionGossip::unknown_operations`]): whatever the store holds or a
//! session is admitting is dropped. An id admission rejected is not: the
//! rejected copy may have been a forgery, and the pull path is what recovers
//! the genuine one. Nor is one the pending buffer holds, whose admission
//! retries the buffer.
//!
//! ## Frames
//!
//! A push travels as a `GossipPush` on the writer queue's live class
//! (`super::writer`), stamped with its deadline; one the queue refuses, or
//! drops past its deadline, is announced to the same peer instead, so it
//! grafts what it lacks. Announcements, grafts, prunes and pull nudges
//! travel on the control class, which coalesces them. A graft for an
//! operation the core no longer caches is answered from the store, the way a
//! `WantOps` is. A gossip frame on a topic its sender may not read is
//! dropped silently. A session hands the driver the gossip frames it reads
//! without waiting: one the driver's full inbox cannot take is dropped, as
//! the live path may drop anything; grafts and anti-entropy recover it.
//!
//! ## Held content and channel objects (ADR 0055 plan slice S46g)
//!
//! The core takes every operation this device newly stores that it shows or
//! that has no effect; writer-lane content its index holds back -- on an
//! epoch not announced yet, or at a position its chain's profile holds --
//! travels by anti-entropy alone (the S46 design's section 6.1). What
//! admission refuses is never stored, so never pushed. A push carries an
//! operation's channel object only to a peer that reads its publication:
//! a reader whose history of the channel starts at a grant anchor is never
//! sent the object of a publication created before it
//! (`super::objects::ObjectEntitlement`).
//!
//! ## Congested peers and lagging devices (SYNC-ROBUST)
//!
//! Live delivery is best-effort; completeness comes from pull. So nothing
//! here waits on a slow peer or ends its session:
//!
//! - A peer whose pushes wait past its writer queue's soft budget is
//!   congested: it hears of further operations by announcement only until
//!   its pushes have drained, and grafts what it lacks. A graft's answer is
//!   pushed to it all the same.
//! - A device whose own admissions lag -- [`GOSSIP_LEAF_BACKLOG`] of them
//!   waiting for the driver, or the broadcast outrunning it -- becomes a
//!   leaf for [`GOSSIP_LEAF_HOLD`]: it announces what it would forward
//!   rather than pushing it, so the trees route around it. Its own
//!   operations it still pushes, and it still fetches what is announced to
//!   it: a graft naming an operation waits [`GOSSIP_LEAF_GRAFT_DELAY`] first
//!   ([`GOSSIP_DEFERRED_GRAFTS`] at most), in case a push already in its
//!   backlog brings the operation, and goes out only if it still lacks it.
//!   Only eager forwarding stops.
//! - An announcement from a neighbour the tree holds eager
//!   (`RoomGossipCore::is_eager`) means that neighbour chose not to push --
//!   it is a leaf, or congested toward this device -- so its operation is
//!   grafted at once rather than after the core's graft timeout (PB-D); an
//!   announcement from a lazy neighbour keeps the timeout, as the eager copy
//!   usually arrives first. A graft of an operation from one announcer
//!   goes out again only after [`GOSSIP_REGRAFT_BACKOFF`] ([`RecentGrafts`]):
//!   a new announcement of it from there past that means the answer did not
//!   come -- refused toward a congested device -- and it is asked again.
//! - An operation announced to this device and still missing once
//!   [`GOSSIP_ANNOUNCED_GRACE`] has passed goes to the room's repairs, its
//!   announcers asked first ([`AnnouncedMissing`]): the tail of a burst shows
//!   no gap in any chain, so nothing else asks for it before the next digest
//!   round. One whose announcer's sessions all ended goes at once: no graft
//!   of it can be answered there any more. Announcements are unsigned, so
//!   one neighbour holds at most [`GOSSIP_ANNOUNCED_SHARE`] of what waits,
//!   and the repairs open a request for one only when two neighbours
//!   announced it.
//!
//! The session runtime rotates no session of a room whose device lags
//! ([`ScopedGossipRoom::is_leaf`]): overload changes rates, never topology.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, VecDeque, btree_map, hash_map},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId, RoomScopeId},
    limits::{
        ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS, ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH,
        ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS,
    },
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedGossipAnnouncement,
        RoomScopedGossipAnnouncements, RoomScopedGossipPushEntries, RoomScopedGossipPushEntry,
        RoomScopedHeadsDigest, RoomScopedObjectBatch, RoomScopedObjectPush,
        derive_room_scoped_gossip_topic,
    },
    wire::WireVersion,
};
use hub_net::{
    ROOM_GOSSIP_DUPLICATE_WINDOW, ROOM_GOSSIP_GRAFT_RETRY, ROOM_GOSSIP_GRAFT_TIMEOUT,
    RoomGossipAction, RoomGossipAnnouncement, RoomGossipCore, RoomGossipTimer,
};
use hub_store::Store;
use tokio::sync::{Notify, broadcast, mpsc, watch};

use crate::HubApp;

use super::{
    ScopedRoomError,
    admission::{ScopedAdmissionRejectReason, ScopedAdmissionReport},
    authoring, governance, index, objects,
    registry::{ScopedAdmissionPath, ScopedLiveAdmission},
    sync::{self, ScopedSyncError, WeakWriterQueue, WriterQueue},
};

/// Operation ids one room's [`GossipSeen`] keeps a verdict for (8 Ki): more
/// than a busy room admits within [`ROOM_GOSSIP_DUPLICATE_WINDOW`].
const GOSSIP_SEEN_CAPACITY: usize = 8 * 1024;

/// Bound on the channel a room's sessions hand the driver their gossip
/// frames over; a frame the full channel cannot take is dropped, never
/// waited for (see the module doc's "Frames").
const GOSSIP_EVENT_CAPACITY: usize = 256;

/// How long the driver keeps a second copy of a pushed operation another
/// session was still admitting, waiting for that copy's verdict. Past it the
/// second copy is dropped unreported, which costs at most one prune.
const GOSSIP_VERDICT_WAIT: Duration = Duration::from_secs(5);

/// How long the driver gathers the scopes pulled operations grew before it
/// nudges the room's other sessions with their Heads (see the module doc's
/// "Pulled operations").
const GOSSIP_PULL_NUDGE_DELAY: Duration = Duration::from_millis(250);

/// Plan slice P1: the driver nudges a scope at most once per window, and an
/// operation this device asked a peer for on that peer's nudge leads to no
/// nudge of its own when admitted within one (see the module doc's "Pulled
/// operations").
const GOSSIP_PULL_NUDGE_WINDOW: Duration = Duration::from_secs(5);

/// Plan slice P1: how long after a neighbour first announced an operation
/// the pull path leaves it to the graft the announcement starts (see the
/// module doc's "Pulled operations"). SYNC-ROBUST (PB-D): the core grafts an
/// announcer [`ROOM_GOSSIP_GRAFT_TIMEOUT`] (80 ms) after its announcement
/// and the next one [`ROOM_GOSSIP_GRAFT_RETRY`] (200 ms) later; a leaf sends
/// each [`GOSSIP_LEAF_GRAFT_DELAY`] later still. The grace covers both
/// grafts of a leaf, 530 ms, and the second one's answer -- a round trip
/// and an admission -- with room to spare, so the pull path never races a
/// graft that is still on its way.
pub(super) const GOSSIP_ANNOUNCED_GRACE: Duration = Duration::from_millis(1_500);

const _: () = assert!(
    GOSSIP_LEAF_GRAFT_DELAY.as_millis()
        + ROOM_GOSSIP_GRAFT_TIMEOUT.as_millis()
        + ROOM_GOSSIP_GRAFT_RETRY.as_millis()
        + ROOM_GOSSIP_GRAFT_RETRY.as_millis()
        <= GOSSIP_ANNOUNCED_GRACE.as_millis()
);

/// Plan slice P1: operation ids one room keeps its neighbours'
/// announcements of, and ids it keeps asked for on a nudge -- the core's
/// own bound on ids only announced.
const GOSSIP_RECENT_CAPACITY: usize = 4_096;

/// SYNC-ROBUST: how many admissions may wait for the driver on the room's
/// broadcast (an eighth of it) before this device counts as lagging and
/// becomes a leaf (see the module doc's "Congested peers and lagging
/// devices").
const GOSSIP_LEAF_BACKLOG: usize = 32;

/// SYNC-ROBUST: how long a device stays a leaf after it last lagged: long
/// enough that the trees settle around it rather than flapping.
const GOSSIP_LEAF_HOLD: Duration = Duration::from_secs(5);

/// SYNC-ROBUST: how much later than the core asks a leaf sends a graft
/// naming an operation, on top of the core's own
/// [`ROOM_GOSSIP_GRAFT_TIMEOUT`]: long enough for a push already waiting in
/// its sessions' backlog to be taken, short enough that both grafts of a
/// leaf and the second one's answer still fit in the
/// [`GOSSIP_ANNOUNCED_GRACE`] after which the pull path asks.
const GOSSIP_LEAF_GRAFT_DELAY: Duration = Duration::from_millis(250);

/// SYNC-ROBUST (PB-D): how long after a graft of an operation from one
/// announcer another graft of it from there may go out: past the core's own
/// timer graft of it ([`ROOM_GOSSIP_GRAFT_TIMEOUT`] after the announcement),
/// which it suppresses, and past the next announcer's turn
/// ([`ROOM_GOSSIP_GRAFT_RETRY`] later), so only an answer that did not come
/// is asked again.
const GOSSIP_REGRAFT_BACKOFF: Duration = Duration::from_millis(500);

const _: () = assert!(
    GOSSIP_REGRAFT_BACKOFF.as_millis()
        >= ROOM_GOSSIP_GRAFT_TIMEOUT.as_millis() + ROOM_GOSSIP_GRAFT_RETRY.as_millis()
);

/// SYNC-ROBUST: the most grafts a leaf keeps deferred, the oldest leaving
/// first; the pull path asks for what a dropped one named.
const GOSSIP_DEFERRED_GRAFTS: usize = 1_024;

/// Tells apart the sessions one peer holds with this device at once: a
/// double dial settling, or a session replacing one that is still ending.
static NEXT_GOSSIP_SESSION: AtomicU64 = AtomicU64::new(0);

/// Operation bodies the driver holds while it performs the core's actions,
/// by id.
type InHand = HashMap<RoomOperationId, SignedRoomScopedOperation>;

/// The peer an operation first arrived from by eager push, and the round it
/// was pushed at.
#[derive(Clone, Copy, Debug)]
struct GossipArrival {
    from: AccountId,
    round: u16,
}

/// What one room's [`GossipSeen`] holds for an operation id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SeenState {
    /// A session is admitting a pushed copy right now.
    InFlight,
    /// Admission left it in the pending buffer.
    Pending,
    /// Admitted here, at `at` on the tokio clock.
    Admitted { at: Instant },
    /// Admission rejected it.
    Rejected,
}

#[derive(Debug)]
struct SeenEntry {
    state: SeenState,
    /// The first eager push it arrived by, if any.
    arrival: Option<GossipArrival>,
    /// Its key in [`GossipSeen::uses`].
    last_use: u64,
    /// When it was last used.
    used_at: Instant,
}

/// One room's duplicate table (see the module doc): a verdict for every
/// operation id it was told of, at most [`GOSSIP_SEEN_CAPACITY`] of them, the
/// least recently used leaving first, and none unused for
/// [`ROOM_GOSSIP_DUPLICATE_WINDOW`].
#[derive(Debug, Default)]
struct GossipSeen {
    entries: HashMap<RoomOperationId, SeenEntry>,
    /// Every entry's id by its last use, oldest first.
    uses: BTreeMap<u64, RoomOperationId>,
    next_use: u64,
}

impl GossipSeen {
    /// `operation`'s state at `now`, which counts as a use.
    fn state(&mut self, operation: RoomOperationId, now: Instant) -> Option<SeenState> {
        self.age(now);
        let entry = self.entries.get_mut(&operation)?;
        self.uses.remove(&entry.last_use);
        entry.last_use = self.next_use;
        entry.used_at = now;
        self.uses.insert(self.next_use, operation);
        self.next_use += 1;
        Some(entry.state)
    }

    /// Forgets, oldest first, the entries unused for
    /// [`ROOM_GOSSIP_DUPLICATE_WINDOW`] at `now`.
    fn age(&mut self, now: Instant) {
        while let Some((&last_use, oldest)) = self.uses.first_key_value()
            && self
                .entries
                .get(oldest)
                .is_none_or(|entry| !within_duplicate_window(now, entry.used_at))
        {
            if let Some(oldest) = self.uses.remove(&last_use) {
                self.entries.remove(&oldest);
            }
        }
    }

    /// `operation`'s state, without counting as a use.
    fn peek(&self, operation: &RoomOperationId) -> Option<SeenState> {
        self.entries.get(operation).map(|entry| entry.state)
    }

    /// Records `state` for `operation` at `now`, keeping an arrival already
    /// known over `arrival`, and makes room past [`GOSSIP_SEEN_CAPACITY`].
    /// With `enter` false, only an entry already there is updated.
    fn record(
        &mut self,
        operation: RoomOperationId,
        state: SeenState,
        arrival: Option<GossipArrival>,
        enter: bool,
        now: Instant,
    ) {
        self.age(now);
        let last_use = self.next_use;
        if let Some(entry) = self.entries.get_mut(&operation) {
            self.uses.remove(&entry.last_use);
            entry.state = state;
            entry.arrival = entry.arrival.or(arrival);
            entry.last_use = last_use;
            entry.used_at = now;
        } else if enter {
            let entry = SeenEntry {
                state,
                arrival,
                last_use,
                used_at: now,
            };
            self.entries.insert(operation, entry);
        } else {
            return;
        }
        self.next_use += 1;
        self.uses.insert(last_use, operation);
        while self.entries.len() > GOSSIP_SEEN_CAPACITY
            && let Some((_, oldest)) = self.uses.pop_first()
        {
            self.entries.remove(&oldest);
        }
    }

    /// Records `operation` as admitted at `at` -- entering it unless `enter`
    /// is false -- and returns the eager push it first arrived by, if any.
    fn admitted(
        &mut self,
        operation: RoomOperationId,
        at: Instant,
        enter: bool,
    ) -> Option<GossipArrival> {
        self.record(operation, SeenState::Admitted { at }, None, enter, at);
        self.entries.get(&operation).and_then(|entry| entry.arrival)
    }

    /// Remembers `arrival` for `operation` when it has none yet.
    fn note_arrival(&mut self, operation: &RoomOperationId, arrival: GossipArrival) {
        if let Some(entry) = self.entries.get_mut(operation) {
            entry.arrival = entry.arrival.or(Some(arrival));
        }
    }

    /// Forgets `operation`.
    fn forget(&mut self, operation: &RoomOperationId) {
        if let Some(entry) = self.entries.remove(operation) {
            self.uses.remove(&entry.last_use);
        }
    }
}

/// One room's heads digests by topic (see the module doc's "Heads
/// digests"), at most one per topic the room holds.
#[derive(Debug, Default)]
struct DigestCache {
    digests: HashMap<RoomScopeId, RoomScopedHeadsDigest>,
    /// How many times anything was dropped: a digest computed while this
    /// changed may predate an admission, and is not cached.
    invalidations: u64,
}

impl DigestCache {
    /// Drops the digests of `topics`.
    fn invalidate(&mut self, topics: impl IntoIterator<Item = RoomScopeId>) {
        for topic in topics {
            self.digests.remove(&topic);
        }
        self.invalidations += 1;
    }

    /// Drops every digest.
    fn clear(&mut self) {
        self.digests.clear();
        self.invalidations += 1;
    }
}

/// Plan slice P1: operation ids noted with the peers each was noted for,
/// each kept for `retention` after it was first noted, the oldest leaving
/// first past [`GOSSIP_RECENT_CAPACITY`].
#[derive(Debug)]
struct RecentOperations {
    retention: Duration,
    entries: HashMap<RoomOperationId, RecentOperation>,
    /// Every entry's id by when it was first noted, oldest first.
    order: VecDeque<(Instant, RoomOperationId)>,
}

#[derive(Debug)]
struct RecentOperation {
    /// When it was first noted.
    since: Instant,
    /// Every peer it was noted for.
    peers: Vec<AccountId>,
}

impl RecentOperations {
    fn new(retention: Duration) -> Self {
        Self {
            retention,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// Notes `operations` for `peer` at `now`: an id not yet kept from now
    /// on, a kept one with `peer` added.
    fn note(
        &mut self,
        peer: AccountId,
        operations: impl IntoIterator<Item = RoomOperationId>,
        now: Instant,
    ) {
        while let Some((since, oldest)) = self.order.front().copied()
            && now.saturating_duration_since(since) >= self.retention
        {
            self.order.pop_front();
            self.entries.remove(&oldest);
        }
        for operation in operations {
            match self.entries.entry(operation) {
                hash_map::Entry::Occupied(mut entry) => {
                    let peers = &mut entry.get_mut().peers;
                    if !peers.contains(&peer) {
                        peers.push(peer);
                    }
                }
                hash_map::Entry::Vacant(entry) => {
                    entry.insert(RecentOperation {
                        since: now,
                        peers: vec![peer],
                    });
                    self.order.push_back((now, operation));
                }
            }
        }
        while self.entries.len() > GOSSIP_RECENT_CAPACITY
            && let Some((_, oldest)) = self.order.pop_front()
        {
            self.entries.remove(&oldest);
        }
    }

    /// What is kept of `operation` at `now`, unless it is past `retention`.
    fn get(&self, operation: &RoomOperationId, now: Instant) -> Option<&RecentOperation> {
        self.entries
            .get(operation)
            .filter(|entry| now.saturating_duration_since(entry.since) < self.retention)
    }
}

/// What one room's driver and sessions share.
struct GossipShared {
    #[cfg(feature = "scale-lab")]
    lab_context: Mutex<Option<(AccountId, RoomId)>>,
    #[cfg(feature = "scale-lab")]
    lab_grafts: Mutex<BTreeMap<(RoomOperationId, AccountId), Instant>>,

    seen: Mutex<GossipSeen>,
    /// The room's heads digests (ADR 0055 plan slice M11e).
    digests: Mutex<DigestCache>,
    /// Plan slice P1: operations the room's sessions' peers announced on
    /// topics they may read, with their announcers, kept for the core's own
    /// [`ROOM_GOSSIP_DUPLICATE_WINDOW`].
    announced: Mutex<RecentOperations>,
    /// Plan slice P1: operations this device asked a peer for on that peer's
    /// nudge, kept for [`GOSSIP_PULL_NUDGE_WINDOW`].
    nudge_pulls: Mutex<RecentOperations>,
    /// SYNC-ROBUST: until when this device is a leaf, having lagged (see the
    /// module doc's "Congested peers and lagging devices").
    leaf_until: Mutex<Option<tokio::time::Instant>>,
    /// The topics each registered peer may read: seeded by each session as
    /// it registers, and kept current by the driver.
    peer_topics: Mutex<BTreeMap<AccountId, BTreeSet<RoomScopeId>>>,
    /// Moves whenever a peer of `peer_topics` gains a topic, for the
    /// sessions following their peer's ([`PeerTopicsWatch`]).
    topics_grew: watch::Sender<u64>,
    /// Sessions that started or ended since the driver last looked, in
    /// order. The driver applies them before whatever else it handles, and
    /// a session registers before it reads a frame, so a session's
    /// registration always comes before anything its frames cause.
    sessions: Mutex<Vec<SessionChange>>,
    /// Woken when `sessions` gains a change.
    sessions_changed: Notify,
    /// Test-only (ADR 0055 plan slice M11g): the size of the driver's core,
    /// as the driver last left it.
    #[cfg(test)]
    core_size: Mutex<GossipCoreSize>,
}

/// Test-only (ADR 0055 plan slice M11g): the size of one room's driver core.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
struct GossipCoreSize {
    topics: usize,
    neighbours: usize,
    tracked_operations: usize,
    /// The driver's timer heap.
    timers: usize,
}

/// Test-only (ADR 0055 plan slice M11g): what one room's gossip state holds,
/// for the B1 measurement's bound on it.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) struct GossipStateSize {
    /// Operation ids the duplicate table keeps a verdict for.
    pub(super) seen: usize,
    /// Heads digests the room caches.
    pub(super) digests: usize,
    /// Plan slice P1: operation ids the announcement and nudge-pull tables
    /// keep.
    pub(super) recent: usize,
    /// Topics the core keeps a tree for.
    pub(super) topics: usize,
    /// Neighbours, summed over those topics.
    pub(super) neighbours: usize,
    /// Operation ids the core tracks, summed over those topics.
    pub(super) tracked_operations: usize,
    /// Timers waiting in the driver's heap.
    pub(super) timers: usize,
}

/// Test-only: about how many bytes the core and its proto keep for each
/// operation the core tracks -- the core's id map and expiry queue, and the
/// proto's received ids and message cache, whose layout is opaque.
#[cfg(test)]
const GOSSIP_TRACKED_OPERATION_BYTES: usize = 384;

#[cfg(test)]
impl GossipStateSize {
    /// About how many bytes the state takes: each entry of the tables this
    /// module keeps at its own size, half again for their maps' slack, and
    /// [`GOSSIP_TRACKED_OPERATION_BYTES`] for each operation the core tracks.
    pub(super) fn approx_bytes(&self) -> usize {
        // An entry of the duplicate table and its use-order key.
        let seen = 2 * size_of::<RoomOperationId>() + size_of::<SeenEntry>() + size_of::<u64>();
        let digest = size_of::<RoomScopeId>() + size_of::<RoomScopedHeadsDigest>();
        // An entry of a recent table, its order key, and one peer.
        let recent = size_of::<RoomOperationId>()
            + size_of::<RecentOperation>()
            + size_of::<(Instant, RoomOperationId)>()
            + size_of::<AccountId>();
        let timer = size_of::<(tokio::time::Instant, RoomGossipTimer)>();
        let tables = self.seen * seen
            + self.digests * digest
            + self.recent * recent
            + self.neighbours * size_of::<AccountId>()
            + self.timers * timer;
        tables * 3 / 2 + self.tracked_operations * GOSSIP_TRACKED_OPERATION_BYTES
    }
}

impl GossipShared {
    fn new() -> Self {
        Self {
            #[cfg(feature = "scale-lab")]
            lab_context: Mutex::default(),
            #[cfg(feature = "scale-lab")]
            lab_grafts: Mutex::default(),
            seen: Mutex::default(),
            digests: Mutex::default(),
            announced: Mutex::new(RecentOperations::new(ROOM_GOSSIP_DUPLICATE_WINDOW)),
            nudge_pulls: Mutex::new(RecentOperations::new(GOSSIP_PULL_NUDGE_WINDOW)),
            leaf_until: Mutex::new(None),
            peer_topics: Mutex::default(),
            topics_grew: watch::Sender::new(0),
            sessions: Mutex::default(),
            sessions_changed: Notify::new(),
            #[cfg(test)]
            core_size: Mutex::default(),
        }
    }

    fn seen(&self) -> MutexGuard<'_, GossipSeen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn announced(&self) -> MutexGuard<'_, RecentOperations> {
        self.announced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn nudge_pulls(&self) -> MutexGuard<'_, RecentOperations> {
        self.nudge_pulls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn leaf_until(&self) -> MutexGuard<'_, Option<tokio::time::Instant>> {
        self.leaf_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether this device is a leaf now, having lagged within
    /// [`GOSSIP_LEAF_HOLD`].
    fn is_leaf(&self) -> bool {
        self.leaf_until()
            .is_some_and(|until| tokio::time::Instant::now() < until)
    }

    /// This device lags now: it is a leaf for [`GOSSIP_LEAF_HOLD`] more.
    fn lagging(&self) {
        let now = tokio::time::Instant::now();
        let mut leaf_until = self.leaf_until();
        #[cfg(test)]
        if !leaf_until.is_some_and(|until| now < until) {
            super::metrics::record_session_event(super::metrics::SessionEvent::GossipLeafEntered);
        }
        *leaf_until = Some(now + GOSSIP_LEAF_HOLD);
    }

    /// Plan slice P1: whether gossip is bringing `operation` to this device
    /// at `now` -- a session is admitting a push of it, or a neighbour
    /// announced it less than [`GOSSIP_ANNOUNCED_GRACE`] ago and the core
    /// grafts it, which it does for an id the duplicate table has no verdict
    /// on. The two tables are read one after the other, never together.
    fn is_arriving(&self, operation: &RoomOperationId, now: Instant) -> bool {
        match self.seen().peek(operation) {
            Some(SeenState::InFlight) => return true,
            Some(_) => return false,
            None => {}
        }
        self.announced().get(operation, now).is_some_and(|entry| {
            now.saturating_duration_since(entry.since) < GOSSIP_ANNOUNCED_GRACE
        })
    }

    fn digests(&self) -> MutexGuard<'_, DigestCache> {
        self.digests.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `topic`'s heads digest in `room_id`, cached, or else computed from
    /// `store` and cached unless something was dropped meanwhile. The store
    /// is read without holding the cache.
    fn heads_digest(
        &self,
        store: &Store,
        room_id: RoomId,
        topic: RoomScopeId,
    ) -> Result<RoomScopedHeadsDigest, ScopedSyncError> {
        let invalidations = {
            let digests = self.digests();
            if let Some(digest) = digests.digests.get(&topic) {
                return Ok(*digest);
            }
            digests.invalidations
        };
        let digest = sync::topic_heads_digest(store, room_id, topic)?;
        let mut digests = self.digests();
        if digests.invalidations == invalidations {
            digests.digests.insert(topic, digest);
        }
        Ok(digest)
    }

    fn peer_topics(&self) -> MutexGuard<'_, BTreeMap<AccountId, BTreeSet<RoomScopeId>>> {
        self.peer_topics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes `topics` the ones `peer` may read, telling the sessions that
    /// follow their peer's topics when `peer` gained any.
    fn set_peer_topics(&self, peer: AccountId, topics: BTreeSet<RoomScopeId>) {
        let grew = {
            let mut peer_topics = self.peer_topics();
            let grew = match peer_topics.get(&peer) {
                Some(known) => !topics.is_subset(known),
                None => !topics.is_empty(),
            };
            peer_topics.insert(peer, topics);
            grew
        };
        if grew {
            self.topics_grew
                .send_modify(|grown| *grown = grown.wrapping_add(1));
        }
    }

    fn sessions(&self) -> MutexGuard<'_, Vec<SessionChange>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues `change` for the driver and wakes it.
    fn session_changed(&self, change: SessionChange) {
        self.sessions().push(change);
        self.sessions_changed.notify_one();
    }
}

/// A session of the room starting or ending, as its driver learns of it.
enum SessionChange {
    /// A session with `peer` started, with its writer queue, held weakly.
    /// The driver reads what the peer may read itself as it applies this
    /// (see [`GossipDriver::apply_session_changes`]).
    Join {
        peer: AccountId,
        session: u64,
        queue: WeakWriterQueue,
    },
    /// That session ended.
    Leave { peer: AccountId, session: u64 },
}

/// A gossip frame a session hands its room's driver, or what the session
/// made of one.
enum GossipEvent {
    /// `from` pushed on `topic` operations admitted here within the
    /// duplicate window, and, `awaiting`, operations another session was
    /// still admitting, each with the round `from` pushed it at.
    Duplicates {
        from: AccountId,
        topic: RoomScopeId,
        operations: Vec<RoomOperationId>,
        awaiting: Vec<(RoomOperationId, u16)>,
    },
    /// `from` announced operations on `topic`.
    IHave {
        from: AccountId,
        topic: RoomScopeId,
        announcements: Vec<RoomGossipAnnouncement>,
    },
    /// `from` asked for eager pushes on `topic` and, naming an operation, for
    /// that operation.
    Graft {
        from: AccountId,
        topic: RoomScopeId,
        operation: Option<RoomOperationId>,
        round: u16,
    },
    /// `from` asked for announcements only on `topic`.
    Prune { from: AccountId, topic: RoomScopeId },
    #[cfg(feature = "scale-lab")]
    LabGraftProbe {
        from: AccountId,
        topic: RoomScopeId,
        operation: RoomOperationId,
        reply: tokio::sync::oneshot::Sender<bool>,
    },
}

impl GossipEvent {
    /// The peer the frame came from, and its topic.
    fn sender(&self) -> (AccountId, RoomScopeId) {
        match self {
            Self::Duplicates { from, topic, .. }
            | Self::IHave { from, topic, .. }
            | Self::Graft { from, topic, .. }
            | Self::Prune { from, topic } => (*from, *topic),
            #[cfg(feature = "scale-lab")]
            Self::LabGraftProbe { from, topic, .. } => (*from, *topic),
        }
    }
}

/// A handle on one room's gossip driver (ADR 0055 plan slice M11c), held by
/// the registry and by every session of the room.
#[derive(Clone)]
pub(super) struct ScopedGossipRoom {
    shared: Arc<GossipShared>,
    events: mpsc::Sender<GossipEvent>,
}

impl ScopedGossipRoom {
    /// The bot swarm's memory breakdown (`crate::swarm_hooks`): the entries
    /// of the duplicate table, the digest cache and the announcement and
    /// nudge-pull tables this room keeps.
    #[cfg(feature = "swarm-hooks")]
    pub(super) fn swarm_entries(&self) -> (usize, usize, usize) {
        let recent =
            self.shared.announced().entries.len() + self.shared.nudge_pulls().entries.len();
        (
            self.shared.seen().entries.len(),
            self.shared.digests().digests.len(),
            recent,
        )
    }

    /// Starts `room_id`'s driver: subscribes it to the room's admission
    /// broadcast and spawns its task, which holds `app` only weakly and ends
    /// once every handle on it is gone.
    pub(super) fn start(app: &Arc<HubApp>, room_id: RoomId) -> Result<Self, ScopedRoomError> {
        let me = app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?
            .account_id();
        let shared = Arc::new(GossipShared::new());
        #[cfg(feature = "scale-lab")]
        {
            *shared
                .lab_context
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some((me, room_id));
        }
        let (events, received) = mpsc::channel(GOSSIP_EVENT_CAPACITY);
        let driver = GossipDriver {
            app: Arc::downgrade(app),
            room_id,
            me,
            core: RoomGossipCore::new(me, gossip_seed(me, room_id)),
            shared: Arc::clone(&shared),
            peers: BTreeMap::new(),
            timers: BinaryHeap::new(),
            #[cfg(feature = "scale-lab")]
            lab_answer: None,
            pulled: BTreeMap::new(),
            nudged: BTreeMap::new(),
            awaiting: AwaitingVerdicts::default(),
            deferred_grafts: VecDeque::new(),
            grafted: RecentGrafts::default(),
            announced_missing: AnnouncedMissing::default(),
            space_topic: derive_room_scope_id(&authoring::space_scope(room_id)).ok(),
        };
        let live = app.scoped_room_runtime.subscribe_live(room_id);
        tokio::spawn(driver.run(live, received));
        Ok(Self { shared, events })
    }

    /// Whether the room's driver still runs.
    pub(super) fn is_running(&self) -> bool {
        !self.events.is_closed()
    }

    /// SYNC-ROBUST: whether this device lags on the room's admissions and is
    /// a leaf for now (see the module doc's "Congested peers and lagging
    /// devices").
    pub(super) fn is_leaf(&self) -> bool {
        self.shared.is_leaf()
    }

    /// SW-16: the store opened its database again in place, losing the
    /// relayed commits not on disk then: the duplicate table's verdicts and
    /// the cached heads digests may name what it lost, so both go, and the
    /// next push, pull or digest round reads the store again.
    pub(super) fn forget_what_the_store_lost(&self) {
        *self.shared.seen() = GossipSeen::default();
        self.shared.digests().clear();
    }

    /// Test-only: what the room's duplicate table holds for `operation`.
    #[cfg(test)]
    pub(super) fn seen(&self, operation: RoomOperationId) -> Option<SeenState> {
        self.shared.seen().peek(&operation)
    }

    /// Test-only: the heads digest the room caches for `topic`, if any.
    #[cfg(test)]
    pub(super) fn cached_digest(&self, topic: RoomScopeId) -> Option<RoomScopedHeadsDigest> {
        self.shared.digests().digests.get(&topic).copied()
    }

    /// Test-only (ADR 0055 plan slice M11g): the size of the room's gossip
    /// state -- the tables this handle shares, and the driver's core as the
    /// driver last left it.
    #[cfg(test)]
    pub(super) fn state_size(&self) -> GossipStateSize {
        let core = *self
            .shared
            .core_size
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let recent = self.shared.announced().entries.len();
        GossipStateSize {
            seen: self.shared.seen().entries.len(),
            digests: self.shared.digests().digests.len(),
            recent: recent + self.shared.nudge_pulls().entries.len(),
            topics: core.topics,
            neighbours: core.neighbours,
            tracked_operations: core.tracked_operations,
            timers: core.timers,
        }
    }
}

/// One session's part in its room's gossip (ADR 0055 plan slice M11c): its
/// registration with the room's driver, held for the session's lifetime and
/// withdrawn when dropped, however the session ends, and the session's half
/// of duplicate handling (see the module doc).
pub(super) struct SessionGossip {
    room: ScopedGossipRoom,
    peer: AccountId,
    session: u64,
}

impl Drop for SessionGossip {
    fn drop(&mut self) {
        let left = SessionChange::Leave {
            peer: self.peer,
            session: self.session,
        };
        self.room.shared.session_changed(left);
    }
}

/// Plan slice V4: a room's topic neighbours (ADR 0055 owner decision 37) --
/// the topics each registered peer may read, as the room's sessions seed them
/// and its driver keeps them current -- held apart from any one session.
#[derive(Clone)]
pub(super) struct GossipReaders {
    shared: Arc<GossipShared>,
}

impl GossipReaders {
    /// Test support: a room's neighbours in which `peer` alone reads `topic`.
    #[cfg(test)]
    pub(super) fn reading(peer: AccountId, topic: RoomScopeId) -> Self {
        let shared = Arc::new(GossipShared::new());
        shared.peer_topics().insert(peer, BTreeSet::from([topic]));
        Self { shared }
    }

    #[cfg(all(test, feature = "scale-lab"))]
    pub(super) fn lab_test_context(
        device: AccountId,
        room: RoomId,
        peer: AccountId,
        topic: RoomScopeId,
    ) -> Self {
        let readers = Self::reading(peer, topic);
        *readers.shared.lab_context.lock().unwrap() = Some((device, room));
        readers
    }

    #[cfg(feature = "scale-lab")]
    pub(super) fn lab_context(&self) -> Option<(AccountId, RoomId)> {
        *self
            .shared
            .lab_context
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `peer` holds a session registered with the room and may read
    /// `topic`, by this device's state.
    pub(super) fn reads(&self, peer: AccountId, topic: &RoomScopeId) -> bool {
        self.shared
            .peer_topics()
            .get(&peer)
            .is_some_and(|topics| topics.contains(topic))
    }
}

/// Plan slice S44e: follows the topics one session's peer may read, for
/// what the session sends a peer that reads a topic: a device joining a
/// Space starts its first session before it holds the Space's state, so its
/// peer reads nothing there until the session brought that state.
pub(super) struct PeerTopicsWatch {
    shared: Arc<GossipShared>,
    peer: AccountId,
    grew: watch::Receiver<u64>,
    /// The topics the peer read when the watch last looked.
    known: BTreeSet<RoomScopeId>,
}

impl PeerTopicsWatch {
    /// The topics the peer may read that it did not when the watch last
    /// looked, once there are any. Never ends otherwise: the watch holds
    /// the room's shared state, which owns the sender it follows.
    pub(super) async fn gained(&mut self) -> BTreeSet<RoomScopeId> {
        loop {
            if self.grew.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            let topics = self
                .shared
                .peer_topics()
                .get(&self.peer)
                .cloned()
                .unwrap_or_default();
            let gained: BTreeSet<RoomScopeId> = topics.difference(&self.known).copied().collect();
            self.known = topics;
            if !gained.is_empty() {
                return gained;
            }
        }
    }
}

/// What [`SessionGossip::triage`] made of one push's operations.
#[derive(Default)]
pub(super) struct PushTriage {
    /// Operations this device has not seen, now marked in flight: the
    /// session admits these.
    pub(super) fresh: Vec<RoomScopedGossipPushEntry>,
    /// Operations another session is admitting right now.
    waiting: Vec<(RoomOperationId, GossipArrival)>,
    /// Operations admitted here within the duplicate window.
    duplicates: Vec<RoomOperationId>,
}

impl SessionGossip {
    /// Registers a session with `peer` with its room's driver, starting the
    /// driver when the room runs none, and records the topics the peer may
    /// read, all before the session reads its first frame, so its peer's
    /// first pushes are served. The driver gets a weak handle to `queue`,
    /// and reads the peer's topics again as it registers the session.
    pub(super) fn join(
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer: AccountId,
        queue: &WriterQueue,
    ) -> Result<Self, ScopedSyncError> {
        let room = app.scoped_room_runtime.gossip_room(app, room_id)?;
        let visible = sync::visible_scopes_for_peer(app, room_id, peer)?;
        let topics = topic_scopes(&visible).into_keys().collect();
        room.shared.set_peer_topics(peer, topics);
        let session = NEXT_GOSSIP_SESSION.fetch_add(1, Ordering::Relaxed);
        let joined = SessionChange::Join {
            peer,
            session,
            queue: queue.downgrade(),
        };
        room.shared.session_changed(joined);
        Ok(Self {
            room,
            peer,
            session,
        })
    }

    /// Whether this session's peer may read `topic`, by this device's state.
    pub(super) fn peer_may_read(&self, topic: &RoomScopeId) -> bool {
        self.room
            .shared
            .peer_topics()
            .get(&self.peer)
            .is_some_and(|topics| topics.contains(topic))
    }

    /// Plan slice V4: the topics every registered peer of the room may read,
    /// as [`Self::peer_may_read`] answers for this session's peer -- what
    /// voice presence forwards a state by (`super::voice_presence`).
    pub(super) fn readers(&self) -> GossipReaders {
        GossipReaders {
            shared: Arc::clone(&self.room.shared),
        }
    }

    /// Plan slice S44e: follows the topics this session's peer may read
    /// from now on ([`PeerTopicsWatch`]).
    pub(super) fn watch_peer_topics(&self) -> PeerTopicsWatch {
        let shared = &self.room.shared;
        // Subscribed first, so a topic gained before `known` is read either
        // is in it or moves the watch.
        let grew = shared.topics_grew.subscribe();
        let known = shared
            .peer_topics()
            .get(&self.peer)
            .cloned()
            .unwrap_or_default();
        PeerTopicsWatch {
            shared: Arc::clone(shared),
            peer: self.peer,
            grew,
            known,
        }
    }

    /// ADR 0055 plan slice M11e: `topic`'s heads digest in `room_id`, from
    /// the room's cache (see the module doc's "Heads digests").
    pub(super) fn heads_digest(
        &self,
        store: &Store,
        room_id: RoomId,
        topic: RoomScopeId,
    ) -> Result<RoomScopedHeadsDigest, ScopedSyncError> {
        self.room.shared.heads_digest(store, room_id, topic)
    }

    /// Whether this session's peer may read `scope`, by this device's state:
    /// whether it reads the topic `scope` travels on. A scope on no topic is
    /// never served, so no peer reads it here.
    pub(super) fn peer_may_read_scope(&self, scope: &RoomScopeIdBody) -> bool {
        match derive_room_scoped_gossip_topic(scope) {
            Ok(Some(topic)) => self.peer_may_read(&topic),
            Ok(None) | Err(_) => false,
        }
    }

    /// Sorts one push's operations by what this device already knows of
    /// them, before any signature is verified (see the module doc): one it
    /// has not seen and does not hold is marked in flight, arriving from this
    /// session's peer at its round, and returned for the session to admit;
    /// one another session is admitting waits for that copy's verdict; one
    /// admitted here within the duplicate window is a duplicate to report;
    /// anything else known is dropped, with this push noted as the arrival
    /// of one still pending without one. An operation the push repeats
    /// counts once.
    pub(super) fn triage(
        &self,
        store: &Store,
        entries: Vec<RoomScopedGossipPushEntry>,
    ) -> Result<PushTriage, ScopedSyncError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::GossipReceive);
        let mut unique = BTreeSet::new();
        let mut candidates = Vec::with_capacity(entries.len());
        let mut held = BTreeSet::new();
        for entry in entries {
            let operation_id = entry.operation.unsigned.operation_id;
            if !unique.insert(operation_id) {
                continue;
            }
            // The store is read without holding the table.
            if self.room.shared.seen().peek(&operation_id).is_none() {
                let scope_id = derive_room_scope_id(&entry.operation.unsigned.id_body.scope)?;
                if store
                    .room_scoped_durable_operation(scope_id, operation_id)
                    .map_err(ScopedRoomError::from)?
                    .is_some()
                {
                    held.insert(operation_id);
                }
            }
            candidates.push(entry);
        }
        let now = gossip_now();
        let mut seen = self.room.shared.seen();
        let mut triage = PushTriage::default();
        for entry in candidates {
            let operation_id = entry.operation.unsigned.operation_id;
            let arrival = GossipArrival {
                from: self.peer,
                round: entry.round,
            };
            match seen.state(operation_id, now) {
                None if held.contains(&operation_id) => {}
                None => {
                    seen.record(operation_id, SeenState::InFlight, Some(arrival), true, now);
                    triage.fresh.push(entry);
                }
                Some(SeenState::InFlight) => triage.waiting.push((operation_id, arrival)),
                Some(SeenState::Pending) => seen.note_arrival(&operation_id, arrival),
                Some(SeenState::Admitted { at }) => {
                    if within_duplicate_window(now, at) {
                        triage.duplicates.push(operation_id);
                    }
                }
                Some(SeenState::Rejected) => {}
            }
        }
        Ok(triage)
    }

    /// Plan slice P1: `operations`, a pull response from this session's peer,
    /// less every one this device already holds or is admitting -- durable,
    /// admitted or being admitted from a push -- and every repeat, sorted
    /// out before any signature is verified and before the room lock is
    /// taken, as [`Self::triage`] sorts a push (decision 38). One this
    /// device rejected is kept: the rejected copy may have been a forgery of
    /// its id, and the pull path is what recovers the genuine one. One
    /// waiting in the room's pending buffer is kept too, as before P1: its
    /// admission retries the buffer, which a quiet room otherwise retries
    /// only on its next admission. Dropping such copies left a member of the
    /// twenty-member gossip tests without an operation past their two-minute
    /// bound under parallel load.
    pub(super) fn unknown_operations(
        &self,
        store: &Store,
        operations: Vec<SignedRoomScopedOperation>,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedSyncError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::PullReceive);
        let mut unique = BTreeSet::new();
        let mut unknown = Vec::with_capacity(operations.len());
        for operation in operations {
            let operation_id = operation.unsigned.operation_id;
            if !unique.insert(operation_id) {
                continue;
            }
            let state = self.room.shared.seen().peek(&operation_id);
            if matches!(
                state,
                Some(SeenState::InFlight | SeenState::Admitted { .. })
            ) {
                continue;
            }
            // The store is read without holding the table.
            let scope_id = derive_room_scope_id(&operation.unsigned.id_body.scope)?;
            if store
                .room_scoped_durable_operation(scope_id, operation_id)
                .map_err(ScopedRoomError::from)?
                .is_none()
            {
                unknown.push(operation);
            }
        }
        Ok(unknown)
    }

    /// Plan slice P1: whether gossip is bringing `operation` to this device
    /// -- a push of it being admitted, or a neighbour's announcement of it
    /// less than [`GOSSIP_ANNOUNCED_GRACE`] old, which the core grafts -- so
    /// the pull path leaves it out of a `WantOps` (see the module doc's
    /// "Pulled operations"). Once the announcement is older its grafts
    /// failed, and the next heads round, or admission, asks for it.
    pub(super) fn is_arriving(&self, operation: &RoomOperationId) -> bool {
        self.room.shared.is_arriving(operation, gossip_now())
    }

    /// Plan slice P1: notes that this session asked its peer for
    /// `operations` on heads the peer sent unprompted -- a nudge, or what a
    /// nudge's pull was still missing -- so admitting them within
    /// [`GOSSIP_PULL_NUDGE_WINDOW`] nudges nobody in turn.
    pub(super) fn note_nudge_pulls(&self, operations: &[RoomOperationId]) {
        let now = gossip_now();
        self.room
            .shared
            .nudge_pulls()
            .note(self.peer, operations.iter().copied(), now);
    }

    /// Plan slice P1: whether any of `operations` is one this device asked
    /// for on a nudge within [`GOSSIP_PULL_NUDGE_WINDOW`].
    pub(super) fn answers_nudge(&self, operations: &[SignedRoomScopedOperation]) -> bool {
        let now = gossip_now();
        let nudge_pulls = self.room.shared.nudge_pulls();
        operations.iter().any(|operation| {
            nudge_pulls
                .get(&operation.unsigned.operation_id, now)
                .is_some()
        })
    }

    /// Records the verdicts of `report` in the room's table: the admission of
    /// `in_flight`, the operations this session marked, or of pulled ones
    /// (`in_flight` empty), which update only entries already there; `None`
    /// when that admission failed. An operation
    /// of `in_flight` the report does not name, or rejected without a verdict
    /// on it ([`is_verdict`]), is forgotten rather than left in flight or
    /// taken for rejected.
    pub(super) fn settle(
        &self,
        in_flight: &[RoomOperationId],
        report: Option<&ScopedAdmissionReport>,
    ) {
        let now = gossip_now();
        #[cfg(feature = "scale-lab")]
        if let Some((device, _)) = *self
            .room
            .shared
            .lab_context
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            for operation in in_flight {
                let rejection = report.and_then(|report| {
                    report
                        .rejected
                        .iter()
                        .find(|rejection| rejection.operation_id == *operation)
                });
                let admitted = report.is_some_and(|report| report.admitted.contains(operation));
                let reason = if report.is_none() {
                    Some("processing-error")
                } else {
                    rejection.map(|rejection| lab_rejection_reason(&rejection.reason))
                };
                if admitted || reason.is_some() {
                    let sent = self
                        .room
                        .shared
                        .lab_grafts
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&(*operation, self.peer));
                    if let Some(sent) = sent {
                        crate::lab_support::record(
                            crate::lab_support::LabCounterEvent::GraftAnswerAdmitted {
                                device,
                                from: self.peer,
                                operation: *operation,
                                latency: now.saturating_duration_since(sent),
                                admitted: u32::from(admitted),
                                dropped: u32::from(!admitted),
                                drop_reason: reason,
                                at: now,
                            },
                        );
                    }
                }
            }
        }
        {
            let mut seen = self.room.shared.seen();
            let enter = !in_flight.is_empty();
            if let Some(report) = report {
                for operation_id in &report.admitted {
                    seen.record(
                        *operation_id,
                        SeenState::Admitted { at: now },
                        None,
                        enter,
                        now,
                    );
                }
                for pending in &report.pending {
                    seen.record(pending.operation_id, SeenState::Pending, None, enter, now);
                }
                // A rejection for want of room or of the sender's budget is
                // no verdict on the operation: an honest copy must still
                // pass, so the entry is forgotten.
                for rejection in &report.rejected {
                    if is_verdict(&rejection.reason) {
                        seen.record(
                            rejection.operation_id,
                            SeenState::Rejected,
                            None,
                            enter,
                            now,
                        );
                    } else {
                        seen.forget(&rejection.operation_id);
                    }
                }
            }
            for operation_id in in_flight {
                if seen.peek(operation_id) == Some(SeenState::InFlight) {
                    seen.forget(operation_id);
                }
            }
        }
    }

    /// Reports every duplicate the push carried to the room's driver, which
    /// prunes this session's peer from `topic`'s tree for them: those
    /// admitted here already, and those another session was admitting, which
    /// the driver reports once their verdict comes (see the module doc's
    /// "Duplicates before verification"). Never waits.
    pub(super) async fn report_duplicates(&self, topic: RoomScopeId, triage: PushTriage) {
        let PushTriage {
            waiting,
            duplicates,
            ..
        } = triage;
        if duplicates.is_empty() && waiting.is_empty() {
            return;
        }
        #[cfg(feature = "scale-lab")]
        if let Some((device, _)) = *self
            .room
            .shared
            .lab_context
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            for operation in &duplicates {
                let sent = self
                    .room
                    .shared
                    .lab_grafts
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&(*operation, self.peer));
                if let Some(sent) = sent {
                    let at = gossip_now();
                    crate::lab_support::record(
                        crate::lab_support::LabCounterEvent::GraftAnswerAdmitted {
                            device,
                            from: self.peer,
                            operation: *operation,
                            latency: at.saturating_duration_since(sent),
                            admitted: 0,
                            dropped: 1,
                            drop_reason: Some("already-present"),
                            at,
                        },
                    );
                }
            }
        }
        let awaiting = waiting
            .into_iter()
            .map(|(operation_id, arrival)| (operation_id, arrival.round))
            .collect();
        let event = GossipEvent::Duplicates {
            from: self.peer,
            topic,
            operations: duplicates,
            awaiting,
        };
        self.forward(event);
    }

    /// Hands the room's driver the operations this session's peer announced
    /// on `topic`. Plan slice P1: on a topic the peer may read, they are
    /// first noted as announced by it, before this session reads its next
    /// frame, so the pull path leaves them to the grafts the core starts and
    /// a nudge leaves the peer out (see the module doc's "Pulled
    /// operations").
    pub(super) async fn announced(
        &self,
        topic: RoomScopeId,
        announcements: &[RoomScopedGossipAnnouncement],
    ) {
        if self.peer_may_read(&topic) {
            let operations = announcements
                .iter()
                .map(|announcement| announcement.operation_id);
            self.room
                .shared
                .announced()
                .note(self.peer, operations, gossip_now());
        }
        let announcements = announcements
            .iter()
            .map(|announcement| RoomGossipAnnouncement {
                operation: announcement.operation_id,
                round: announcement.round,
            })
            .collect();
        let event = GossipEvent::IHave {
            from: self.peer,
            topic,
            announcements,
        };
        self.forward(event);
    }

    /// Hands the room's driver a graft this session's peer sent on `topic`.
    pub(super) async fn grafted(
        &self,
        topic: RoomScopeId,
        operation: Option<RoomOperationId>,
        round: u16,
    ) {
        let event = GossipEvent::Graft {
            from: self.peer,
            topic,
            operation,
            round,
        };
        self.forward(event);
    }

    /// Hands the room's driver a prune this session's peer sent on `topic`.
    pub(super) async fn pruned(&self, topic: RoomScopeId) {
        let event = GossipEvent::Prune {
            from: self.peer,
            topic,
        };
        self.forward(event);
    }

    /// Hands `event` to the room's driver without waiting (see the module
    /// doc's "Frames"): one its full inbox cannot take is dropped. One that
    /// already ended takes nothing more, and this session still admits what
    /// its peer pushes.
    fn forward(&self, event: GossipEvent) {
        if let Err(mpsc::error::TrySendError::Full(event)) = self.room.events.try_send(event) {
            #[cfg(feature = "scale-lab")]
            {
                let context = *self
                    .room
                    .shared
                    .lab_context
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let GossipEvent::Graft {
                    from, operation, ..
                } = event
                    && let Some((device, _)) = context
                {
                    crate::lab_support::record(crate::lab_support::LabCounterEvent::GraftLost {
                        device,
                        from,
                        operation,
                        reason: "inbox-full",
                        at: gossip_now(),
                    });
                }
            }
            #[cfg(not(feature = "scale-lab"))]
            let _ = event;
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(super::metrics::SessionEvent::GossipEventDropped);
        }
    }
}

/// One peer registered with the driver.
#[derive(Default)]
struct GossipPeer {
    /// The writer queues of its live sessions, newest last.
    sessions: Vec<(u64, WeakWriterQueue)>,
    /// Every scope it may read, by topic; each vector sorted and deduplicated
    /// by `topic_scopes`, so new-lane checks do not walk stored lane history.
    topics: BTreeMap<RoomScopeId, Vec<RoomScopeId>>,
}

impl GossipPeer {
    /// Whether it may read the scope `scope_id` names.
    fn reads(&self, scope_id: &RoomScopeId) -> bool {
        self.topics.values().any(|scopes| scopes.contains(scope_id))
    }
}

/// A scope pulled operations grew, waiting for its nudge (see the module
/// doc's "Pulled operations").
struct PulledScope {
    scope: RoomScopeIdBody,
    /// The peers known to hold every such operation, which the nudge leaves
    /// out: each was pulled from it, pushed by it or announced by it.
    holders: BTreeSet<AccountId>,
    /// When the nudge goes out.
    due: tokio::time::Instant,
}

/// Second copies of pushed operations another session was still admitting
/// as they arrived, by operation: each copy's topic and arrival, until the
/// operation's admission prunes their senders or [`GOSSIP_VERDICT_WAIT`]
/// passes (see the module doc's "Duplicates before verification"). At most
/// [`GOSSIP_RECENT_CAPACITY`] operations, the oldest leaving first.
#[derive(Default)]
struct AwaitingVerdicts {
    copies: HashMap<RoomOperationId, Vec<(RoomScopeId, GossipArrival)>>,
    /// Every operation by when it stops waiting, soonest first; one already
    /// taken is skipped as it comes up.
    order: VecDeque<(tokio::time::Instant, RoomOperationId)>,
}

impl AwaitingVerdicts {
    /// Keeps the copy of `operation` that arrived by `arrival` on `topic`.
    fn insert(
        &mut self,
        operation: RoomOperationId,
        topic: RoomScopeId,
        arrival: GossipArrival,
        now: tokio::time::Instant,
    ) {
        match self.copies.entry(operation) {
            hash_map::Entry::Occupied(mut entry) => entry.get_mut().push((topic, arrival)),
            hash_map::Entry::Vacant(entry) => {
                entry.insert(vec![(topic, arrival)]);
                self.order.push_back((now + GOSSIP_VERDICT_WAIT, operation));
            }
        }
        while self.order.len() > GOSSIP_RECENT_CAPACITY
            && let Some((_, oldest)) = self.order.pop_front()
        {
            self.copies.remove(&oldest);
        }
    }

    /// The copies waiting on `operation`'s verdict, which stop waiting.
    fn take(&mut self, operation: &RoomOperationId) -> Vec<(RoomScopeId, GossipArrival)> {
        self.copies.remove(operation).unwrap_or_default()
    }

    /// The copies that waited [`GOSSIP_VERDICT_WAIT`] by `now`, which stop
    /// waiting.
    fn expired(
        &mut self,
        now: tokio::time::Instant,
    ) -> Vec<(RoomOperationId, Vec<(RoomScopeId, GossipArrival)>)> {
        let mut expired = Vec::new();
        while let Some((until, operation)) = self.order.front().copied()
            && until <= now
        {
            self.order.pop_front();
            if let Some(copies) = self.copies.remove(&operation) {
                expired.push((operation, copies));
            }
        }
        expired
    }
}

/// SYNC-ROBUST (PB-D): the grafts naming an operation the driver sent or
/// deferred, by operation and announcer, each with when it went out, kept
/// for [`GOSSIP_ANNOUNCED_GRACE`] -- past it the pull path asks -- and at
/// most [`GOSSIP_RECENT_CAPACITY`] of them, the oldest leaving first. An
/// eager announcer is grafted at once, and the core's own graft timer would
/// graft it again; this keeps it to one graft per
/// [`GOSSIP_REGRAFT_BACKOFF`].
#[derive(Default)]
struct RecentGrafts {
    grafted: HashMap<(RoomOperationId, AccountId), tokio::time::Instant>,
    /// Every graft by when it went out, oldest first; one a later graft of
    /// the same key replaced is skipped as it comes up.
    order: VecDeque<(tokio::time::Instant, RoomOperationId, AccountId)>,
}

impl RecentGrafts {
    /// Notes a graft of `operation` from `to` at `now`: `false`, and nothing
    /// noted, when one went out less than [`GOSSIP_REGRAFT_BACKOFF`] ago.
    fn note(
        &mut self,
        operation: RoomOperationId,
        to: AccountId,
        now: tokio::time::Instant,
    ) -> bool {
        while let Some((at, _, _)) = self.order.front().copied()
            && now.saturating_duration_since(at) >= GOSSIP_ANNOUNCED_GRACE
        {
            self.forget_oldest();
        }
        if self
            .grafted
            .get(&(operation, to))
            .is_some_and(|at| now.saturating_duration_since(*at) < GOSSIP_REGRAFT_BACKOFF)
        {
            return false;
        }
        self.grafted.insert((operation, to), now);
        self.order.push_back((now, operation, to));
        while self.order.len() > GOSSIP_RECENT_CAPACITY {
            self.forget_oldest();
        }
        true
    }

    /// Drops the oldest graft of `order`, and its key unless a later graft
    /// of it replaced it.
    fn forget_oldest(&mut self) {
        if let Some((at, operation, to)) = self.order.pop_front()
            && self.grafted.get(&(operation, to)) == Some(&at)
        {
            self.grafted.remove(&(operation, to));
        }
    }
}

/// M6: the most operations one neighbour's announcements keep waiting in
/// [`AnnouncedMissing`] at once, an eighth of what it holds: a neighbour
/// announcing what nobody holds fills its own share, never the others'.
const GOSSIP_ANNOUNCED_SHARE: usize = GOSSIP_RECENT_CAPACITY / 8;

/// SYNC-ROBUST (PB-D): operations announced to this device that it did not
/// hold, each with its topic and first announcer, waiting out
/// [`GOSSIP_ANNOUNCED_GRACE`]; one still missing then goes to the room's
/// repairs (see the module doc's "Congested peers and lagging devices"). At
/// most [`GOSSIP_RECENT_CAPACITY`] of them, one per operation, the oldest
/// leaving first, and at most [`GOSSIP_ANNOUNCED_SHARE`] by one first
/// announcer. A second neighbour announcing one is kept with it.
#[derive(Default)]
struct AnnouncedMissing {
    /// Soonest due first.
    waiting: VecDeque<(
        tokio::time::Instant,
        RoomOperationId,
        RoomScopeId,
        AccountId,
    )>,
    /// Each waiting operation's first announcer.
    operations: HashMap<RoomOperationId, AccountId>,
    /// The second neighbour to announce a waiting operation, if any.
    seconds: HashMap<RoomOperationId, AccountId>,
    /// How many of `waiting` each neighbour announced first.
    by_first: HashMap<AccountId, usize>,
}

impl AnnouncedMissing {
    /// Waits out the grace for `operation`, announced by `announcer` on
    /// `topic` at `now`, unless it already waits -- then `announcer` is kept
    /// as its second announcer, if it has none -- or `announcer` holds its
    /// share.
    fn note(
        &mut self,
        operation: RoomOperationId,
        topic: RoomScopeId,
        announcer: AccountId,
        now: tokio::time::Instant,
    ) {
        if let Some(first) = self.operations.get(&operation) {
            if *first != announcer {
                self.seconds.entry(operation).or_insert(announcer);
            }
            return;
        }
        let first = self.by_first.entry(announcer).or_default();
        if *first >= GOSSIP_ANNOUNCED_SHARE {
            return;
        }
        *first += 1;
        self.operations.insert(operation, announcer);
        let due = now + GOSSIP_ANNOUNCED_GRACE;
        self.waiting.push_back((due, operation, topic, announcer));
        while self.waiting.len() > GOSSIP_RECENT_CAPACITY
            && let Some((_, oldest, _, first)) = self.waiting.pop_front()
        {
            self.forget(oldest, first);
        }
    }

    /// `operation`, first announced by `first`, stops waiting.
    fn forget(&mut self, operation: RoomOperationId, first: AccountId) {
        self.operations.remove(&operation);
        self.seconds.remove(&operation);
        if let hash_map::Entry::Occupied(mut count) = self.by_first.entry(first) {
            *count.get_mut() -= 1;
            if *count.get() == 0 {
                count.remove();
            }
        }
    }

    /// When the next one is due.
    fn next_due(&self) -> Option<tokio::time::Instant> {
        self.waiting.front().map(|(due, ..)| *due)
    }

    /// `announcer`'s sessions all ended: what it announced first and this
    /// device still waits for is due at `now`, since its grafts can no
    /// longer be answered there.
    fn announcer_gone(&mut self, announcer: AccountId, now: tokio::time::Instant) {
        let (gone, kept): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(_, _, _, from)| *from == announcer);
        self.waiting = gone
            .into_iter()
            .map(|(due, operation, topic, from)| (due.min(now), operation, topic, from))
            .chain(kept)
            .collect();
    }

    /// Every one due at `now`, which stops waiting, with its announcers:
    /// the first, then the second, if any.
    fn due(
        &mut self,
        now: tokio::time::Instant,
    ) -> Vec<(RoomOperationId, RoomScopeId, Vec<AccountId>)> {
        let mut due = Vec::new();
        while let Some((at, operation, topic, first)) = self.waiting.front().copied()
            && at <= now
        {
            self.waiting.pop_front();
            let second = self.seconds.get(&operation).copied();
            self.forget(operation, first);
            due.push((
                operation,
                topic,
                std::iter::once(first).chain(second).collect(),
            ));
        }
        due
    }
}

/// SYNC-ROBUST: a graft naming an operation that a leaf sends later (see the
/// module doc's "Congested peers and lagging devices").
#[derive(Clone, Copy, Debug)]
struct DeferredGraft {
    due: tokio::time::Instant,
    topic: RoomScopeId,
    to: AccountId,
    operation: RoomOperationId,
    round: u16,
}

/// One room's gossip driver task (see the module doc).
#[cfg(feature = "scale-lab")]
#[derive(Default)]
struct LabGraftAnswer {
    peer: Option<AccountId>,
    topic: Option<RoomScopeId>,
    operation: Option<RoomOperationId>,
    operations: BTreeSet<RoomOperationId>,
    frames: u32,
    accepted_at: Option<Instant>,
    skipped_no_scope: u32,
    skipped_lookup_miss: u32,
    skipped_object: u32,
    refused: u32,
}

struct GossipDriver {
    #[cfg(feature = "scale-lab")]
    lab_answer: Option<LabGraftAnswer>,
    app: Weak<HubApp>,
    room_id: RoomId,
    /// The local account, which the local account's other devices'
    /// sessions register as ([`Self::tell_siblings`]).
    me: AccountId,
    core: RoomGossipCore,
    shared: Arc<GossipShared>,
    peers: BTreeMap<AccountId, GossipPeer>,
    /// The core's timers, soonest first.
    timers: BinaryHeap<Reverse<(tokio::time::Instant, RoomGossipTimer)>>,
    /// The scopes pulled operations grew since each was last nudged, by id.
    pulled: BTreeMap<RoomScopeId, PulledScope>,
    /// When each scope was last nudged, for [`GOSSIP_PULL_NUDGE_WINDOW`].
    nudged: BTreeMap<RoomScopeId, tokio::time::Instant>,
    /// Second copies of pushed operations waiting on their verdict.
    awaiting: AwaitingVerdicts,
    /// Grafts a leaf deferred, soonest first, one per operation and
    /// announcer.
    deferred_grafts: VecDeque<DeferredGraft>,
    /// The operation and announcer of every graft of `deferred_grafts`.
    grafted: RecentGrafts,
    /// Announced operations waiting out the grace before repair asks.
    announced_missing: AnnouncedMissing,
    /// The Space's governance topic, whose repairs go first.
    space_topic: Option<RoomScopeId>,
}

/// One driver loop step, decided inside its `select!` and handled outside
/// it.
enum DriverStep {
    Admission(Result<ScopedLiveAdmission, broadcast::error::RecvError>),
    Event(Option<GossipEvent>),
    Sessions,
    Timers,
}

impl GossipDriver {
    async fn run(
        mut self,
        mut live: broadcast::Receiver<ScopedLiveAdmission>,
        mut events: mpsc::Receiver<GossipEvent>,
    ) {
        // A closed broadcast's `recv` is ready on every poll: its arm is
        // disabled once closed, or this loop would spin.
        let mut live_open = true;
        loop {
            let wake = self.next_wake();
            // Admissions first: a session reports a duplicate only after the
            // copy it duplicates was admitted and published, so the core is
            // fed that admission before the report and prunes its sender.
            let step = tokio::select! {
                biased;
                admission = live.recv(), if live_open => DriverStep::Admission(admission),
                event = events.recv() => DriverStep::Event(event),
                () = self.shared.sessions_changed.notified() => DriverStep::Sessions,
                () = timer_due(wake) => DriverStep::Timers,
            };
            // Whatever this step is, the sessions it could concern registered
            // before it happened.
            self.apply_session_changes().await;
            match step {
                DriverStep::Admission(Ok(admission)) => {
                    // SYNC-ROBUST: admissions piling up behind this one mean
                    // this device lags; it becomes a leaf for a while.
                    if live.len() >= GOSSIP_LEAF_BACKLOG {
                        self.shared.lagging();
                    }
                    self.admitted(admission).await;
                }
                DriverStep::Admission(Err(broadcast::error::RecvError::Lagged(_))) => {
                    // The missed admissions travel by anti-entropy alone, but
                    // they may have changed who reads what, and any digest.
                    self.shared.lagging();
                    self.shared.digests().clear();
                    let mut actions = Vec::new();
                    self.refresh_peers(&mut actions).await;
                    self.perform(actions, &InHand::new(), false);
                }
                DriverStep::Admission(Err(broadcast::error::RecvError::Closed)) => {
                    live_open = false;
                }
                DriverStep::Event(Some(event)) => self.handle(event),
                // Every sender is gone: the app and every session of the
                // room.
                DriverStep::Event(None) => {
                    // B6: the room's duplicate table goes with its driver.
                    *self.shared.seen() = GossipSeen::default();
                    return;
                }
                // Applied above.
                DriverStep::Sessions => {}
                DriverStep::Timers => self.fire_timers(),
            }
            // SYNC-ROBUST: the select above prefers admissions, events and
            // sessions, so under a backlog the timer arm may never win;
            // timers -- the core's grafts, the deferred ones and the nudge
            // -- never starve behind a busy branch.
            if self
                .next_wake()
                .is_some_and(|at| at <= tokio::time::Instant::now())
            {
                self.fire_timers();
            }
            #[cfg(test)]
            self.record_core_size();
        }
    }

    /// Test-only (ADR 0055 plan slice M11g): publishes the core's size for
    /// [`ScopedGossipRoom::state_size`]. Every topic the core keeps has a
    /// registered peer that reads it.
    #[cfg(test)]
    fn record_core_size(&self) {
        let topics: BTreeSet<RoomScopeId> = self
            .peers
            .values()
            .flat_map(|state| state.topics.keys().copied())
            .collect();
        let mut size = GossipCoreSize {
            timers: self.timers.len(),
            ..GossipCoreSize::default()
        };
        for stats in topics
            .iter()
            .filter_map(|topic| self.core.topic_stats(topic))
        {
            size.topics += 1;
            size.neighbours += stats.neighbours;
            size.tracked_operations += stats.tracked_operations;
        }
        *self
            .shared
            .core_size
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = size;
    }

    /// The soonest of the core's timers, the next nudge, the next deferred
    /// graft and the next announced operation due for repair.
    fn next_wake(&self) -> Option<tokio::time::Instant> {
        let core = self.timers.peek().map(|Reverse((at, _))| *at);
        let graft = self.deferred_grafts.front().map(|graft| graft.due);
        let missing = self.announced_missing.next_due();
        [core, self.next_nudge(), graft, missing]
            .into_iter()
            .flatten()
            .min()
    }

    /// When the next scope's nudge goes out, while any waits.
    fn next_nudge(&self) -> Option<tokio::time::Instant> {
        self.pulled.values().map(|pulled| pulled.due).min()
    }

    /// Registers the sessions that started and forgets those that ended
    /// since the driver last looked, in order. A started session's peer gets
    /// the topics it may read now (ADR 0055 plan slice S34e), not those it
    /// could read when the session registered: a revoke, kick or ban the
    /// driver handled in between refreshed only the peers already
    /// registered, and the peer would otherwise stay a neighbour of a topic
    /// it lost until the next such admission.
    async fn apply_session_changes(&mut self) {
        let changes = std::mem::take(&mut *self.shared.sessions());
        if changes.is_empty() {
            return;
        }
        let now = gossip_now();
        let mut actions = Vec::new();
        for change in changes {
            match change {
                SessionChange::Join {
                    peer,
                    session,
                    queue,
                } => {
                    let state = self.peers.entry(peer).or_default();
                    state.sessions.push((session, queue));
                    let visible = self.visible_scopes(peer);
                    // The session sent its own heads round as it started.
                    self.update_peer(peer, &visible, false, &mut actions).await;
                }
                SessionChange::Leave { peer, session } => {
                    if let Some(state) = self.peers.get_mut(&peer) {
                        state.sessions.retain(|(id, _)| *id != session);
                        if state.sessions.is_empty() {
                            actions.extend(self.drop_peer(peer, now));
                        }
                    }
                }
            }
        }
        self.perform(actions, &InHand::new(), false);
    }

    /// Feeds one admission to the core (see the module doc), after
    /// recomputing who reads what when it admitted a Space-scope or
    /// channel-authority-scope operation: a new member then hears of it, a
    /// removed one does not. Pulled operations are gathered for their
    /// scopes' nudges instead, unless the admission answers a nudge (plan
    /// slice P1). The digest of every topic it admitted in is dropped first
    /// (see the module doc's "Heads digests").
    #[cfg(feature = "scale-lab")]
    fn lab_note_graft_sent(&self, operation: RoomOperationId, peer: AccountId, at: Instant) {
        let mut tracked = self
            .shared
            .lab_grafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        tracked.insert((operation, peer), at);
        if tracked.len() > GOSSIP_RECENT_CAPACITY
            && let Some(oldest) = tracked
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(key, _)| *key)
        {
            tracked.remove(&oldest);
        }
    }

    #[cfg(feature = "scale-lab")]
    fn lab_graft_verdict(
        &self,
        operation: RoomOperationId,
        from: AccountId,
        now: Instant,
        admitted: u32,
        dropped: u32,
        drop_reason: Option<&'static str>,
    ) {
        let sent = self
            .shared
            .lab_grafts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(operation, from));
        if let Some(sent) = sent {
            crate::lab_support::record(crate::lab_support::LabCounterEvent::GraftAnswerAdmitted {
                device: self.me,
                from,
                operation,
                latency: now.saturating_duration_since(sent),
                admitted,
                dropped,
                drop_reason,
                at: now,
            });
        }
    }

    async fn admitted(&mut self, admission: ScopedLiveAdmission) {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::GossipForward);
        let topics = admission.operations.iter().filter_map(|live| {
            derive_room_scoped_gossip_topic(&live.operation.unsigned.id_body.scope)
                .ok()
                .flatten()
        });
        self.shared.digests().invalidate(topics);
        let mut actions = Vec::new();
        let authority_changed = admission
            .operations
            .iter()
            .any(|live| changes_readers(&live.operation));
        let new_lanes: Vec<RoomScopeIdBody> = admission
            .operations
            .iter()
            .filter(|live| self.new_writer_lane_changes_readers(&live.operation))
            .map(|live| live.operation.unsigned.id_body.scope.clone())
            .collect();
        if authority_changed {
            self.refresh_peers(&mut actions).await;
        } else if !new_lanes.is_empty() {
            // Cache freshness alone must not pull the latest message ahead of
            // its newly authored ANCHORED predecessor on the repair class.
            self.add_writer_lanes(&mut actions, &new_lanes).await;
        }
        let origin = admission.origin;
        let now = gossip_now();
        // The scale lab: the room admitted something, which the rotation
        // counter reads as live traffic for the next 10 s.
        #[cfg(feature = "scale-lab")]
        if !admission.operations.is_empty() {
            crate::lab_support::note_room_admission(self.me, self.room_id, now);
        }
        // Plan slice P1: what a nudge's pull brought is nudged no further.
        let answers_nudge = {
            let nudge_pulls = self.shared.nudge_pulls();
            admission.operations.iter().any(|live| {
                live.path == ScopedAdmissionPath::Pulled
                    && nudge_pulls
                        .get(&live.operation.unsigned.operation_id, now)
                        .is_some()
            })
        };
        let app = self.app.upgrade();
        let mut in_hand = InHand::new();
        let mut authored: BTreeMap<RoomScopeId, RoomScopeIdBody> = BTreeMap::new();
        // SYNC-ROBUST: a lagging device announces what it forwards.
        let leaf = self.shared.is_leaf();
        self.expire_awaiting();
        for live in admission.operations {
            let id = live.operation.unsigned.operation_id;
            // What anti-entropy pulled is not entered (B6).
            let arrival =
                self.shared
                    .seen()
                    .admitted(id, now, live.path != ScopedAdmissionPath::Pulled);
            #[cfg(feature = "scale-lab")]
            match live.path {
                ScopedAdmissionPath::Pushed { from, .. } => {
                    self.lab_graft_verdict(id, from, now, 1, 0, None)
                }
                ScopedAdmissionPath::Released => {
                    if let Some(GossipArrival { from, .. }) = arrival {
                        self.lab_graft_verdict(id, from, now, 1, 0, None);
                    }
                }
                _ => {}
            }
            let scope = live.operation.unsigned.id_body.scope;
            let Ok(Some(topic)) = derive_room_scoped_gossip_topic(&scope) else {
                continue;
            };
            // ADR 0055 plan slice S46g (design section 6.1): content its
            // index holds back travels by anti-entropy alone.
            if !forwards(app.as_deref(), self.room_id, id) {
                #[cfg(feature = "scale-lab")]
                crate::lab_support::record(crate::lab_support::LabCounterEvent::ForwardHeldBack {
                    device: self.me,
                    operation: id,
                    kind: live.operation.unsigned.id_body.operation_kind.code(),
                    at: now,
                });
                continue;
            }
            let fed = match live.path {
                ScopedAdmissionPath::Broadcast => {
                    if let Ok(scope_id) = derive_room_scope_id(&scope) {
                        authored.insert(scope_id, scope);
                    }
                    self.core.broadcast(topic, id, now)
                }
                ScopedAdmissionPath::Pushed { from, round } => {
                    let forwards = self.forward_push(topic, from, id, round, now);
                    announced_only(forwards, leaf)
                }
                // Forwarded when it first arrived by eager push; otherwise it
                // arrived by pull, so it is nudged like one, from no peer.
                ScopedAdmissionPath::Released => match arrival {
                    Some(GossipArrival { from, round }) => {
                        let forwards = self.forward_push(topic, from, id, round, now);
                        announced_only(forwards, leaf)
                    }
                    None => {
                        if !answers_nudge {
                            self.note_pulled(scope, id, None::<AccountId>, now);
                        }
                        Vec::new()
                    }
                },
                ScopedAdmissionPath::Pulled => {
                    if !answers_nudge {
                        let pusher = arrival.map(|pushed| pushed.from);
                        self.note_pulled(scope, id, origin.into_iter().chain(pusher), now);
                    }
                    Vec::new()
                }
            };
            actions.extend(fed);
            // Second copies that arrived while it was being admitted prune
            // their senders now, the core having taken the admission.
            for (copy_topic, copy) in self.awaiting.take(&id) {
                if self.is_neighbour(copy.from, copy_topic) {
                    actions.extend(self.core.duplicate_push(copy_topic, copy.from, id, now));
                }
            }
            in_hand.insert(id, live.operation);
        }
        self.perform(actions, &in_hand, false);
        self.tell_siblings(authored);
    }

    /// Test round 1, T1: sends every session with another device of the
    /// local account the Heads of `scopes`, which operations this device
    /// authored just grew, on the control class, so the sibling asks for
    /// what it lacks at once, as on a nudge. The core never takes a sibling
    /// for a neighbour -- it shares this device's account -- and a member
    /// that took such an operation from this device forwards it to no device
    /// of the account it came from, so the sibling used to hear of it only at
    /// its next anti-entropy round.
    fn tell_siblings(&mut self, scopes: BTreeMap<RoomScopeId, RoomScopeIdBody>) {
        if scopes.is_empty() || !self.peers.contains_key(&self.me) {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let mut ended = BTreeSet::new();
        for scope in scopes.into_values() {
            match sync::heads_frames(app.store(), scope) {
                Ok(frames) => {
                    for frame in frames {
                        self.send_control_frame(self.me, frame, &mut ended);
                    }
                }
                Err(error) => tracing::debug!(
                    room = ?self.room_id,
                    ?error,
                    "scoped gossip: reading an authored scope's heads failed"
                ),
            }
        }
        let now = gossip_now();
        let actions = ended
            .into_iter()
            .flat_map(|peer| self.drop_peer(peer, now))
            .collect();
        self.perform(actions, &InHand::new(), false);
    }

    /// Lets go of the second copies that waited [`GOSSIP_VERDICT_WAIT`] in
    /// vain; one whose operation waits pending is noted as its arrival.
    fn expire_awaiting(&mut self) {
        let expired = self.awaiting.expired(tokio::time::Instant::now());
        if expired.is_empty() {
            return;
        }
        let mut seen = self.shared.seen();
        for (operation, copies) in expired {
            if seen.peek(&operation) == Some(SeenState::Pending)
                && let Some((_, arrival)) = copies.first()
            {
                seen.note_arrival(&operation, *arrival);
            }
        }
    }

    /// Feeds the core `operation`, admitted here after `from` pushed it on
    /// `topic` at `round`: forwarded along the tree, or broadcast from here
    /// when `from` is no neighbour of `topic` -- its session ended since --
    /// so it still spreads.
    fn forward_push(
        &mut self,
        topic: RoomScopeId,
        from: AccountId,
        operation: RoomOperationId,
        round: u16,
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        if self.is_neighbour(from, topic) {
            self.core.admitted_push(topic, from, operation, round, now)
        } else {
            self.core.broadcast(topic, operation, now)
        }
    }

    /// Whether `peer` is one of `topic`'s neighbours in the core: registered
    /// and able to read it.
    fn is_neighbour(&self, peer: AccountId, topic: RoomScopeId) -> bool {
        self.peers
            .get(&peer)
            .is_some_and(|state| state.topics.contains_key(&topic))
    }

    /// Adds `scope`, which the pulled `operation` grew, to its nudge, due
    /// [`GOSSIP_PULL_NUDGE_DELAY`] from now, or [`GOSSIP_PULL_NUDGE_WINDOW`]
    /// after the scope's last nudge when that is later (plan slice P1).
    /// `holders` are peers known to hold `operation` -- the one it was
    /// pulled from, one that pushed it -- and every neighbour that announced
    /// it joins them; the nudge leaves out the peers known to hold every
    /// operation it answers.
    fn note_pulled(
        &mut self,
        scope: RoomScopeIdBody,
        operation: RoomOperationId,
        holders: impl IntoIterator<Item = AccountId>,
        now: Instant,
    ) {
        let Ok(scope_id) = derive_room_scope_id(&scope) else {
            return;
        };
        let mut holders: BTreeSet<AccountId> = holders.into_iter().collect();
        if let Some(announced) = self.shared.announced().get(&operation, now) {
            holders.extend(announced.peers.iter().copied());
        }
        match self.pulled.entry(scope_id) {
            btree_map::Entry::Vacant(entry) => {
                let soonest = tokio::time::Instant::now() + GOSSIP_PULL_NUDGE_DELAY;
                let due = self.nudged.get(&scope_id).map_or(soonest, |nudged| {
                    soonest.max(*nudged + GOSSIP_PULL_NUDGE_WINDOW)
                });
                entry.insert(PulledScope {
                    scope,
                    holders,
                    due,
                });
            }
            btree_map::Entry::Occupied(mut entry) => {
                entry
                    .get_mut()
                    .holders
                    .retain(|peer| holders.contains(peer));
            }
        }
    }

    /// Handles one event a session sent. One from a peer that is no
    /// neighbour of its topic -- one that may not read it -- is ignored, as
    /// the core would. A graft's answer is pushed to its sender even while
    /// it is congested (see the module doc's "Congested peers and lagging
    /// devices").
    fn handle(&mut self, event: GossipEvent) {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::GossipReceive);
        let (sender, sender_topic) = event.sender();
        if !self.is_neighbour(sender, sender_topic) {
            #[cfg(feature = "scale-lab")]
            if let GossipEvent::Graft {
                from, operation, ..
            } = event
            {
                crate::lab_support::record(crate::lab_support::LabCounterEvent::GraftLost {
                    device: self.me,
                    from,
                    operation,
                    reason: "non-neighbour",
                    at: gossip_now(),
                });
            }
            return;
        }
        let now = gossip_now();
        let requested = matches!(event, GossipEvent::Graft { .. });
        let mut actions = Vec::new();
        let mut in_hand = InHand::new();
        match event {
            #[cfg(feature = "scale-lab")]
            GossipEvent::LabGraftProbe {
                from,
                topic,
                operation,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                // Deliberately request a held operation even on a leaf. The normal deferred
                // path suppresses held ids, so this fixture uses the same real control queue.
                let frame = gossip_frame(RoomScopedFrameKind::GossipGraft {
                    topic,
                    operation_id: Some(operation),
                    round: 0,
                });
                let queued = self
                    .writers(from)
                    .into_iter()
                    .any(|queue| matches!(queue.enqueue_control(frame.clone()), Ok(true)));
                if queued {
                    self.lab_note_graft_sent(operation, from, now);
                    crate::lab_support::record(crate::lab_support::LabCounterEvent::GraftSent {
                        device: self.me,
                        to: from,
                        topic,
                        operation,
                        at: now,
                    });
                }
                let _ = reply.send(queued);
                return;
            }
            GossipEvent::Duplicates {
                from,
                topic,
                operations,
                awaiting,
            } => {
                for id in operations {
                    actions.extend(self.core.duplicate_push(topic, from, id, now));
                }
                self.expire_awaiting();
                let at = tokio::time::Instant::now();
                for (id, round) in awaiting {
                    let arrival = GossipArrival { from, round };
                    let state = self.shared.seen().peek(&id);
                    match state {
                        Some(SeenState::InFlight) => self.awaiting.insert(id, topic, arrival, at),
                        Some(SeenState::Admitted { at: admitted }) => {
                            if within_duplicate_window(now, admitted) {
                                actions.extend(self.core.duplicate_push(topic, from, id, now));
                            }
                        }
                        Some(SeenState::Pending) => self.shared.seen().note_arrival(&id, arrival),
                        Some(SeenState::Rejected) | None => {}
                    }
                }
            }
            GossipEvent::IHave {
                from,
                topic,
                announcements,
            } => {
                let unknown = self.unknown(from, topic, announcements);
                if !unknown.is_empty() {
                    actions.extend(self.core.ihave(topic, from, &unknown, now));
                    let at = tokio::time::Instant::now();
                    for announcement in &unknown {
                        self.announced_missing
                            .note(announcement.operation, topic, from, at);
                    }
                    // SYNC-ROBUST (PB-D): an eager neighbour that announces
                    // instead of pushing -- it lags, or its queue toward us is
                    // congested -- is not going to push; it is grafted at
                    // once, not after the core's graft timeout.
                    if self.core.is_eager(&topic, from) {
                        actions.extend(unknown.iter().map(|announcement| {
                            RoomGossipAction::Graft {
                                topic,
                                to: from,
                                operation: Some(announcement.operation),
                                round: announcement.round,
                            }
                        }));
                    }
                }
            }
            GossipEvent::Graft {
                from,
                topic,
                operation,
                round,
            } => {
                let grafted = self.core.graft(topic, from, operation, round, now);
                // An operation the core no longer caches is pushed from the
                // store, the way a `WantOps` is answered.
                let stale = operation.filter(|id| !answers(&grafted, from, *id));
                #[cfg(feature = "scale-lab")]
                {
                    self.lab_answer = Some(LabGraftAnswer {
                        operation,
                        peer: Some(from),
                        topic: Some(topic),
                        ..Default::default()
                    });
                }
                actions.extend(grafted);

                if let Some(id) = stale
                    && let Some(found) = self.readable_operation(from, topic, id)
                {
                    actions.push(RoomGossipAction::Push {
                        topic,
                        to: from,
                        operation: id,
                        round,
                    });
                    in_hand.insert(id, found);
                }
                #[cfg(feature = "scale-lab")]
                if let Some(id) = stale
                    && !in_hand.contains_key(&id)
                {
                    let scopes = self.readable_scopes(from, topic);
                    let scope_miss = self.app.upgrade().is_some_and(|app| {
                        lab_proven_scope_miss(app.store(), self.room_id, &scopes, id)
                    });
                    if let Some(answer) = &mut self.lab_answer {
                        if scope_miss {
                            answer.skipped_no_scope += 1;
                        } else {
                            answer.skipped_lookup_miss += 1;
                        }
                    }
                }
            }
            GossipEvent::Prune { from, topic } => {
                actions.extend(self.core.prune(topic, from, now));
            }
        }
        self.perform(actions, &in_hand, requested);
        #[cfg(feature = "scale-lab")]
        if let Some(answer) = self.lab_answer.take() {
            crate::lab_support::record(crate::lab_support::LabCounterEvent::GraftAnswered {
                device: self.me,
                to: sender,
                topic: sender_topic,
                operation: answer.operation,
                operations: answer.operations.len() as u32,
                frames: answer.frames,
                skipped_no_scope: answer.skipped_no_scope,
                skipped_lookup_miss: answer.skipped_lookup_miss,
                skipped_object: answer.skipped_object,
                refused: answer.refused,
                at: answer.accepted_at.unwrap_or(now),
            });
        }
    }

    /// Makes `peer`'s topics those `visible` spans: it becomes a neighbour of
    /// each topic it gained and stops being one of each topic it lost. With
    /// `heads_on_growth`, a peer whose visible scopes grew also gets a heads
    /// round for all of them at once -- plan slice S16's check.
    async fn update_peer(
        &mut self,
        peer: AccountId,
        visible: &[RoomScopeIdBody],
        heads_on_growth: bool,
        actions: &mut Vec<RoomGossipAction>,
    ) {
        let now = gossip_now();
        let topics = topic_scopes(visible);
        let Some(state) = self.peers.get_mut(&peer) else {
            return;
        };
        let known: BTreeSet<RoomScopeId> = state.topics.values().flatten().copied().collect();
        let grew = topics
            .values()
            .flatten()
            .any(|scope| !known.contains(scope));
        let lost: Vec<RoomScopeId> = state
            .topics
            .keys()
            .filter(|topic| !topics.contains_key(*topic))
            .copied()
            .collect();
        let gained: Vec<RoomScopeId> = topics
            .keys()
            .filter(|topic| !state.topics.contains_key(*topic))
            .copied()
            .collect();
        let readable: BTreeSet<RoomScopeId> = topics.keys().copied().collect();
        state.topics = topics;
        // Test round 1, N2: what the peer's sessions still hold of a topic it
        // lost is never written, and nothing more of it is taken until it
        // reads the topic again (`super::writer`'s module doc, "Authority
        // loss").
        if !lost.is_empty() || !gained.is_empty() {
            for queue in state
                .sessions
                .iter()
                .filter_map(|(_, queue)| queue.upgrade())
            {
                queue.withhold_topics(&lost);
                queue.release_topics(&gained);
            }
        }
        self.shared.set_peer_topics(peer, readable);
        for topic in lost {
            actions.extend(self.core.neighbour_down(topic, peer, now));
        }
        for topic in gained {
            actions.extend(self.core.neighbour_up(topic, peer, now));
        }
        if heads_on_growth && grew {
            self.send_heads(peer, visible).await;
        }
    }

    /// Every scope `peer` may read now, by this device's state; none when
    /// that cannot be read, so a newly registered peer neighbours no topic
    /// until the next refresh rather than one it may have lost.
    fn visible_scopes(&self, peer: AccountId) -> Vec<RoomScopeIdBody> {
        let Some(app) = self.app.upgrade() else {
            return Vec::new();
        };
        sync::visible_scopes_for_peer(&app, self.room_id, peer).unwrap_or_else(|error| {
            tracing::debug!(
                room = ?self.room_id,
                ?peer,
                ?error,
                "scoped gossip: reading what a new session's peer may see failed; it reads nothing \
                 until the next refresh"
            );
            Vec::new()
        })
    }

    /// Recomputes every registered peer's topics from this device's state.
    async fn refresh_peers(&mut self, actions: &mut Vec<RoomGossipAction>) {
        self.refresh_peers_with_heads(actions, true).await;
    }

    async fn refresh_peers_with_heads(
        &mut self,
        actions: &mut Vec<RoomGossipAction>,
        heads_on_growth: bool,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let peers: Vec<AccountId> = self.peers.keys().copied().collect();
        for peer in peers {
            match sync::visible_scopes_for_peer(&app, self.room_id, peer) {
                Ok(visible) => {
                    self.update_peer(peer, &visible, heads_on_growth, actions)
                        .await
                }
                Err(error) => {
                    tracing::debug!(
                        room = ?self.room_id,
                        ?peer,
                        ?error,
                        "scoped gossip: reading what a peer may see failed; keeping its topics"
                    );
                }
            }
        }
    }

    /// 0.0.3 review S1: a member's first message in a channel adds one writer lane, and only
    /// that lane changes who reads what. Each registered peer gets one point visibility check
    /// ([`sync::writer_lane_visible`]) and a sorted insert, instead of a recompute of its whole
    /// visible set (every channel's lanes, thousands in a large Space) on this room's one
    /// gossip task. A peer that would gain a whole topic, or whose check fails, is recomputed
    /// through the ordinary path, as before.
    async fn add_writer_lanes(
        &mut self,
        actions: &mut Vec<RoomGossipAction>,
        lanes: &[RoomScopeIdBody],
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let Ok(state) = governance::state(&app, self.room_id) else {
            self.refresh_peers_with_heads(actions, false).await;
            return;
        };
        let peers: Vec<AccountId> = self.peers.keys().copied().collect();
        let mut recompute = BTreeSet::new();
        for lane in lanes {
            let (Some(channel), Some(account), Some(membership)) = (
                lane.channel_id,
                lane.subject_account_id,
                lane.authority_grant_id,
            ) else {
                recompute.extend(peers.iter().copied());
                continue;
            };
            let (Ok(scope_id), Ok(Some(topic))) = (
                derive_room_scope_id(lane),
                derive_room_scoped_gossip_topic(lane),
            ) else {
                continue;
            };
            for peer in &peers {
                if recompute.contains(peer) {
                    continue;
                }
                match sync::writer_lane_visible(
                    app.store(),
                    &state,
                    self.room_id,
                    channel,
                    account,
                    membership,
                    *peer,
                ) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => {
                        recompute.insert(*peer);
                        continue;
                    }
                }
                let Some(peer_state) = self.peers.get_mut(peer) else {
                    continue;
                };
                match peer_state.topics.get_mut(&topic) {
                    Some(scopes) => {
                        if let Err(at) = scopes.binary_search(&scope_id) {
                            scopes.insert(at, scope_id);
                        }
                    }
                    // A whole new topic for this peer: neighbours and queues change too.
                    None => {
                        recompute.insert(*peer);
                    }
                }
            }
        }
        for peer in recompute {
            match sync::visible_scopes_for_peer(&app, self.room_id, peer) {
                Ok(visible) => self.update_peer(peer, &visible, false, actions).await,
                Err(error) => tracing::debug!(
                    room = ?self.room_id,
                    ?peer,
                    ?error,
                    "scoped gossip: reading what a peer may see failed; keeping its topics"
                ),
            }
        }
    }

    /// Writer lanes can first appear after sessions registered. A fresh peer's
    /// cache must not mask an older peer's missing lane. Recompute permissions
    /// through the ordinary visibility path, never append a scope directly.
    fn new_writer_lane_changes_readers(&self, operation: &SignedRoomScopedOperation) -> bool {
        let scope = &operation.unsigned.id_body.scope;
        if scope.kind != RoomScopeKind::WRITER_LANE {
            return false;
        }
        let Ok(scope_id) = derive_room_scope_id(scope) else {
            return false;
        };
        let Ok(Some(topic)) = derive_room_scoped_gossip_topic(scope) else {
            return false;
        };
        lane_absent_from_peer_cache(&self.peers, topic, scope_id)
            && self
                .app
                .upgrade()
                .is_some_and(|app| writer_lane_channel_is_live(&app, scope))
    }

    /// Sends every session of `peer` a heads round for `visible`.
    async fn send_heads(&mut self, peer: AccountId, visible: &[RoomScopeIdBody]) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        for queue in self.writers(peer) {
            if let Err(error) = sync::send_heads_for_scopes(app.store(), visible, &queue).await {
                tracing::debug!(
                    room = ?self.room_id,
                    ?peer,
                    ?error,
                    "scoped gossip: a heads round for grown visibility failed"
                );
            }
        }
    }

    /// Hands the core every timer whose instant has passed, then sends the
    /// deferred grafts and the nudge that are due.
    fn fire_timers(&mut self) {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::GossipTimers);
        let now = tokio::time::Instant::now();
        let mut actions = Vec::new();
        while let Some(Reverse((at, timer))) = self.timers.peek().copied()
            && at <= now
        {
            self.timers.pop();
            actions.extend(self.core.timer_fired(timer, now.into_std()));
        }
        self.perform(actions, &InHand::new(), false);
        self.send_deferred_grafts(now);
        self.repair_announced_missing(now);
        if self.next_nudge().is_some_and(|at| at <= now) {
            self.nudge(now);
        }
    }

    /// SYNC-ROBUST (PB-D): hands the room's repairs every announced
    /// operation whose grace ended by `now` and that this device still
    /// lacks, its announcer asked first ([`AnnouncedMissing`]).
    fn repair_announced_missing(&mut self, now: tokio::time::Instant) {
        let due = self.announced_missing.due(now);
        if due.is_empty() {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let missing: Vec<(RoomOperationId, RoomScopeId, bool, Vec<AccountId>)> = due
            .into_iter()
            .filter(|(operation, topic, announcers)| {
                // An announcer whose sessions ended no longer names the
                // topic's scopes; every remaining neighbour's do.
                let scopes = match announcers
                    .iter()
                    .find(|announcer| self.peers.contains_key(announcer))
                {
                    Some(announcer) => self.readable_scopes(*announcer, *topic),
                    None => self.topic_scopes(*topic),
                };
                let unseen = self.shared.seen().peek(operation).is_none();
                !scopes.is_empty() && unseen && !holds(app.store(), &scopes, *operation)
            })
            .map(|(operation, topic, announcers)| {
                (
                    operation,
                    topic,
                    Some(topic) == self.space_topic,
                    announcers,
                )
            })
            .collect();
        app.scoped_room_runtime
            .repairs()
            .want_announced(self.room_id, &missing);
    }

    /// SYNC-ROBUST: defers a leaf's graft of `operation` from `to` on `topic`
    /// by [`GOSSIP_LEAF_GRAFT_DELAY`] -- the core's grafts of it from other
    /// announcers each wait their own turn -- the caller having checked it is
    /// the only one ([`RecentGrafts`]); past [`GOSSIP_DEFERRED_GRAFTS`] the
    /// oldest is dropped.
    fn defer_graft(
        &mut self,
        topic: RoomScopeId,
        to: AccountId,
        operation: RoomOperationId,
        round: u16,
    ) {
        self.deferred_grafts.push_back(DeferredGraft {
            due: tokio::time::Instant::now() + GOSSIP_LEAF_GRAFT_DELAY,
            topic,
            to,
            operation,
            round,
        });
        if self.deferred_grafts.len() > GOSSIP_DEFERRED_GRAFTS
            && self.deferred_grafts.pop_front().is_some()
        {
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(
                super::metrics::SessionEvent::GossipGraftDeferredDropped,
            );
        }
    }

    /// SYNC-ROBUST: sends every deferred graft due at `now` whose operation
    /// this device still lacks, to its announcer while it neighbours the
    /// topic.
    fn send_deferred_grafts(&mut self, now: tokio::time::Instant) {
        let mut ended = BTreeSet::new();
        while let Some(graft) = self.deferred_grafts.front().copied()
            && graft.due <= now
        {
            self.deferred_grafts.pop_front();
            let announced = RoomGossipAnnouncement {
                operation: graft.operation,
                round: graft.round,
            };
            if !self.is_neighbour(graft.to, graft.topic)
                || self
                    .unknown(graft.to, graft.topic, vec![announced])
                    .is_empty()
            {
                continue;
            }
            let kind = RoomScopedFrameKind::GossipGraft {
                topic: graft.topic,
                operation_id: Some(graft.operation),
                round: graft.round,
            };
            self.send_control(graft.to, kind, &mut ended);
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(
                super::metrics::SessionEvent::GossipGraftDeferredSent,
            );
            // The scale lab's graft counter: a deferred graft that went out.
            #[cfg(feature = "scale-lab")]
            {
                self.lab_note_graft_sent(graft.operation, graft.to, now.into_std());
                crate::lab_support::record(crate::lab_support::LabCounterEvent::GraftSent {
                    device: self.me,
                    to: graft.to,
                    topic: graft.topic,
                    operation: graft.operation,
                    at: now.into_std(),
                });
            }
        }
        let at = gossip_now();
        let actions = ended
            .into_iter()
            .flat_map(|peer| self.drop_peer(peer, at))
            .collect();
        self.perform(actions, &InHand::new(), false);
    }

    /// Sends each registered peer the Heads of every scope whose nudge is due
    /// at `now` that it may read, bar the scopes whose pulled operations it
    /// is known to hold, on the control class (see the module doc's "Pulled
    /// operations").
    fn nudge(&mut self, now: tokio::time::Instant) {
        self.nudged
            .retain(|_, nudged| now.saturating_duration_since(*nudged) < GOSSIP_PULL_NUDGE_WINDOW);
        let due: Vec<RoomScopeId> = self
            .pulled
            .iter()
            .filter(|(_, pulled)| pulled.due <= now)
            .map(|(scope_id, _)| *scope_id)
            .collect();
        let mut pulled = BTreeMap::new();
        for scope_id in due {
            if let Some(scope) = self.pulled.remove(&scope_id) {
                self.nudged.insert(scope_id, now);
                pulled.insert(scope_id, scope);
            }
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let mut heads: BTreeMap<RoomScopeId, Vec<RoomScopedFrame>> = BTreeMap::new();
        for (scope_id, pulled_scope) in &pulled {
            match sync::heads_frames(app.store(), pulled_scope.scope) {
                Ok(frames) => {
                    heads.insert(*scope_id, frames);
                }
                Err(error) => {
                    tracing::debug!(
                        room = ?self.room_id,
                        ?error,
                        "scoped gossip: reading a pulled scope's heads failed"
                    );
                }
            }
        }
        let nudges: Vec<(AccountId, Vec<RoomScopedFrame>)> = self
            .peers
            .iter()
            .map(|(peer, state)| {
                let frames = pulled
                    .iter()
                    .filter(|(scope_id, pulled_scope)| {
                        !pulled_scope.holders.contains(peer) && state.reads(scope_id)
                    })
                    .filter_map(|(scope_id, _)| heads.get(scope_id))
                    .flatten()
                    .cloned()
                    .collect();
                (*peer, frames)
            })
            .collect();
        let mut ended = BTreeSet::new();
        for (peer, frames) in nudges {
            for frame in frames {
                self.send_control_frame(peer, frame, &mut ended);
            }
        }
        let now = gossip_now();
        let actions = ended
            .into_iter()
            .flat_map(|peer| self.drop_peer(peer, now))
            .collect();
        self.perform(actions, &InHand::new(), false);
    }

    /// Performs the core's `actions`, the pushes grouped per peer and topic,
    /// on every session of each peer that still has a writer ([`Self::writers`]).
    /// A peer none of whose sessions does leaves every topic, and what that
    /// asks for is performed too. `requested` marks the pushes as a graft's
    /// answer. SYNC-ROBUST: a leaf defers a graft naming an operation (see
    /// the module doc's "Congested peers and lagging devices").
    fn perform(&mut self, actions: Vec<RoomGossipAction>, in_hand: &InHand, requested: bool) {
        let leaf = self.shared.is_leaf();
        let mut actions = actions;
        while !actions.is_empty() {
            let mut pushes: BTreeMap<(AccountId, RoomScopeId), Vec<RoomGossipAnnouncement>> =
                BTreeMap::new();
            let mut ended = BTreeSet::new();
            for action in actions {
                match action {
                    RoomGossipAction::Push {
                        topic,
                        to,
                        operation,
                        round,
                    } => {
                        let pushed = RoomGossipAnnouncement { operation, round };
                        pushes.entry((to, topic)).or_default().push(pushed);
                    }
                    RoomGossipAction::IHave {
                        topic,
                        to,
                        announcements,
                    } => self.announce(to, topic, &announcements, &mut ended),
                    RoomGossipAction::Graft {
                        topic,
                        to,
                        operation,
                        round,
                    } => {
                        #[cfg(feature = "scale-lab")]
                        let mut lab_sent_at = None;
                        if let Some(operation) = operation {
                            // One graft per operation and announcer: the
                            // core's timer graft of an operation grafted at
                            // once, or deferred, goes no further.
                            let now = tokio::time::Instant::now();
                            if !self.grafted.note(operation, to, now) {
                                continue;
                            }
                            if leaf {
                                self.defer_graft(topic, to, operation, round);
                                continue;
                            }
                            #[cfg(feature = "scale-lab")]
                            {
                                lab_sent_at = Some((operation, now.into_std()));
                            }
                        }
                        let graft = RoomScopedFrameKind::GossipGraft {
                            topic,
                            operation_id: operation,
                            round,
                        };
                        self.send_control(to, graft, &mut ended);
                        // The scale lab's graft counter: a graft naming an
                        // operation that went out.
                        #[cfg(feature = "scale-lab")]
                        if let Some((operation, at)) = lab_sent_at {
                            self.lab_note_graft_sent(operation, to, at);
                            crate::lab_support::record(
                                crate::lab_support::LabCounterEvent::GraftSent {
                                    device: self.me,
                                    to,
                                    topic,
                                    operation,
                                    at,
                                },
                            );
                        }
                    }
                    RoomGossipAction::Prune { topic, to } => {
                        let prune = RoomScopedFrameKind::GossipPrune { topic };
                        self.send_control(to, prune, &mut ended);
                    }
                    RoomGossipAction::ScheduleTimer { at, timer } => {
                        let at = tokio::time::Instant::from_std(at);
                        self.timers.push(Reverse((at, timer)));
                    }
                    // Admission already delivered it here.
                    RoomGossipAction::Delivered { .. } => {}
                }
            }
            for ((to, topic), entries) in pushes {
                self.push(to, topic, entries, in_hand, requested, &mut ended);
            }
            let now = gossip_now();
            actions = ended
                .into_iter()
                .flat_map(|peer| self.drop_peer(peer, now))
                .collect();
        }
    }

    /// Pushes `entries` to `peer` on `topic` in as few `GossipPush` frames as
    /// their bounds allow. An operation comes from `in_hand` or else from the
    /// scopes of `topic` the peer may read; one found in neither is skipped,
    /// and so is one whose channel object cannot be read. A frame the live
    /// class refuses -- the peer is congested -- is announced to the peer
    /// instead, so it can still graft what it lacks; a graft's answer
    /// (`requested`) is taken all the same.
    fn push(
        &mut self,
        peer: AccountId,
        topic: RoomScopeId,
        entries: Vec<RoomGossipAnnouncement>,
        in_hand: &InHand,
        requested: bool,
        ended: &mut BTreeSet<AccountId>,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let store = app.store();
        let scopes = self.readable_scopes(peer, topic);
        // ADR 0055 plan slice S46g (O3): a channel object goes only to a
        // peer that reads its publication.
        let mut entitlement = objects::ObjectEntitlement::new(peer);
        let mut frames = Vec::new();
        let mut frame = PushFrame::default();
        for entry in entries {
            let operation = match in_hand.get(&entry.operation) {
                Some(operation) => operation.clone(),
                None => match stored_operation(store, &scopes, entry.operation) {
                    Some(operation) => operation,
                    None => {
                        #[cfg(feature = "scale-lab")]
                        if let Some(answer) = self.lab_answer.as_mut().filter(|answer| {
                            answer.peer == Some(peer) && answer.topic == Some(topic)
                        }) {
                            if lab_proven_scope_miss(store, self.room_id, &scopes, entry.operation)
                            {
                                answer.skipped_no_scope += 1;
                            } else {
                                answer.skipped_lookup_miss += 1;
                            }
                        }
                        continue;
                    }
                },
            };
            let object = match entitlement.sends(&app, self.room_id, &operation) {
                Ok(true) => sync::resolve_object_for_operation(store, &operation),
                Ok(false) => Ok(None),
                Err(error) => Err(error.into()),
            };
            let Ok(object) = object else {
                #[cfg(feature = "scale-lab")]
                if let Some(answer) = self
                    .lab_answer
                    .as_mut()
                    .filter(|answer| answer.peer == Some(peer) && answer.topic == Some(topic))
                {
                    answer.skipped_object += 1;
                }
                continue;
            };
            if frame.is_full(object.is_some()) {
                frames.push(std::mem::take(&mut frame));
            }
            frame.entries.push(RoomScopedGossipPushEntry {
                round: entry.round,
                operation,
            });
            frame.objects.extend(object);
        }
        if !frame.entries.is_empty() {
            frames.push(frame);
        }
        for frame in frames {
            let queues = self.writers(peer);
            if queues.is_empty() {
                #[cfg(feature = "scale-lab")]
                if let Some(answer) = self
                    .lab_answer
                    .as_ref()
                    .filter(|answer| answer.peer == Some(peer) && answer.topic == Some(topic))
                {
                    crate::lab_support::record(crate::lab_support::LabCounterEvent::GraftLost {
                        device: self.me,
                        from: peer,
                        operation: answer.operation,
                        reason: "no-writer",
                        at: gossip_now(),
                    });
                }
                ended.insert(peer);
                return;
            }
            let announcements = frame.announcements();
            let Some(frame) = frame.into_frame(topic) else {
                continue;
            };
            let mut refused = false;
            #[cfg(feature = "scale-lab")]
            let enqueue_at = gossip_now();
            #[cfg(feature = "scale-lab")]
            let mut accepted = false;
            for queue in queues {
                match queue.enqueue_push(frame.clone(), requested) {
                    Ok(true) => {
                        #[cfg(feature = "scale-lab")]
                        {
                            accepted = true;
                        }
                    }
                    Ok(false) => refused = true,
                    Err(error) => {
                        tracing::debug!(
                            room = ?self.room_id,
                            ?peer,
                            ?error,
                            "scoped gossip: a push did not encode"
                        );
                    }
                }
            }
            #[cfg(feature = "scale-lab")]
            if let Some(answer) = self
                .lab_answer
                .as_mut()
                .filter(|answer| answer.peer == Some(peer) && answer.topic == Some(topic))
            {
                answer.refused += u32::from(refused);
                if accepted {
                    answer.accepted_at.get_or_insert(enqueue_at);
                    answer.frames += 1;
                    answer
                        .operations
                        .extend(announcements.iter().map(|entry| entry.operation));
                }
            }
            // A device of the peer is behind: it hears of them instead, and
            // grafts.
            if refused {
                self.announce(peer, topic, &announcements, ended);
            }
        }
    }

    /// Announces `announcements` to `peer` on `topic`: each operation once,
    /// ascending, at most [`ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS`] per
    /// frame.
    fn announce(
        &mut self,
        peer: AccountId,
        topic: RoomScopeId,
        announcements: &[RoomGossipAnnouncement],
        ended: &mut BTreeSet<AccountId>,
    ) {
        let mut entries: Vec<RoomScopedGossipAnnouncement> = announcements
            .iter()
            .map(|announcement| RoomScopedGossipAnnouncement {
                operation_id: announcement.operation,
                round: announcement.round,
            })
            .collect();
        entries.sort_unstable_by_key(|entry| (entry.operation_id, entry.round));
        entries.dedup_by_key(|entry| entry.operation_id);
        for chunk in entries.chunks(ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS) {
            let Ok(announcements) = RoomScopedGossipAnnouncements::new(chunk.to_vec()) else {
                continue;
            };
            let ihave = RoomScopedFrameKind::GossipIHave {
                topic,
                announcements,
            };
            self.send_control(peer, ihave, ended);
        }
    }

    /// Sends `kind` to `peer` on the control class; see
    /// [`Self::send_control_frame`].
    fn send_control(
        &mut self,
        peer: AccountId,
        kind: RoomScopedFrameKind,
        ended: &mut BTreeSet<AccountId>,
    ) {
        self.send_control_frame(peer, gossip_frame(kind), ended);
    }

    /// Sends `frame` to every session of `peer` on the control class, which
    /// coalesces it with the frame of its kind and topic waiting there. One
    /// the class drops past its cap is lost; grafts and anti-entropy recover
    /// what it carried.
    fn send_control_frame(
        &mut self,
        peer: AccountId,
        frame: RoomScopedFrame,
        ended: &mut BTreeSet<AccountId>,
    ) {
        let queues = self.writers(peer);
        if queues.is_empty() {
            ended.insert(peer);
            return;
        }
        for queue in queues {
            match queue.enqueue_control(frame.clone()) {
                Ok(true) => {}
                Ok(false) => tracing::debug!(
                    room = ?self.room_id,
                    ?peer,
                    "scoped gossip: a peer's control frames passed their cap; one was dropped"
                ),
                Err(error) => {
                    tracing::debug!(
                        room = ?self.room_id,
                        ?peer,
                        ?error,
                        "scoped gossip: a control frame did not encode"
                    );
                }
            }
        }
    }

    /// The writer queue of every session of `peer` that still has one,
    /// forgetting the sessions that ended; none once none has. Every device
    /// of a peer account holds a session of its own (ADR 0055 plan slice
    /// S37d) and a store of its own, so each gets what the peer is sent:
    /// sending only the newest session left the account's other online
    /// devices to learn of the room's operations at their next anti-entropy
    /// round (test round 1, T1).
    fn writers(&mut self, peer: AccountId) -> Vec<WriterQueue> {
        let Some(state) = self.peers.get_mut(&peer) else {
            return Vec::new();
        };
        let mut queues = Vec::with_capacity(state.sessions.len());
        state.sessions.retain(|(_, queue)| match queue.upgrade() {
            Some(queue) => {
                queues.push(queue);
                true
            }
            None => false,
        });
        queues
    }

    /// `peer` has no session with a writer left: it leaves every topic.
    fn drop_peer(&mut self, peer: AccountId, now: Instant) -> Vec<RoomGossipAction> {
        self.peers.remove(&peer);
        self.announced_missing
            .announcer_gone(peer, tokio::time::Instant::now());
        self.shared.peer_topics().remove(&peer);
        self.core.peer_down(peer, now)
    }

    /// The ids of the scopes of `topic` any registered peer may read.
    fn topic_scopes(&self, topic: RoomScopeId) -> Vec<RoomScopeId> {
        let scopes: BTreeSet<RoomScopeId> = self
            .peers
            .values()
            .filter_map(|state| state.topics.get(&topic))
            .flatten()
            .copied()
            .collect();
        scopes.into_iter().collect()
    }

    /// The ids of the scopes of `topic` `peer` may read; none when it may not
    /// read `topic` at all.
    fn readable_scopes(&self, peer: AccountId, topic: RoomScopeId) -> Vec<RoomScopeId> {
        self.peers
            .get(&peer)
            .and_then(|state| state.topics.get(&topic))
            .cloned()
            .unwrap_or_default()
    }

    /// `operation` from the store, in a scope of `topic` `peer` may read.
    fn readable_operation(
        &self,
        peer: AccountId,
        topic: RoomScopeId,
        operation: RoomOperationId,
    ) -> Option<SignedRoomScopedOperation> {
        let app = self.app.upgrade()?;
        stored_operation(app.store(), &self.readable_scopes(peer, topic), operation)
    }

    /// The announcements `from` sent on `topic` of operations this device has
    /// not seen ([`GossipSeen`]) and does not hold in a scope of `topic` that
    /// `from` may read; none when `from` may not read `topic` at all.
    fn unknown(
        &self,
        from: AccountId,
        topic: RoomScopeId,
        announcements: Vec<RoomGossipAnnouncement>,
    ) -> Vec<RoomGossipAnnouncement> {
        let scopes = self.readable_scopes(from, topic);
        let Some(app) = self.app.upgrade() else {
            return Vec::new();
        };
        if scopes.is_empty() {
            return Vec::new();
        }
        let unseen: Vec<RoomGossipAnnouncement> = {
            let seen = self.shared.seen();
            announcements
                .into_iter()
                .filter(|announcement| seen.peek(&announcement.operation).is_none())
                .collect()
        };
        unseen
            .into_iter()
            .filter(|announcement| !holds(app.store(), &scopes, announcement.operation))
            .collect()
    }
}

/// One `GossipPush` frame being filled.
#[derive(Default)]
struct PushFrame {
    entries: Vec<RoomScopedGossipPushEntry>,
    objects: Vec<RoomScopedObjectPush>,
}

impl PushFrame {
    /// Whether one more operation, with an object or without, would take the
    /// frame past its bounds.
    fn is_full(&self, with_object: bool) -> bool {
        let objects = self.objects.len() + usize::from(with_object);
        !self.entries.is_empty()
            && (self.entries.len() >= ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS
                || objects > ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH)
    }

    /// What announcing the frame's operations instead of pushing them names.
    fn announcements(&self) -> Vec<RoomGossipAnnouncement> {
        self.entries
            .iter()
            .map(|entry| RoomGossipAnnouncement {
                operation: entry.operation.unsigned.operation_id,
                round: entry.round,
            })
            .collect()
    }

    /// The frame on `topic`, or `None` should its bounds refuse it.
    fn into_frame(self, topic: RoomScopeId) -> Option<RoomScopedFrame> {
        let entries = RoomScopedGossipPushEntries::new(self.entries).ok()?;
        let objects = RoomScopedObjectBatch::new(self.objects).ok()?;
        let push = RoomScopedFrameKind::GossipPush {
            topic,
            entries,
            objects,
        };
        Some(gossip_frame(push))
    }
}

/// Archived channels retain their authority topic to spread deletion, while
/// deliberately exposing no writer lanes. That absence cannot be repaired by
/// refreshing the readers' cache and must not trigger a refresh per late op.
pub(super) fn writer_lane_channel_is_live(app: &HubApp, scope: &RoomScopeIdBody) -> bool {
    let Some(channel) = scope.channel_id else {
        return false;
    };
    governance::state(app, scope.room_id)
        .is_ok_and(|state| !state.is_archived() && !state.is_channel_archived(channel))
}

fn lane_absent_from_peer_cache(
    peers: &BTreeMap<AccountId, GossipPeer>,
    topic: RoomScopeId,
    lane: RoomScopeId,
) -> bool {
    peers
        .values()
        .filter_map(|peer| peer.topics.get(&topic))
        .any(|scopes| scopes.binary_search(&lane).is_err())
}

/// `visible`'s scope ids grouped by the topic each travels on; a scope on no
/// topic is left out.
fn topic_scopes(visible: &[RoomScopeIdBody]) -> BTreeMap<RoomScopeId, Vec<RoomScopeId>> {
    let mut topics: BTreeMap<RoomScopeId, Vec<RoomScopeId>> = BTreeMap::new();
    for scope in visible {
        let Ok(Some(topic)) = derive_room_scoped_gossip_topic(scope) else {
            continue;
        };
        if let Ok(scope_id) = derive_room_scope_id(scope) {
            topics.entry(topic).or_default().push(scope_id);
        }
    }
    for scopes in topics.values_mut() {
        scopes.sort_unstable();
        scopes.dedup();
    }
    topics
}

/// Whether admitting `operation` may change who reads which topic: a
/// Space-scope operation (a membership or a denial) or a channel-authority
/// one (a channel or an access grant).
fn changes_readers(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        operation.unsigned.id_body.scope.kind,
        RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::CHANNEL_AUTHORITY
    )
}

/// SYNC-ROBUST: `actions`, with every push turned into an announcement of
/// the same operation to the same peer when `leaf`: a lagging device
/// forwards nothing eagerly (see the module doc's "Congested peers and
/// lagging devices").
fn announced_only(actions: Vec<RoomGossipAction>, leaf: bool) -> Vec<RoomGossipAction> {
    if !leaf {
        return actions;
    }
    actions
        .into_iter()
        .map(|action| match action {
            RoomGossipAction::Push {
                topic,
                to,
                operation,
                round,
            } => RoomGossipAction::IHave {
                topic,
                to,
                announcements: vec![RoomGossipAnnouncement { operation, round }],
            },
            other => other,
        })
        .collect()
}

/// SYNC-ROBUST: whether a rejection for `reason` is a verdict on the
/// operation itself. One for want of room in the pending buffer, for a
/// dependency dropped so, or for the sender's governance rejection budget
/// says nothing of it, and an honest copy of it must still be admitted.
fn is_verdict(reason: &ScopedAdmissionRejectReason) -> bool {
    !matches!(
        reason,
        ScopedAdmissionRejectReason::PendingBufferFull
            | ScopedAdmissionRejectReason::CatchUpUnsettled
            | ScopedAdmissionRejectReason::DependencyDropped { .. }
            | ScopedAdmissionRejectReason::GovernanceThrottled
    )
}

/// Whether `actions` push `operation` to `peer`.
fn answers(actions: &[RoomGossipAction], peer: AccountId, operation: RoomOperationId) -> bool {
    actions.iter().any(|action| match action {
        RoomGossipAction::Push {
            to,
            operation: pushed,
            ..
        } => *to == peer && *pushed == operation,
        _ => false,
    })
}

/// `operation` from the store, looked up in `scopes` -- the lookup a
/// `WantOps` is answered with.
fn stored_operation(
    store: &Store,
    scopes: &[RoomScopeId],
    operation: RoomOperationId,
) -> Option<SignedRoomScopedOperation> {
    scopes.iter().find_map(|scope| {
        store
            .room_scoped_durable_operation(*scope, operation)
            .ok()
            .flatten()
    })
}

/// A peer-cache lookup miss is a scope miss only with positive durable custody
/// evidence in another known local scope. Missing bytes, failed reads and unknown
/// scopes remain lookup misses; this diagnostic never controls forwarding.
#[cfg(feature = "scale-lab")]
fn lab_proven_scope_miss(
    store: &Store,
    room: RoomId,
    readable: &[RoomScopeId],
    operation: RoomOperationId,
) -> bool {
    let Ok(scopes) = store.room_scoped_known_scopes(room) else {
        return false;
    };
    scopes.into_iter().any(|scope| {
        let Ok(id) = derive_room_scope_id(&scope) else {
            return false;
        };
        !readable.contains(&id)
            && store
                .room_scoped_durable_operation(id, operation)
                .ok()
                .flatten()
                .is_some()
    })
}

/// Whether the store holds `operation` in one of `scopes`.
fn holds(store: &Store, scopes: &[RoomScopeId], operation: RoomOperationId) -> bool {
    stored_operation(store, scopes, operation).is_some()
}

/// ADR 0055 plan slice S46g (design section 6.1): whether the core may take
/// `operation`, admitted in `room_id`: every operation but writer-lane
/// content the index holds back ([`index::gossip_forwards`]), which travels
/// by anti-entropy alone. One whose check fails is taken, as it was before
/// the check.
fn forwards(app: Option<&HubApp>, room_id: RoomId, operation: RoomOperationId) -> bool {
    let Some(app) = app else {
        return true;
    };
    index::gossip_forwards(app, room_id, operation).unwrap_or_else(|error| {
        tracing::debug!(
            room = ?room_id,
            ?error,
            "scoped gossip: whether the index holds an operation back was not read"
        );
        true
    })
}

fn gossip_frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

/// The tokio clock's now, as the core takes it: a paused test clock holds it
/// still.
fn gossip_now() -> Instant {
    tokio::time::Instant::now().into_std()
}

/// Whether an operation admitted at `at` is still inside the core's
/// duplicate window at `now`.
fn within_duplicate_window(now: Instant, at: Instant) -> bool {
    now.saturating_duration_since(at) < ROOM_GOSSIP_DUPLICATE_WINDOW
}

/// Resolves at `deadline`, or never without one.
async fn timer_due(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// The seed of the core's HyParView randomness, which it never draws on with
/// its passive view empty; derived rather than drawn, so a run replays.
fn gossip_seed(me: AccountId, room_id: RoomId) -> u64 {
    let [a, b, c, d, e, f, g, h, ..] = *me.as_bytes();
    let [i, j, k, l, m, n, o, p, ..] = *room_id.as_bytes();
    u64::from_le_bytes([a, b, c, d, e, f, g, h]) ^ u64::from_le_bytes([i, j, k, l, m, n, o, p])
}

#[cfg(feature = "scale-lab")]
fn lab_rejection_reason(reason: &ScopedAdmissionRejectReason) -> &'static str {
    match reason {
        ScopedAdmissionRejectReason::Integrity(_) => "integrity",
        ScopedAdmissionRejectReason::WrongRoom => "wrong-room",
        ScopedAdmissionRejectReason::Signature(_) => "signature",
        ScopedAdmissionRejectReason::Authorization(_) => "authorization",
        ScopedAdmissionRejectReason::InvalidHeader => "invalid-header",
        ScopedAdmissionRejectReason::Governance(_) => "governance",
        ScopedAdmissionRejectReason::StaleAuthorityExpired { .. } => "stale-authority-expired",
        ScopedAdmissionRejectReason::SignedAfterDeviceRemoval { .. } => "signed-after-removal",
        ScopedAdmissionRejectReason::PendingBufferFull => "pending-buffer-full",
        ScopedAdmissionRejectReason::CatchUpUnsettled => "catch-up-unsettled",
        ScopedAdmissionRejectReason::HostileChainCapacity => "hostile-chain-capacity",
        ScopedAdmissionRejectReason::DependencyDropped { .. } => "dependency-dropped",
        ScopedAdmissionRejectReason::RefusedAboveCut => "above-cut",
        ScopedAdmissionRejectReason::GovernanceThrottled => "governance-throttled",
    }
}

#[cfg(all(test, feature = "scale-lab"))]
mod lab_verdict_tests {
    use super::*;
    #[test]
    fn late_rejected_graft_answer_keeps_latency_and_drop_reason() {
        let device = AccountId::from_bytes([0xd1; 32]);
        let peer = AccountId::from_bytes([0xd2; 32]);
        let room = RoomId::from_bytes([0xd3; 32]);
        let operation = RoomOperationId::from_bytes([0xd4; 32]);
        let shared = Arc::new(GossipShared::new());
        *shared.lab_context.lock().unwrap() = Some((device, room));
        shared.lab_grafts.lock().unwrap().insert(
            (operation, peer),
            gossip_now() - GOSSIP_ANNOUNCED_GRACE - Duration::from_secs(1),
        );
        let (events, _receiver) = mpsc::channel(2);
        let session = SessionGossip {
            room: ScopedGossipRoom { shared, events },
            peer,
            session: 1,
        };
        let report = ScopedAdmissionReport {
            rejected: vec![super::super::admission::ScopedAdmissionRejection {
                operation_id: operation,
                reason: ScopedAdmissionRejectReason::WrongRoom,
            }],
            ..Default::default()
        };
        session.settle(&[operation], Some(&report));
        let records = crate::lab_support::drain_counters_for(&BTreeSet::from([device]));
        assert!(
            matches!(records.as_slice(), [crate::lab_support::LabCounterEvent::GraftAnswerAdmitted {
            admitted: 0, dropped: 1, drop_reason: Some("wrong-room"), latency, ..
        }] if *latency > GOSSIP_ANNOUNCED_GRACE)
        );
        session.settle(&[operation], Some(&report));
        assert!(crate::lab_support::drain_counters_for(&BTreeSet::from([device])).is_empty());
    }
}

#[cfg(feature = "scale-lab")]
impl super::ScopedRoomUseCases {
    pub(crate) fn lab_graft_probe_peers(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
    ) -> Result<Vec<AccountId>, ScopedRoomError> {
        let room = self
            .app
            .scoped_room_runtime
            .gossip_room(&self.app, room_id)?;
        let peers = room
            .shared
            .peer_topics()
            .iter()
            .filter(|(_, topics)| topics.contains(&topic))
            .map(|(peer, _)| *peer)
            .collect();
        Ok(peers)
    }

    /// Counter fixture admission only: confirm an actual writer accepted the
    /// request, rather than mistaking the room event queue for a live writer.
    pub(crate) async fn lab_request_graft_probe_confirmed(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
        peer: AccountId,
        operation: RoomOperationId,
    ) -> Result<bool, ScopedRoomError> {
        let room = self
            .app
            .scoped_room_runtime
            .gossip_room(&self.app, room_id)?;
        let (reply, received) = tokio::sync::oneshot::channel();
        if room
            .events
            .try_send(GossipEvent::LabGraftProbe {
                from: peer,
                topic,
                operation,
                reply,
            })
            .is_err()
        {
            return Ok(false);
        }
        Ok(tokio::time::timeout(Duration::from_secs(2), received)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false))
    }
}

#[cfg(test)]
mod lane_reader_cache_tests {
    use super::*;
    #[test]
    fn a_fresh_peers_lane_does_not_mask_an_older_peers_missing_lane() {
        let topic = RoomScopeId::from_bytes([91; 32]);
        let lane = RoomScopeId::from_bytes([92; 32]);
        let mut old = GossipPeer::default();
        old.topics.insert(topic, Vec::new());
        let mut fresh = GossipPeer::default();
        fresh.topics.insert(topic, vec![lane]);
        let mut peers = BTreeMap::from([
            (AccountId::from_bytes([93; 32]), old),
            (AccountId::from_bytes([94; 32]), fresh),
        ]);
        assert!(lane_absent_from_peer_cache(&peers, topic, lane));
        peers
            .get_mut(&AccountId::from_bytes([93; 32]))
            .unwrap()
            .topics
            .insert(topic, vec![lane]);
        assert!(!lane_absent_from_peer_cache(&peers, topic, lane));
        // A peer with no read access to the topic never demands a lane refresh.
        peers.insert(AccountId::from_bytes([95; 32]), GossipPeer::default());
        assert!(!lane_absent_from_peer_cache(&peers, topic, lane));
    }
    #[test]
    fn topic_cache_sorts_and_deduplicates_scrambled_lane_history_for_binary_search() {
        let room = RoomId::from_bytes([101; 32]);
        let channel = hub_core::ids::RoomChannelId::from_bytes([102; 32]);
        let membership = RoomOperationId::from_bytes([103; 32]);
        let authority = authoring::channel_scope(room, channel);
        let topic = derive_room_scope_id(&authority).unwrap();
        for count in [64_u16, 512] {
            let mut lanes: Vec<_> = (0..count)
                .map(|index| {
                    let mut bytes = [0; 32];
                    bytes[..2].copy_from_slice(&index.to_le_bytes());
                    bytes[31] = 1;
                    authoring::writer_scope(room, channel, AccountId::from_bytes(bytes), membership)
                })
                .collect();
            lanes.sort_unstable_by_key(|scope| {
                std::cmp::Reverse(derive_room_scope_id(scope).unwrap())
            });
            let present = derive_room_scope_id(&lanes[0]).unwrap();
            lanes.extend([lanes[0], lanes[1], authority]);
            let topics = topic_scopes(&lanes);
            let scopes = &topics[&topic];
            assert_eq!(scopes.len(), usize::from(count) + 1);
            assert!(scopes.windows(2).all(|pair| pair[0] < pair[1]));
            let peers = BTreeMap::from([(
                AccountId::from_bytes([104; 32]),
                GossipPeer {
                    sessions: Vec::new(),
                    topics,
                },
            )]);
            assert!(!lane_absent_from_peer_cache(&peers, topic, present));
            let missing = derive_room_scope_id(&authoring::writer_scope(
                room,
                channel,
                AccountId::from_bytes([250; 32]),
                membership,
            ))
            .unwrap();
            assert!(lane_absent_from_peer_cache(&peers, topic, missing));
        }
    }
}

#[cfg(test)]
mod seen_tests {
    use super::*;

    fn id(index: u32) -> RoomOperationId {
        let mut bytes = [0x5e; 32];
        bytes[..4].copy_from_slice(&index.to_be_bytes());
        RoomOperationId::from_bytes(bytes)
    }

    /// B6: the duplicate table forgets verdicts unused for the duplicate
    /// window, holds at most its capacity, and enters nothing anti-entropy
    /// pulled, only updating what it holds.
    #[test]
    fn the_duplicate_table_ages_is_bounded_and_skips_pulled_operations() {
        let start = Instant::now();
        let mut seen = GossipSeen::default();
        for index in 0..100 {
            seen.record(id(index), SeenState::InFlight, None, true, start);
        }
        assert_eq!(seen.entries.len(), 100);
        // Used again inside the window, one stays.
        let later = start + ROOM_GOSSIP_DUPLICATE_WINDOW / 2;
        assert_eq!(seen.state(id(7), later), Some(SeenState::InFlight));
        let past = start + ROOM_GOSSIP_DUPLICATE_WINDOW;
        seen.record(id(1_000), SeenState::Pending, None, true, past);
        assert_eq!(seen.entries.len(), 2, "the unused ones aged out");
        assert_eq!(seen.peek(&id(7)), Some(SeenState::InFlight));

        // Pulled: an unknown operation is not entered, a known one updated.
        seen.admitted(id(2_000), past, false);
        assert_eq!(seen.peek(&id(2_000)), None);
        seen.admitted(id(1_000), past, false);
        assert!(matches!(
            seen.peek(&id(1_000)),
            Some(SeenState::Admitted { .. })
        ));

        for index in 0..u32::try_from(GOSSIP_SEEN_CAPACITY).unwrap() + 10 {
            seen.record(id(10_000 + index), SeenState::Pending, None, true, past);
        }
        assert_eq!(seen.entries.len(), GOSSIP_SEEN_CAPACITY);
        assert_eq!(seen.uses.len(), GOSSIP_SEEN_CAPACITY);
    }
}
