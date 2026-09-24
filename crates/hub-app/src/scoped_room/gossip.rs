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
//! and when the driver falls behind the broadcast, never otherwise. A peer
//! whose visible scopes grow gets an immediate heads round (plan slice S16):
//! most commonly a channel it was just granted, whose history it then reads
//! at once instead of at its next anti-entropy round. Voice presence (plan
//! slice V4, `super::voice_presence`) forwards a voice channel's states to
//! the same neighbours ([`GossipReaders`]).
//!
//! ## What the core is fed
//!
//! The broadcast names how each operation was admitted
//! (`super::registry::ScopedAdmissionPath`). One authored here, or the
//! joiner's acceptance the issuer of a join exchange admitted, starts a
//! broadcast; one that arrived by eager push is forwarded as it was
//! received; one released from the pending buffer is forwarded with the
//! sender and round [`GossipSeen`] remembered from its push, if it arrived
//! by one. A push from a peer that is no neighbour of its topic -- one out
//! of every topic for being slow (see "Slow peers"), or whose session ended
//! since -- is broadcast from here instead, so it still spreads. A pulled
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
//! what it lacks with `WantOps`, as on any heads round. The first such
//! admission starts a [`GOSSIP_PULL_NUDGE_DELAY`] (250 ms) wait, and every
//! one until it ends joins the same nudge, so a room nudges at most once per
//! wait. The one peer a scope's operations were all pulled from already
//! holds them and is left out of that scope's Heads. The Heads travel on the
//! control class.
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
//! sessions, keeps a verdict for up to 64 Ki operation ids -- in flight,
//! pending, admitted or rejected -- the least recently used leaving first. A
//! session consults it, then the store, for every pushed operation before
//! any signature is verified and before the room lock is taken: a known one
//! is never admitted again, and is reported to the core as a duplicate,
//! which prunes its sender from the tree, only within the core's window
//! ([`ROOM_GOSSIP_DUPLICATE_WINDOW`], 90 s) after it was admitted here; a
//! second copy of an operation another session is still admitting waits for
//! that copy's verdict. Admission's own duplicate check stays as the
//! backstop. The driver consults the same table, then the store, before an
//! announcement reaches the core, so nothing this device holds, pending
//! included, is ever grafted.
//!
//! ## Frames
//!
//! A push travels as a `GossipPush` on the writer queue's droppable live
//! class, and one the queue drops is announced to the same peer instead, so
//! it grafts what it lacks. Announcements, grafts, prunes and pull nudges
//! travel on the control class. A graft for an operation the core no longer
//! caches is answered from the store, the way a `WantOps` is. A gossip frame
//! on a topic its sender may not read is dropped silently; so is every
//! gossip frame but a push from a peer out of the topics for being slow.
//!
//! ## Slow peers
//!
//! A peer whose control frames keep being dropped -- none enqueued since the
//! first one dropped -- for [`GOSSIP_SLOW_PEER_AFTER`] (5 s), while control
//! frames still wait in its queue, leaves every topic: nothing is pushed,
//! announced, grafted or nudged to it any more, and what it pushes is still
//! admitted and broadcast from here. Its session carries on, anti-entropy
//! included. Once its whole queue has drained, which the driver checks every
//! [`GOSSIP_DRAIN_CHECK_INTERVAL`], it rejoins every topic it may read.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, btree_map},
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
    ROOM_GOSSIP_DUPLICATE_WINDOW, RoomGossipAction, RoomGossipAnnouncement, RoomGossipCore,
    RoomGossipTimer,
};
use hub_store::Store;
use tokio::sync::{Notify, broadcast, mpsc};

use crate::HubApp;

use super::{
    ScopedRoomError,
    admission::ScopedAdmissionReport,
    registry::{ScopedAdmissionPath, ScopedLiveAdmission},
    sync::{self, ScopedSyncError, WeakWriterQueue, WriterQueue},
};

/// Operation ids one room's [`GossipSeen`] keeps a verdict for (64 Ki).
const GOSSIP_SEEN_CAPACITY: usize = 64 * 1024;

/// Bound on the channel a room's sessions hand the driver their gossip
/// frames over; a session waits for room rather than dropping one.
const GOSSIP_EVENT_CAPACITY: usize = 256;

/// Bound on a session waiting for another session's verdict on an operation
/// both received. Past it the second copy is dropped unreported, which
/// costs at most one prune.
const GOSSIP_VERDICT_WAIT: Duration = Duration::from_secs(5);

/// How long the driver gathers the scopes pulled operations grew before it
/// nudges the room's other sessions with their Heads (see the module doc's
/// "Pulled operations").
const GOSSIP_PULL_NUDGE_DELAY: Duration = Duration::from_millis(250);

/// How long a peer's control frames may keep being dropped before it leaves
/// every topic (see the module doc's "Slow peers").
const GOSSIP_SLOW_PEER_AFTER: Duration = Duration::from_secs(5);

/// How often the driver checks whether a peer out of the topics for being
/// slow has drained its queue.
const GOSSIP_DRAIN_CHECK_INTERVAL: Duration = Duration::from_millis(250);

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
}

/// One room's duplicate table (see the module doc): a verdict for every
/// operation id it was told of, at most [`GOSSIP_SEEN_CAPACITY`] of them, the
/// least recently used leaving first.
#[derive(Debug, Default)]
struct GossipSeen {
    entries: HashMap<RoomOperationId, SeenEntry>,
    /// Every entry's id by its last use, oldest first.
    uses: BTreeMap<u64, RoomOperationId>,
    next_use: u64,
}

impl GossipSeen {
    /// `operation`'s state, which counts as a use.
    fn state(&mut self, operation: RoomOperationId) -> Option<SeenState> {
        let entry = self.entries.get_mut(&operation)?;
        self.uses.remove(&entry.last_use);
        entry.last_use = self.next_use;
        self.uses.insert(self.next_use, operation);
        self.next_use += 1;
        Some(entry.state)
    }

    /// `operation`'s state, without counting as a use.
    fn peek(&self, operation: &RoomOperationId) -> Option<SeenState> {
        self.entries.get(operation).map(|entry| entry.state)
    }

    /// Records `state` for `operation`, keeping an arrival already known over
    /// `arrival`, and makes room past [`GOSSIP_SEEN_CAPACITY`].
    fn record(
        &mut self,
        operation: RoomOperationId,
        state: SeenState,
        arrival: Option<GossipArrival>,
    ) {
        let last_use = self.next_use;
        self.next_use += 1;
        if let Some(entry) = self.entries.get_mut(&operation) {
            self.uses.remove(&entry.last_use);
            entry.state = state;
            entry.arrival = entry.arrival.or(arrival);
            entry.last_use = last_use;
        } else {
            let entry = SeenEntry {
                state,
                arrival,
                last_use,
            };
            self.entries.insert(operation, entry);
        }
        self.uses.insert(last_use, operation);
        while self.entries.len() > GOSSIP_SEEN_CAPACITY
            && let Some((_, oldest)) = self.uses.pop_first()
        {
            self.entries.remove(&oldest);
        }
    }

    /// Records `operation` as admitted at `at`, and returns the eager push it
    /// first arrived by, if any.
    fn admitted(&mut self, operation: RoomOperationId, at: Instant) -> Option<GossipArrival> {
        self.record(operation, SeenState::Admitted { at }, None);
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

/// What one room's driver and sessions share.
#[derive(Default)]
struct GossipShared {
    seen: Mutex<GossipSeen>,
    /// The room's heads digests (ADR 0055 plan slice M11e).
    digests: Mutex<DigestCache>,
    /// Woken whenever a session records verdicts, for a session waiting on
    /// another's ([`SessionGossip::report_duplicates`]).
    verdicts: Notify,
    /// The topics each registered peer may read: seeded by each session as
    /// it registers, and kept current by the driver.
    peer_topics: Mutex<BTreeMap<AccountId, BTreeSet<RoomScopeId>>>,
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
        let timer = size_of::<(tokio::time::Instant, RoomGossipTimer)>();
        let tables = self.seen * seen
            + self.digests * digest
            + self.neighbours * size_of::<AccountId>()
            + self.timers * timer;
        tables * 3 / 2 + self.tracked_operations * GOSSIP_TRACKED_OPERATION_BYTES
    }
}

impl GossipShared {
    fn seen(&self) -> MutexGuard<'_, GossipSeen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// duplicate window.
    Duplicates {
        from: AccountId,
        topic: RoomScopeId,
        operations: Vec<RoomOperationId>,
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
}

impl GossipEvent {
    /// The peer the frame came from, and its topic.
    fn sender(&self) -> (AccountId, RoomScopeId) {
        match self {
            Self::Duplicates { from, topic, .. }
            | Self::IHave { from, topic, .. }
            | Self::Graft { from, topic, .. }
            | Self::Prune { from, topic } => (*from, *topic),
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
    /// Starts `room_id`'s driver: subscribes it to the room's admission
    /// broadcast and spawns its task, which holds `app` only weakly and ends
    /// once every handle on it is gone.
    pub(super) fn start(app: &Arc<HubApp>, room_id: RoomId) -> Result<Self, ScopedRoomError> {
        let me = app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?
            .account_id();
        let shared = Arc::new(GossipShared::default());
        let (events, received) = mpsc::channel(GOSSIP_EVENT_CAPACITY);
        let driver = GossipDriver {
            app: Arc::downgrade(app),
            room_id,
            core: RoomGossipCore::new(me, gossip_seed(me, room_id)),
            shared: Arc::clone(&shared),
            peers: BTreeMap::new(),
            timers: BinaryHeap::new(),
            pulled: BTreeMap::new(),
            nudge_at: None,
            slow_check_at: None,
        };
        let live = app.scoped_room_runtime.subscribe_live(room_id);
        tokio::spawn(driver.run(live, received));
        Ok(Self { shared, events })
    }

    /// Whether the room's driver still runs.
    pub(super) fn is_running(&self) -> bool {
        !self.events.is_closed()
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
        GossipStateSize {
            seen: self.shared.seen().entries.len(),
            digests: self.shared.digests().digests.len(),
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
    /// Whether `peer` holds a session registered with the room and may read
    /// `topic`, by this device's state.
    pub(super) fn reads(&self, peer: AccountId, topic: &RoomScopeId) -> bool {
        self.shared
            .peer_topics()
            .get(&peer)
            .is_some_and(|topics| topics.contains(topic))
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
        room.shared.peer_topics().insert(peer, topics);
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
            match seen.state(operation_id) {
                None if held.contains(&operation_id) => {}
                None => {
                    seen.record(operation_id, SeenState::InFlight, Some(arrival));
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

    /// Records the verdicts of `report` in the room's table: the admission of
    /// `in_flight`, the operations this session marked, or of pulled ones
    /// (`in_flight` empty); `None` when that admission failed. An operation
    /// of `in_flight` the report does not name is forgotten rather than left
    /// in flight. Wakes every session waiting on a verdict.
    pub(super) fn settle(
        &self,
        in_flight: &[RoomOperationId],
        report: Option<&ScopedAdmissionReport>,
    ) {
        let now = gossip_now();
        {
            let mut seen = self.room.shared.seen();
            if let Some(report) = report {
                for operation_id in &report.admitted {
                    seen.record(*operation_id, SeenState::Admitted { at: now }, None);
                }
                for pending in &report.pending {
                    seen.record(pending.operation_id, SeenState::Pending, None);
                }
                for rejection in &report.rejected {
                    seen.record(rejection.operation_id, SeenState::Rejected, None);
                }
            }
            for operation_id in in_flight {
                if seen.peek(operation_id) == Some(SeenState::InFlight) {
                    seen.forget(operation_id);
                }
            }
        }
        self.room.shared.verdicts.notify_waiters();
    }

    /// Waits, at most [`GOSSIP_VERDICT_WAIT`], for the verdict on each
    /// operation of `triage` another session was admitting, then reports
    /// every duplicate the push carried to the room's driver, which prunes
    /// this session's peer from `topic`'s tree for them.
    pub(super) async fn report_duplicates(&self, topic: RoomScopeId, triage: PushTriage) {
        let PushTriage {
            mut waiting,
            mut duplicates,
            ..
        } = triage;
        let deadline = tokio::time::Instant::now() + GOSSIP_VERDICT_WAIT;
        while !waiting.is_empty() {
            // Registered before the table is read, so a verdict recorded in
            // between still wakes this wait.
            let verdict = self.room.shared.verdicts.notified();
            self.collect_verdicts(&mut waiting, &mut duplicates);
            if !waiting.is_empty() && tokio::time::timeout_at(deadline, verdict).await.is_err() {
                break;
            }
        }
        if !duplicates.is_empty() {
            let event = GossipEvent::Duplicates {
                from: self.peer,
                topic,
                operations: duplicates,
            };
            self.forward(event).await;
        }
    }

    /// Moves every operation of `waiting` that has a verdict out of it: into
    /// `duplicates` when it was admitted within the duplicate window, with
    /// its arrival noted when it waits pending.
    fn collect_verdicts(
        &self,
        waiting: &mut Vec<(RoomOperationId, GossipArrival)>,
        duplicates: &mut Vec<RoomOperationId>,
    ) {
        let now = gossip_now();
        let mut seen = self.room.shared.seen();
        waiting.retain(|(operation_id, arrival)| match seen.peek(operation_id) {
            Some(SeenState::InFlight) => true,
            Some(SeenState::Admitted { at }) => {
                if within_duplicate_window(now, at) {
                    duplicates.push(*operation_id);
                }
                false
            }
            Some(SeenState::Pending) => {
                seen.note_arrival(operation_id, *arrival);
                false
            }
            Some(SeenState::Rejected) | None => false,
        });
    }

    /// Hands the room's driver the operations this session's peer announced
    /// on `topic`.
    pub(super) async fn announced(
        &self,
        topic: RoomScopeId,
        announcements: &[RoomScopedGossipAnnouncement],
    ) {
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
        self.forward(event).await;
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
        self.forward(event).await;
    }

    /// Hands the room's driver a prune this session's peer sent on `topic`.
    pub(super) async fn pruned(&self, topic: RoomScopeId) {
        let event = GossipEvent::Prune {
            from: self.peer,
            topic,
        };
        self.forward(event).await;
    }

    /// Sends `event` to the room's driver. One that already ended takes
    /// nothing more, and this session still admits what its peer pushes.
    async fn forward(&self, event: GossipEvent) {
        let _ = self.room.events.send(event).await;
    }
}

/// One peer registered with the driver.
#[derive(Default)]
struct GossipPeer {
    /// The writer queues of its live sessions, newest last.
    sessions: Vec<(u64, WeakWriterQueue)>,
    /// Every scope it may read, by the topic that scope travels on.
    topics: BTreeMap<RoomScopeId, Vec<RoomScopeId>>,
    /// Since when control frames to it have been dropped, none enqueued
    /// since the first (see the module doc's "Slow peers").
    dropping_since: Option<tokio::time::Instant>,
    /// Out of every topic until its queue drains.
    demoted: bool,
}

impl GossipPeer {
    /// Whether it may read the scope `scope_id` names.
    fn reads(&self, scope_id: &RoomScopeId) -> bool {
        self.topics.values().any(|scopes| scopes.contains(scope_id))
    }
}

/// A scope pulled operations grew, waiting for the next nudge (see the
/// module doc's "Pulled operations").
struct PulledScope {
    scope: RoomScopeIdBody,
    /// The one peer every such operation was pulled from, which the nudge
    /// leaves out; `None` once they came from several, or from no session.
    origin: Option<AccountId>,
}

/// One room's gossip driver task (see the module doc).
struct GossipDriver {
    app: Weak<HubApp>,
    room_id: RoomId,
    core: RoomGossipCore,
    shared: Arc<GossipShared>,
    peers: BTreeMap<AccountId, GossipPeer>,
    /// The core's timers, soonest first.
    timers: BinaryHeap<Reverse<(tokio::time::Instant, RoomGossipTimer)>>,
    /// The scopes pulled operations grew since the last nudge, by id.
    pulled: BTreeMap<RoomScopeId, PulledScope>,
    /// When the next nudge goes out, while `pulled` holds anything.
    nudge_at: Option<tokio::time::Instant>,
    /// When slow peers are next checked, while a drop streak runs or a peer
    /// is out of the topics.
    slow_check_at: Option<tokio::time::Instant>,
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
                DriverStep::Admission(Ok(admission)) => self.admitted(admission).await,
                DriverStep::Admission(Err(broadcast::error::RecvError::Lagged(_))) => {
                    // The missed admissions travel by anti-entropy alone, but
                    // they may have changed who reads what, and any digest.
                    self.shared.digests().clear();
                    let mut actions = Vec::new();
                    self.refresh_peers(&mut actions).await;
                    self.perform(actions, &InHand::new());
                }
                DriverStep::Admission(Err(broadcast::error::RecvError::Closed)) => {
                    live_open = false;
                }
                DriverStep::Event(Some(event)) => self.handle(event),
                // Every sender is gone: the app and every session of the
                // room.
                DriverStep::Event(None) => return,
                // Applied above.
                DriverStep::Sessions => {}
                DriverStep::Timers => self.fire_timers(),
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

    /// The soonest of the core's timers, the next nudge and the next
    /// slow-peer check.
    fn next_wake(&self) -> Option<tokio::time::Instant> {
        let core = self.timers.peek().map(|Reverse((at, _))| *at);
        [core, self.nudge_at, self.slow_check_at]
            .into_iter()
            .flatten()
            .min()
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
        self.perform(actions, &InHand::new());
    }

    /// Feeds one admission to the core (see the module doc), after
    /// recomputing who reads what when it admitted a Space-scope or
    /// channel-authority-scope operation: a new member then hears of it, a
    /// removed one does not. Pulled operations are gathered for the next
    /// nudge instead. The digest of every topic it admitted in is dropped
    /// first (see the module doc's "Heads digests").
    async fn admitted(&mut self, admission: ScopedLiveAdmission) {
        let topics = admission.operations.iter().filter_map(|live| {
            derive_room_scoped_gossip_topic(&live.operation.unsigned.id_body.scope)
                .ok()
                .flatten()
        });
        self.shared.digests().invalidate(topics);
        let mut actions = Vec::new();
        let readers_may_change = admission
            .operations
            .iter()
            .any(|live| changes_readers(&live.operation));
        if readers_may_change {
            self.refresh_peers(&mut actions).await;
        }
        let origin = admission.origin;
        let now = gossip_now();
        let mut in_hand = InHand::new();
        for live in admission.operations {
            let id = live.operation.unsigned.operation_id;
            let arrival = self.shared.seen().admitted(id, now);
            let scope = live.operation.unsigned.id_body.scope;
            let Ok(Some(topic)) = derive_room_scoped_gossip_topic(&scope) else {
                continue;
            };
            let fed = match live.path {
                ScopedAdmissionPath::Broadcast => self.core.broadcast(topic, id, now),
                ScopedAdmissionPath::Pushed { from, round } => {
                    self.forward_push(topic, from, id, round, now)
                }
                // Forwarded when it first arrived by eager push; otherwise it
                // arrived by pull, so it is nudged like one, from no peer.
                ScopedAdmissionPath::Released => match arrival {
                    Some(GossipArrival { from, round }) => {
                        self.forward_push(topic, from, id, round, now)
                    }
                    None => {
                        self.note_pulled(scope, None);
                        Vec::new()
                    }
                },
                ScopedAdmissionPath::Pulled => {
                    self.note_pulled(scope, origin);
                    Vec::new()
                }
            };
            actions.extend(fed);
            in_hand.insert(id, live.operation);
        }
        self.perform(actions, &in_hand);
    }

    /// Feeds the core `operation`, admitted here after `from` pushed it on
    /// `topic` at `round`: forwarded along the tree, or broadcast from here
    /// when `from` is no neighbour of `topic` -- out of the topics for being
    /// slow, or its session ended since -- so it still spreads.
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

    /// Whether `peer` is one of `topic`'s neighbours in the core: registered,
    /// able to read it, and not out of the topics for being slow.
    fn is_neighbour(&self, peer: AccountId, topic: RoomScopeId) -> bool {
        self.peers
            .get(&peer)
            .is_some_and(|state| !state.demoted && state.topics.contains_key(&topic))
    }

    /// Adds `scope`, which pulled operations grew, to the next nudge, and
    /// starts the nudge's wait if none runs. `origin` is the peer they were
    /// pulled from, if any.
    fn note_pulled(&mut self, scope: RoomScopeIdBody, origin: Option<AccountId>) {
        let Ok(scope_id) = derive_room_scope_id(&scope) else {
            return;
        };
        match self.pulled.entry(scope_id) {
            btree_map::Entry::Vacant(entry) => {
                entry.insert(PulledScope { scope, origin });
            }
            btree_map::Entry::Occupied(mut entry) => {
                if entry.get().origin != origin {
                    entry.get_mut().origin = None;
                }
            }
        }
        if self.nudge_at.is_none() {
            self.nudge_at = Some(tokio::time::Instant::now() + GOSSIP_PULL_NUDGE_DELAY);
        }
    }

    /// Handles one event a session sent. One from a peer that is no
    /// neighbour of its topic -- one that may not read it, or one out of the
    /// topics for being slow -- is ignored, as the core would.
    fn handle(&mut self, event: GossipEvent) {
        let (sender, sender_topic) = event.sender();
        if !self.is_neighbour(sender, sender_topic) {
            return;
        }
        let now = gossip_now();
        let mut actions = Vec::new();
        let mut in_hand = InHand::new();
        match event {
            GossipEvent::Duplicates {
                from,
                topic,
                operations,
            } => {
                for id in operations {
                    actions.extend(self.core.duplicate_push(topic, from, id, now));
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
            }
            GossipEvent::Prune { from, topic } => {
                actions.extend(self.core.prune(topic, from, now));
            }
        }
        self.perform(actions, &in_hand);
    }

    /// Makes `peer`'s topics those `visible` spans: it becomes a neighbour of
    /// each topic it gained and stops being one of each topic it lost, unless
    /// it is out of the topics for being slow, when it rejoins every one
    /// only once its queue drains. With `heads_on_growth`, a peer whose
    /// visible scopes grew also gets a heads round for all of them at once
    /// -- plan slice S16's check.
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
        let in_topics = !state.demoted;
        self.shared.peer_topics().insert(peer, readable);
        if in_topics {
            for topic in lost {
                actions.extend(self.core.neighbour_down(topic, peer, now));
            }
            for topic in gained {
                actions.extend(self.core.neighbour_up(topic, peer, now));
            }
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
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let peers: Vec<AccountId> = self.peers.keys().copied().collect();
        for peer in peers {
            match sync::visible_scopes_for_peer(&app, self.room_id, peer) {
                Ok(visible) => self.update_peer(peer, &visible, true, actions).await,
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

    /// Sends `peer`'s newest session a heads round for `visible`.
    async fn send_heads(&mut self, peer: AccountId, visible: &[RoomScopeIdBody]) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let Some(queue) = self.writer(peer) else {
            return;
        };
        if let Err(error) = sync::send_heads_for_scopes(app.store(), visible, &queue).await {
            tracing::debug!(
                room = ?self.room_id,
                ?peer,
                ?error,
                "scoped gossip: a heads round for grown visibility failed"
            );
        }
    }

    /// Hands the core every timer whose instant has passed, then sends the
    /// nudge and checks slow peers when either is due.
    fn fire_timers(&mut self) {
        let now = tokio::time::Instant::now();
        let mut actions = Vec::new();
        while let Some(Reverse((at, timer))) = self.timers.peek().copied()
            && at <= now
        {
            self.timers.pop();
            actions.extend(self.core.timer_fired(timer, now.into_std()));
        }
        self.perform(actions, &InHand::new());
        if self.nudge_at.is_some_and(|at| at <= now) {
            self.nudge();
        }
        if self.slow_check_at.is_some_and(|at| at <= now) {
            self.check_slow_peers(now);
        }
    }

    /// Sends each registered peer still in the topics the Heads of every
    /// scope pulled operations grew since the last nudge that it may read,
    /// bar the scopes whose operations were all pulled from it, on the
    /// control class (see the module doc's "Pulled operations").
    fn nudge(&mut self) {
        self.nudge_at = None;
        let pulled = std::mem::take(&mut self.pulled);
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
            .filter(|(_, state)| !state.demoted)
            .map(|(peer, state)| {
                let frames = pulled
                    .iter()
                    .filter(|(scope_id, pulled_scope)| {
                        pulled_scope.origin != Some(*peer) && state.reads(scope_id)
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
        self.perform(actions, &InHand::new());
    }

    /// Takes out of every topic each peer whose control frames have kept
    /// being dropped for [`GOSSIP_SLOW_PEER_AFTER`] while control frames
    /// still wait in its queue, and returns to every topic it may read each
    /// peer out of them whose queue has drained (see the module doc's "Slow
    /// peers").
    fn check_slow_peers(&mut self, now: tokio::time::Instant) {
        let mut slow = Vec::new();
        let mut drained = Vec::new();
        let mut ended = BTreeSet::new();
        let peers: Vec<AccountId> = self.peers.keys().copied().collect();
        for peer in peers {
            let Some(queue) = self.writer(peer) else {
                ended.insert(peer);
                continue;
            };
            let Some(state) = self.peers.get_mut(&peer) else {
                continue;
            };
            if state.demoted {
                if queue.is_drained() {
                    drained.push(peer);
                }
            } else if let Some(since) = state.dropping_since
                && now.saturating_duration_since(since) >= GOSSIP_SLOW_PEER_AFTER
            {
                if queue.is_control_drained() {
                    // Its queue took every control frame after all.
                    state.dropping_since = None;
                } else {
                    slow.push(peer);
                }
            }
        }
        let at = gossip_now();
        let mut actions = Vec::new();
        for peer in slow {
            actions.extend(self.demote(peer, at));
        }
        for peer in drained {
            actions.extend(self.reinstate(peer, at));
        }
        for peer in ended {
            actions.extend(self.drop_peer(peer, at));
        }
        self.perform(actions, &InHand::new());
        self.slow_check_at = self.next_slow_check(now);
    }

    /// When slow peers are next checked: when the soonest drop streak turns
    /// [`GOSSIP_SLOW_PEER_AFTER`] old, or after [`GOSSIP_DRAIN_CHECK_INTERVAL`]
    /// while a peer is out of the topics; `None` when neither waits.
    fn next_slow_check(&self, now: tokio::time::Instant) -> Option<tokio::time::Instant> {
        self.peers
            .values()
            .filter_map(|state| {
                if state.demoted {
                    Some(now + GOSSIP_DRAIN_CHECK_INTERVAL)
                } else {
                    state
                        .dropping_since
                        .map(|since| since + GOSSIP_SLOW_PEER_AFTER)
                }
            })
            .min()
    }

    /// Takes `peer`, whose control frames kept being dropped, out of every
    /// topic until its queue drains.
    fn demote(&mut self, peer: AccountId, now: Instant) -> Vec<RoomGossipAction> {
        let Some(state) = self.peers.get_mut(&peer) else {
            return Vec::new();
        };
        state.demoted = true;
        state.dropping_since = None;
        tracing::debug!(
            room = ?self.room_id,
            ?peer,
            "scoped gossip: a peer's control frames kept being dropped; it leaves every topic \
             until its queue drains"
        );
        self.core.peer_down(peer, now)
    }

    /// Returns `peer`, whose queue drained, to every topic it may read.
    fn reinstate(&mut self, peer: AccountId, now: Instant) -> Vec<RoomGossipAction> {
        let Some(state) = self.peers.get_mut(&peer) else {
            return Vec::new();
        };
        state.demoted = false;
        let topics: Vec<RoomScopeId> = state.topics.keys().copied().collect();
        topics
            .into_iter()
            .flat_map(|topic| self.core.neighbour_up(topic, peer, now))
            .collect()
    }

    /// Performs the core's `actions`, the pushes grouped per peer and topic,
    /// on the newest session of each peer that still has a writer. A peer
    /// none of whose sessions does leaves every topic, and what that asks
    /// for is performed too.
    fn perform(&mut self, actions: Vec<RoomGossipAction>, in_hand: &InHand) {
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
                        let graft = RoomScopedFrameKind::GossipGraft {
                            topic,
                            operation_id: operation,
                            round,
                        };
                        self.send_control(to, graft, &mut ended);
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
                self.push(to, topic, entries, in_hand, &mut ended);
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
    /// class drops is announced to the peer instead, so it can still graft
    /// what it lacks.
    fn push(
        &mut self,
        peer: AccountId,
        topic: RoomScopeId,
        entries: Vec<RoomGossipAnnouncement>,
        in_hand: &InHand,
        ended: &mut BTreeSet<AccountId>,
    ) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let store = app.store();
        let scopes = self.readable_scopes(peer, topic);
        let mut frames = Vec::new();
        let mut frame = PushFrame::default();
        for entry in entries {
            let operation = match in_hand.get(&entry.operation) {
                Some(operation) => operation.clone(),
                None => match stored_operation(store, &scopes, entry.operation) {
                    Some(operation) => operation,
                    None => continue,
                },
            };
            let Ok(object) = sync::resolve_object_for_operation(store, &operation) else {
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
            let Some(queue) = self.writer(peer) else {
                ended.insert(peer);
                return;
            };
            let announcements = frame.announcements();
            let Some(frame) = frame.into_frame(topic) else {
                continue;
            };
            match queue.enqueue_live(frame) {
                Ok(true) => {}
                // The peer is behind: it hears of them instead, and grafts.
                Ok(false) => self.announce(peer, topic, &announcements, ended),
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

    /// Sends `frame` to `peer` on the control class. One the class drops past
    /// its budget is lost -- grafts and anti-entropy recover what it carried
    /// -- and starts the peer's drop streak unless one runs; one it takes
    /// ends the streak (see the module doc's "Slow peers").
    fn send_control_frame(
        &mut self,
        peer: AccountId,
        frame: RoomScopedFrame,
        ended: &mut BTreeSet<AccountId>,
    ) {
        let Some(queue) = self.writer(peer) else {
            ended.insert(peer);
            return;
        };
        match queue.enqueue_control(frame) {
            Ok(true) => {
                if let Some(state) = self.peers.get_mut(&peer) {
                    state.dropping_since = None;
                }
            }
            Ok(false) => self.control_dropped(peer),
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

    /// Starts `peer`'s drop streak, unless one runs or it is already out of
    /// the topics, and has the driver check it once it could be
    /// [`GOSSIP_SLOW_PEER_AFTER`] old.
    fn control_dropped(&mut self, peer: AccountId) {
        let Some(state) = self.peers.get_mut(&peer) else {
            return;
        };
        if state.demoted || state.dropping_since.is_some() {
            return;
        }
        let now = tokio::time::Instant::now();
        state.dropping_since = Some(now);
        let due = now + GOSSIP_SLOW_PEER_AFTER;
        self.slow_check_at = Some(self.slow_check_at.map_or(due, |at| at.min(due)));
    }

    /// The writer queue of `peer`'s newest session that still has one,
    /// forgetting the sessions that ended; `None` once none has.
    fn writer(&mut self, peer: AccountId) -> Option<WriterQueue> {
        let sessions = &mut self.peers.get_mut(&peer)?.sessions;
        while let Some((_, queue)) = sessions.last() {
            if let Some(queue) = queue.upgrade() {
                return Some(queue);
            }
            sessions.pop();
        }
        None
    }

    /// `peer` has no session with a writer left: it leaves every topic.
    fn drop_peer(&mut self, peer: AccountId, now: Instant) -> Vec<RoomGossipAction> {
        self.peers.remove(&peer);
        self.shared.peer_topics().remove(&peer);
        self.core.peer_down(peer, now)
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

/// Whether the store holds `operation` in one of `scopes`.
fn holds(store: &Store, scopes: &[RoomScopeId], operation: RoomOperationId) -> bool {
    stored_operation(store, scopes, operation).is_some()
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
