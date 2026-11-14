//! Pure PlumTree core for live fan-out in scoped Spaces (plan M11a).
//!
//! [`RoomGossipCore`] keeps one broadcast tree per topic -- a Space's
//! governance scope, or one channel with its writer lanes, named by that
//! scope's [`RoomScopeId`] -- over the sessions decision 24's runtime already
//! chose, with peers named by their [`AccountId`]. It does no IO, reads no
//! clock and draws no randomness it was not seeded with: the caller feeds it
//! events and performs the [`RoomGossipAction`]s it returns, and the driver
//! (M11c) owns sessions, frames and time.
//!
//! # Validate before forward
//!
//! ADR 0021 rejected stock `iroh-gossip` because its engine caches and
//! forwards a payload before the application can authorize it. This core
//! never sees an operation body: a tree carries only the 32-byte id of an
//! operation this device has already admitted, and no input takes received
//! content. An id enters a tree only through [`RoomGossipCore::broadcast`]
//! (authored here, or admitted through a join exchange) or
//! [`RoomGossipCore::admitted_push`] (admitted after arriving by eager push),
//! so every [`RoomGossipAction::Push`] names an operation the caller admitted.
//!
//! # Caller contract
//!
//! - A topic's neighbours are the live sessions whose peer may read it:
//!   [`RoomGossipCore::neighbour_up`] when one starts, and
//!   [`RoomGossipCore::neighbour_down`] or [`RoomGossipCore::peer_down`] when
//!   it ends or the peer loses read access. Frames from a peer that is not a
//!   neighbour of their topic are ignored, nothing is sent to a peer after its
//!   removal, and a topic's state is dropped with its last neighbour.
//! - Operations pulled through anti-entropy never enter a tree.
//! - A push of an operation the device already holds is reported with
//!   [`RoomGossipCore::duplicate_push`]. The core prunes the sender only while
//!   it remembers the operation, for [`ROOM_GOSSIP_DUPLICATE_WINDOW`] (90 s)
//!   after it was first fed: the proto forgets ids after the same time and
//!   would take a later copy for a new operation and forward it again, so
//!   later duplicates are ignored. Replies to grafts come from the proto's
//!   30 s message cache, inside that window.
//! - [`RoomGossipCore::ihave`] takes only announcements of operations the
//!   device does not hold: the proto grafts every id it has not seen.
//! - Every [`RoomGossipAction::ScheduleTimer`] is answered once, with
//!   [`RoomGossipCore::timer_fired`] after its instant; tokens of a dropped
//!   topic are ignored.
//! - `now` is the current instant; the core never lets time run backwards.
//! - Rounds above [`ROOM_GOSSIP_MAX_ROUND`] are clamped, in and out.
//!
//! # Pinned proto surface
//!
//! Built against `iroh-gossip =0.101.0` with default features off; recheck
//! all of this on a version bump.
//!
//! - `proto::topic::State::<AccountId, R>::{with_rng, handle, endpoint}`, with
//!   `R: rand::Rng` (rand 0.10, which is the `rand_core` 0.10 trait).
//! - `topic::InEvent::{RecvMessage, Command, TimerExpired, PeerDisconnected}`
//!   and `topic::Command::Broadcast(Bytes, proto::Scope::Swarm)`.
//! - `topic::OutEvent::{SendMessage, EmitEvent, ScheduleTimer, DisconnectPeer,
//!   PeerData}`, `topic::Message::{Swarm, Gossip}`, `topic::Event::{NeighborUp,
//!   NeighborDown, Received}` with the public `content`, `delivered_from` and
//!   `scope` fields of its payload, `proto::DeliveryScope::{Swarm, Neighbors}`,
//!   and `topic::Timer::{Swarm, Gossip}`, whose payloads stay opaque.
//! - `topic::Config { membership: proto::HyparviewConfig, broadcast:
//!   proto::PlumtreeConfig, .. }`: `active_view_capacity`,
//!   `message_id_retention` and the PlumTree timers
//!   ([`ROOM_GOSSIP_GRAFT_TIMEOUT`], [`ROOM_GOSSIP_GRAFT_RETRY`],
//!   [`ROOM_GOSSIP_DISPATCH_TIMEOUT`]) are set here; the 30 s message cache,
//!   eviction every second and the 4 KiB message size are the defaults.
//! - A message id is `blake3::hash(content)`, checked on every received push.
//! - Postcard layouts, because the message fields are private:
//!   `plumtree::Message` variant 0 is `Gossip { id: [u8; 32], content: bytes,
//!   scope: DeliveryScope }` with scope variant 0 `Swarm(round: u16)`, 1 is
//!   `Prune`, 2 is `Graft { id: Option<[u8; 32]>, round: u16 }` and 3 is
//!   `IHave(Vec<{ id: [u8; 32], round: u16 }>)`; `hyparview::Message` variant
//!   4 is `Neighbor { priority: Priority, data: Option<PeerData> }` with
//!   priority variant 0 `High`.
//!
//! # Bridged gaps
//!
//! - `plumtree::State` sits in a private module, so each topic drives the
//!   whole `topic::State` with HyParView inert: its active view never fills
//!   (capacity `usize::MAX`), a neighbour is added by feeding HyParView an
//!   unsolicited high-priority `Neighbor` message and removed with
//!   `PeerDisconnected`, its passive view is never fed, and its own messages,
//!   timers, disconnects and neighbour events are dropped.
//! - Message fields are private, so messages are built from and read through
//!   their postcard encoding, with plain tuples as mirror types. A layout that
//!   stops matching never panics (net-room-mailbox #9): the first mismatch
//!   turns gossip off for the process ([`room_gossip_layout_broken`]) and logs
//!   it once; sessions still catch up through anti-entropy. A unit test pins
//!   the layout, so an upgrade fails in CI first.
//! - HyParView still takes an RNG: each topic gets a SplitMix64 seeded from
//!   the caller's seed and the topic id. With an empty passive view it is
//!   never drawn from.
//! - PlumTree keeps a removed peer's queued announcements, so every send is
//!   checked against the topic's current neighbours.
//! - PlumTree keeps an announced id whose announcers were all grafted in vain
//!   until a neighbour goes down, so when an id that was only announced ages
//!   out, the core reports its own id as disconnected, which sweeps exactly
//!   those entries.
//! - `Round::next` overflows at `u16::MAX`, so rounds are clamped.
//! - Proto message ids are hashes, so each topic maps them back to operation
//!   ids for [`ROOM_GOSSIP_DUPLICATE_WINDOW`], tracking at most
//!   `MAX_ANNOUNCED_OPERATIONS` ids that were only announced. Announcements
//!   are unsigned, so each neighbour gets an equal share of that bound: one
//!   neighbour announcing ids nobody holds fills its own share, never the
//!   others'.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque, btree_map, hash_map},
    convert::Infallible,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use hub_core::{
    ids::{AccountId, RoomOperationId, RoomScopeId},
    limits::ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND,
};
use iroh_gossip::proto::{
    DeliveryScope, HyparviewConfig, PlumtreeConfig, Scope,
    topic::{
        Command as ProtoCommand, Config as ProtoConfig, Event as ProtoEvent, InEvent as ProtoIn,
        Message as ProtoMessage, OutEvent as ProtoOut, State as ProtoState, Timer as ProtoTimer,
    },
};

/// Highest delivery round a push, announcement or graft carries -- the scoped
/// session frames' own bound, so every round the core returns fits a frame;
/// rounds above it are clamped on the way in and out.
pub const ROOM_GOSSIP_MAX_ROUND: u16 = ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND;

/// How long the core remembers an operation it was fed or announced. A
/// duplicate push within it prunes its sender; see the module docs.
pub const ROOM_GOSSIP_DUPLICATE_WINDOW: Duration = Duration::from_secs(90);

/// SYNC-ROBUST (PB-D): how long after an announcement of an operation it
/// lacks the core grafts the announcer (PlumTree's `graft_timeout_1`). It
/// stays short, iroh-gossip's 80 ms: every delivery that needs a graft waits
/// it, and PB-D's first 300 ms raised B1's p95 with one sender from 48 to
/// 262 ms. The graft storm G2 measured came from the retry below, not from
/// this timeout; an eager peer that only announces is grafted at once by the
/// driver. Measured at 80/200/20 ms: B1 p95 15 ms with one sender and
/// 106 ms with 100, G2 burst p95 632 ms.
pub const ROOM_GOSSIP_GRAFT_TIMEOUT: Duration = Duration::from_millis(80);

/// SYNC-ROBUST (PB-D): how long the core waits for a graft's answer before
/// it grafts the next announcer (PlumTree's `graft_timeout_2`). The paper
/// asks for about one round trip; the answer also waits for the grafted
/// device to admit and push it, so the rule is at least one round trip plus
/// an admission. The 40 ms default is below a 100 ms round trip, so every
/// announcer was grafted before the first answer could arrive: every graft
/// turns its link eager, the next message comes down all of them and is
/// pruned again -- G2 measured 4.8 eager copies per delivery.
pub const ROOM_GOSSIP_GRAFT_RETRY: Duration = Duration::from_millis(200);

/// SYNC-ROBUST (PB-D): how long the core gathers announcements for a peer
/// before it sends them (PlumTree's `dispatch_timeout`): one frame per
/// peer and topic for a burst, instead of the 5 ms default's many.
pub const ROOM_GOSSIP_DISPATCH_TIMEOUT: Duration = Duration::from_millis(20);

/// Ids a topic tracks that were announced but never admitted; further
/// announcements are dropped until older ones age out. Each neighbour may
/// hold an equal share of them, counted by the first announcer of an id.
const MAX_ANNOUNCED_OPERATIONS: usize = 4_096;

const PINNED_LAYOUT: &str = "iroh-gossip 0.101.0 message layout";

/// Set once a message stopped matching [`PINNED_LAYOUT`]; from then on no
/// topic feeds or sends anything. Each test thread has its own, so a test of
/// the mismatch leaves the others' gossip on.
#[cfg(not(test))]
static LAYOUT_BROKEN: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local! {
    static LAYOUT_BROKEN: AtomicBool = const { AtomicBool::new(false) };
}

fn layout_flag<R>(read: impl FnOnce(&AtomicBool) -> R) -> R {
    #[cfg(not(test))]
    return read(&LAYOUT_BROKEN);
    #[cfg(test)]
    return LAYOUT_BROKEN.with(read);
}

/// Whether iroh-gossip's message layout stopped matching the one this module
/// reads and writes, which turned room gossip off for this process.
#[must_use]
pub fn room_gossip_layout_broken() -> bool {
    layout_flag(|flag| flag.load(Ordering::Relaxed))
}

/// Clears the process-wide layout latch. A swap calls it before the next
/// account opens: a mismatch seen while one account ran must not leave the
/// next one without gossip. A layout that is still wrong latches again on its
/// first message.
pub fn forget_process_state() {
    layout_flag(|flag| flag.store(false, Ordering::Relaxed));
}

/// Records a layout mismatch, logged on the first only.
fn layout_mismatch<T>() -> Option<T> {
    if !layout_flag(|flag| flag.swap(true, Ordering::Relaxed)) {
        tracing::error!(
            "{PINNED_LAYOUT} no longer matches iroh-gossip; room gossip is off for this process"
        );
    }
    None
}

/// `decoded`, or a recorded layout mismatch.
fn pinned<T>(decoded: Result<T, postcard::Error>) -> Option<T> {
    decoded.ok().or_else(layout_mismatch)
}

// Postcard variant indices of the pinned proto messages (see the module docs).
const GOSSIP_VARIANT: u32 = 0;
const PRUNE_VARIANT: u32 = 1;
const GRAFT_VARIANT: u32 = 2;
const IHAVE_VARIANT: u32 = 3;
const SWARM_SCOPE_VARIANT: u32 = 0;
const NEIGHBOR_VARIANT: u32 = 4;
const HIGH_PRIORITY_VARIANT: u32 = 0;

/// One lazily announced operation and the round its announcer would push it at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomGossipAnnouncement {
    pub operation: RoomOperationId,
    pub round: u16,
}

/// Opaque handle of a timer the core asked for; hand it back to
/// [`RoomGossipCore::timer_fired`] once its instant has passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomGossipTimer {
    topic: RoomScopeId,
    incarnation: u64,
    sequence: u64,
}

/// Work the caller performs for the core, in the order returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoomGossipAction {
    /// Send the operation in full (an eager push) at delivery round `round`.
    Push {
        topic: RoomScopeId,
        to: AccountId,
        operation: RoomOperationId,
        round: u16,
    },
    /// Announce operations without their bodies (a lazy push). Sorted by
    /// operation id; at most 116 at the proto's 4 KiB message size.
    IHave {
        topic: RoomScopeId,
        to: AccountId,
        announcements: Vec<RoomGossipAnnouncement>,
    },
    /// Ask `to` to push eagerly from now on and, naming an operation, to
    /// send it.
    Graft {
        topic: RoomScopeId,
        to: AccountId,
        operation: Option<RoomOperationId>,
        round: u16,
    },
    /// Ask `to` to only announce from now on.
    Prune { topic: RoomScopeId, to: AccountId },
    /// Call [`RoomGossipCore::timer_fired`] with `timer` once `at` has passed.
    ScheduleTimer { at: Instant, timer: RoomGossipTimer },
    /// An admitted push was new to the tree: `from` delivered it at `round`.
    Delivered {
        topic: RoomScopeId,
        operation: RoomOperationId,
        from: AccountId,
        round: u16,
    },
}

/// Size of one topic's state, for diagnostics and bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomGossipTopicStats {
    pub neighbours: usize,
    pub tracked_operations: usize,
    pub pending_timers: usize,
}

/// One device's gossip state for every topic it has neighbours in; see the
/// module docs.
#[derive(Debug)]
pub struct RoomGossipCore {
    me: AccountId,
    seed: u64,
    topics: BTreeMap<RoomScopeId, TopicGossip>,
    incarnations: u64,
    now: Option<Instant>,
}

impl RoomGossipCore {
    /// Creates an empty core for this device's account. `seed` feeds the only
    /// randomness the proto asks for, so one seed replays one run.
    #[must_use]
    pub fn new(me: AccountId, seed: u64) -> Self {
        Self {
            me,
            seed,
            topics: BTreeMap::new(),
            incarnations: 0,
            now: None,
        }
    }

    /// A session with `peer`, who may read `topic`, is live.
    #[must_use = "the caller performs every returned action"]
    pub fn neighbour_up(
        &mut self,
        topic: RoomScopeId,
        peer: AccountId,
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        if peer == self.me {
            return actions;
        }
        let state = match self.topics.entry(topic) {
            btree_map::Entry::Occupied(entry) => entry.into_mut(),
            btree_map::Entry::Vacant(entry) => {
                self.incarnations += 1;
                entry.insert(TopicGossip::new(
                    topic,
                    self.incarnations,
                    self.me,
                    self.seed,
                ))
            }
        };
        state.expire(now, &mut actions);
        if state.neighbours.insert(peer) {
            // PlumTree takes a new neighbour as eager.
            state.eager.insert(peer);
            if let Some(message) = neighbour_message() {
                state.feed(ProtoIn::RecvMessage(peer, message), now, &mut actions);
            }
        }
        actions
    }

    /// The session with `peer` ended, or `peer` may no longer read `topic`.
    #[must_use = "the caller performs every returned action"]
    pub fn neighbour_down(
        &mut self,
        topic: RoomScopeId,
        peer: AccountId,
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        let Some(state) = self.topics.get_mut(&topic) else {
            return actions;
        };
        if !state.neighbours.remove(&peer) {
            return actions;
        }
        state.eager.remove(&peer);
        if state.neighbours.is_empty() {
            // Nothing reaches a topic without neighbours: drop it with its
            // timers, whose tokens are ignored from now on.
            self.topics.remove(&topic);
            return actions;
        }
        state.expire(now, &mut actions);
        state.feed(ProtoIn::PeerDisconnected(peer), now, &mut actions);
        actions
    }

    /// Every session with `peer` ended: it leaves every topic.
    #[must_use = "the caller performs every returned action"]
    pub fn peer_down(&mut self, peer: AccountId, now: Instant) -> Vec<RoomGossipAction> {
        let topics: Vec<RoomScopeId> = self
            .topics
            .iter()
            .filter(|(_, state)| state.neighbours.contains(&peer))
            .map(|(topic, _)| *topic)
            .collect();
        topics
            .into_iter()
            .flat_map(|topic| self.neighbour_down(topic, peer, now))
            .collect()
    }

    /// This device admitted `operation`, authored here or admitted through a
    /// join exchange: start a broadcast. Without neighbours there is nobody
    /// to tell, and anti-entropy carries it later.
    #[must_use = "the caller performs every returned action"]
    pub fn broadcast(
        &mut self,
        topic: RoomScopeId,
        operation: RoomOperationId,
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        let Some(state) = self.topics.get_mut(&topic) else {
            return actions;
        };
        state.expire(now, &mut actions);
        if state.operations.admit(operation, now) {
            let content = operation.as_bytes().to_vec().into();
            state.feed(
                ProtoIn::Command(ProtoCommand::Broadcast(content, Scope::Swarm)),
                now,
                &mut actions,
            );
        }
        actions
    }

    /// This device admitted `operation`, which arrived from `from` by eager
    /// push at `round`: forward it along the tree.
    #[must_use = "the caller performs every returned action"]
    pub fn admitted_push(
        &mut self,
        topic: RoomScopeId,
        from: AccountId,
        operation: RoomOperationId,
        round: u16,
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        if let Some(state) = self.topic_from(topic, from, now, &mut actions) {
            // Fed again once admitted, the proto takes it for a duplicate and
            // prunes the sender instead of forwarding it.
            state.operations.admit(operation, now);
            if let Some(message) = push_message(&operation, clamp_round(round)) {
                state.feed(ProtoIn::RecvMessage(from, message), now, &mut actions);
            }
        }
        actions
    }

    /// `from` pushed `operation`, which this device already held. The sender
    /// is pruned only within [`ROOM_GOSSIP_DUPLICATE_WINDOW`] of the core
    /// first being fed the operation; see the module docs.
    #[must_use = "the caller performs every returned action"]
    pub fn duplicate_push(
        &mut self,
        topic: RoomScopeId,
        from: AccountId,
        operation: RoomOperationId,
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        if let Some(state) = self.topic_from(topic, from, now, &mut actions)
            && state.operations.is_admitted(&operation)
        {
            // The proto ignores a duplicate's round.
            if let Some(message) = push_message(&operation, 0) {
                state.feed(ProtoIn::RecvMessage(from, message), now, &mut actions);
            }
        }
        actions
    }

    /// `from` announced operations this device does not hold.
    #[must_use = "the caller performs every returned action"]
    pub fn ihave(
        &mut self,
        topic: RoomScopeId,
        from: AccountId,
        announcements: &[RoomGossipAnnouncement],
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        if let Some(state) = self.topic_from(topic, from, now, &mut actions) {
            let entries: Vec<([u8; 32], u16)> = announcements
                .iter()
                .filter(|announcement| {
                    state.operations.announce(
                        announcement.operation,
                        from,
                        state.neighbours.len(),
                        now,
                    )
                })
                .map(|announcement| {
                    (
                        message_id(&announcement.operation),
                        clamp_round(announcement.round),
                    )
                })
                .collect();
            if !entries.is_empty()
                && let Some(message) = ihave_message(&entries)
            {
                state.feed(ProtoIn::RecvMessage(from, message), now, &mut actions);
            }
        }
        actions
    }

    /// `from` asks for eager pushes and, naming an operation, for that
    /// operation, which is sent only if it was admitted here.
    #[must_use = "the caller performs every returned action"]
    pub fn graft(
        &mut self,
        topic: RoomScopeId,
        from: AccountId,
        operation: Option<RoomOperationId>,
        round: u16,
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        if let Some(state) = self.topic_from(topic, from, now, &mut actions) {
            // A graft makes its sender eager.
            state.eager.insert(from);
            if let Some(message) = graft_message(operation.as_ref(), clamp_round(round)) {
                state.feed(ProtoIn::RecvMessage(from, message), now, &mut actions);
            }
        }
        actions
    }

    /// `from` asks for announcements only.
    #[must_use = "the caller performs every returned action"]
    pub fn prune(
        &mut self,
        topic: RoomScopeId,
        from: AccountId,
        now: Instant,
    ) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        if let Some(state) = self.topic_from(topic, from, now, &mut actions) {
            // A prune makes its sender lazy.
            state.eager.remove(&from);
            if let Some(message) = prune_message() {
                state.feed(ProtoIn::RecvMessage(from, message), now, &mut actions);
            }
        }
        actions
    }

    /// A timer from a [`RoomGossipAction::ScheduleTimer`] is due.
    #[must_use = "the caller performs every returned action"]
    pub fn timer_fired(&mut self, timer: RoomGossipTimer, now: Instant) -> Vec<RoomGossipAction> {
        let now = self.advance(now);
        let mut actions = Vec::new();
        if let Some(state) = self.topics.get_mut(&timer.topic)
            && state.incarnation == timer.incarnation
            && let Some(proto_timer) = state.timers.remove(&timer.sequence)
        {
            state.expire(now, &mut actions);
            state.feed(ProtoIn::TimerExpired(proto_timer), now, &mut actions);
        }
        actions
    }

    /// SYNC-ROBUST (PB-D): whether `peer` is in `topic`'s eager set: a link
    /// the tree pushes along both ways. An announcement from such a peer
    /// means it chose not to push -- it lags, or this device's queue toward
    /// it is congested -- so the caller grafts it at once rather than
    /// waiting [`ROOM_GOSSIP_GRAFT_TIMEOUT`] for a push that is not coming.
    #[must_use]
    pub fn is_eager(&self, topic: &RoomScopeId, peer: AccountId) -> bool {
        self.topics
            .get(topic)
            .is_some_and(|state| state.eager.contains(&peer))
    }

    /// The size of `topic`'s state, or `None` once it has no neighbours.
    #[must_use]
    pub fn topic_stats(&self, topic: &RoomScopeId) -> Option<RoomGossipTopicStats> {
        self.topics.get(topic).map(|state| RoomGossipTopicStats {
            neighbours: state.neighbours.len(),
            tracked_operations: state.operations.len(),
            pending_timers: state.timers.len(),
        })
    }

    /// The later of `now` and every instant seen so far.
    fn advance(&mut self, now: Instant) -> Instant {
        let now = self.now.map_or(now, |seen| seen.max(now));
        self.now = Some(now);
        now
    }

    /// `topic`'s state, with expired ids forgotten, if `peer` is one of its
    /// neighbours.
    fn topic_from(
        &mut self,
        topic: RoomScopeId,
        peer: AccountId,
        now: Instant,
        actions: &mut Vec<RoomGossipAction>,
    ) -> Option<&mut TopicGossip> {
        let state = self.topics.get_mut(&topic)?;
        state.expire(now, actions);
        state.neighbours.contains(&peer).then_some(state)
    }
}

/// One topic's proto state and what the core keeps beside it.
#[derive(Debug)]
struct TopicGossip {
    topic: RoomScopeId,
    /// Tells this topic's timer tokens apart from those of an earlier state
    /// for the same topic.
    incarnation: u64,
    proto: ProtoState<AccountId, TopicRng>,
    neighbours: BTreeSet<AccountId>,
    /// SYNC-ROBUST (PB-D): the neighbours PlumTree holds eager, mirrored from
    /// what moves them, since the proto keeps its sets private: a new
    /// neighbour and a graft either way make a peer eager, a prune either
    /// way makes it lazy. Always a subset of `neighbours`.
    eager: BTreeSet<AccountId>,
    operations: TrackedOperations,
    timers: BTreeMap<u64, ProtoTimer<AccountId>>,
    next_timer: u64,
}

impl TopicGossip {
    fn new(topic: RoomScopeId, incarnation: u64, me: AccountId, seed: u64) -> Self {
        Self {
            topic,
            incarnation,
            proto: ProtoState::with_rng(me, None, proto_config(), TopicRng::new(seed, &topic)),
            neighbours: BTreeSet::new(),
            eager: BTreeSet::new(),
            operations: TrackedOperations::default(),
            timers: BTreeMap::new(),
            next_timer: 0,
        }
    }

    /// Forgets ids whose window has ended. When one of them had only been
    /// announced, PlumTree may still hold it as missing with no announcer
    /// left; reporting this device's own id as disconnected sweeps exactly
    /// those entries and changes nothing else.
    fn expire(&mut self, now: Instant, actions: &mut Vec<RoomGossipAction>) {
        if self.operations.expire(now) {
            let me = *self.proto.endpoint();
            self.feed(ProtoIn::PeerDisconnected(me), now, actions);
        }
    }

    /// Hands `event` to the proto and translates what it asks for.
    fn feed(
        &mut self,
        event: ProtoIn<AccountId>,
        now: Instant,
        actions: &mut Vec<RoomGossipAction>,
    ) {
        if room_gossip_layout_broken() {
            return;
        }
        let outputs: Vec<_> = self
            .proto
            .handle(event, n0_future::time::Instant::from_std(now))
            .collect();
        for output in outputs {
            match output {
                ProtoOut::SendMessage(to, ProtoMessage::Gossip(message)) => {
                    // A removed neighbour gets nothing, not even an
                    // announcement queued for it before its removal.
                    if self.neighbours.contains(&to) {
                        let Some(encoded) = pinned(postcard::to_allocvec(&message)) else {
                            continue;
                        };
                        let Some((variant, _)) = pinned(postcard::take_from_bytes::<u32>(&encoded))
                        else {
                            continue;
                        };
                        // The proto moved `to` as it sent this.
                        match variant {
                            GRAFT_VARIANT => {
                                self.eager.insert(to);
                            }
                            PRUNE_VARIANT => {
                                self.eager.remove(&to);
                            }
                            _ => {}
                        }
                        actions.extend(self.send_action(to, &encoded));
                    }
                }
                ProtoOut::EmitEvent(ProtoEvent::Received(event)) => {
                    let DeliveryScope::Swarm(round) = event.scope else {
                        continue;
                    };
                    let Some(round) = pinned(postcard::to_allocvec(&round))
                        .and_then(|round| pinned(postcard::from_bytes::<u16>(&round)))
                    else {
                        continue;
                    };
                    let Some(operation) = operation_from_content(&event.content) else {
                        continue;
                    };
                    actions.push(RoomGossipAction::Delivered {
                        topic: self.topic,
                        operation,
                        from: event.delivered_from,
                        round,
                    });
                }
                ProtoOut::ScheduleTimer(delay, timer @ ProtoTimer::Gossip(_)) => {
                    let sequence = self.next_timer;
                    self.next_timer += 1;
                    self.timers.insert(sequence, timer);
                    actions.push(RoomGossipAction::ScheduleTimer {
                        at: now + delay,
                        timer: RoomGossipTimer {
                            topic: self.topic,
                            incarnation: self.incarnation,
                            sequence,
                        },
                    });
                }
                // HyParView is inert: its messages, timers, neighbour events,
                // disconnects and peer data never leave the core.
                ProtoOut::SendMessage(_, ProtoMessage::Swarm(_))
                | ProtoOut::EmitEvent(ProtoEvent::NeighborUp(_) | ProtoEvent::NeighborDown(_))
                | ProtoOut::ScheduleTimer(_, ProtoTimer::Swarm(_))
                | ProtoOut::DisconnectPeer(_)
                | ProtoOut::PeerData(..) => {}
            }
        }
    }

    /// Translates one encoded PlumTree message addressed to `to`.
    fn send_action(&self, to: AccountId, encoded: &[u8]) -> Option<RoomGossipAction> {
        let topic = self.topic;
        let (variant, fields) = pinned(postcard::take_from_bytes::<u32>(encoded))?;
        match variant {
            GOSSIP_VARIANT => {
                let ((_, content, scope), rest) =
                    pinned(postcard::take_from_bytes::<([u8; 32], &[u8], u32)>(fields))?;
                // The core only broadcasts to the swarm.
                if scope != SWARM_SCOPE_VARIANT {
                    return layout_mismatch();
                }
                let round: u16 = pinned(postcard::from_bytes(rest))?;
                let operation = operation_from_content(content)?;
                // The proto caches and forwards only what the core fed it as
                // admitted; checked here all the same.
                self.operations
                    .is_admitted(&operation)
                    .then_some(RoomGossipAction::Push {
                        topic,
                        to,
                        operation,
                        round: clamp_round(round),
                    })
            }
            PRUNE_VARIANT => Some(RoomGossipAction::Prune { topic, to }),
            GRAFT_VARIANT => {
                let (id, round): (Option<[u8; 32]>, u16) = pinned(postcard::from_bytes(fields))?;
                let operation = match id {
                    Some(id) => Some(self.operations.operation(&id)?),
                    None => None,
                };
                Some(RoomGossipAction::Graft {
                    topic,
                    to,
                    operation,
                    round: clamp_round(round),
                })
            }
            IHAVE_VARIANT => {
                let entries: Vec<([u8; 32], u16)> = pinned(postcard::from_bytes(fields))?;
                let mut announcements: Vec<RoomGossipAnnouncement> = entries
                    .iter()
                    .filter_map(|(id, round)| {
                        Some(RoomGossipAnnouncement {
                            operation: self.operations.operation(id)?,
                            round: clamp_round(*round),
                        })
                    })
                    .collect();
                announcements.sort_unstable();
                (!announcements.is_empty()).then_some(RoomGossipAction::IHave {
                    topic,
                    to,
                    announcements,
                })
            }
            // PlumTree has no other message variant in the pinned layout.
            _ => layout_mismatch(),
        }
    }
}

/// Operation ids a topic knows, keyed by proto message id, each forgotten
/// [`ROOM_GOSSIP_DUPLICATE_WINDOW`] after it was first admitted or, if never
/// admitted, first announced.
#[derive(Debug, Default)]
struct TrackedOperations {
    by_message: HashMap<[u8; 32], TrackedOperation>,
    expiry: VecDeque<(Instant, [u8; 32])>,
    announced: usize,
    /// Of `announced`, how many each neighbour announced first.
    announced_by: BTreeMap<AccountId, usize>,
}

#[derive(Debug)]
struct TrackedOperation {
    operation: RoomOperationId,
    /// `None` once admitted; until then, the neighbour that announced it
    /// first.
    announcer: Option<AccountId>,
    expires_at: Instant,
}

impl TrackedOperations {
    fn len(&self) -> usize {
        self.by_message.len()
    }

    fn is_admitted(&self, operation: &RoomOperationId) -> bool {
        self.by_message
            .get(&message_id(operation))
            .is_some_and(|tracked| tracked.announcer.is_none())
    }

    /// One id only announced, first by `announcer`, is no longer.
    fn unannounce(&mut self, announcer: AccountId) {
        self.announced -= 1;
        if let btree_map::Entry::Occupied(mut count) = self.announced_by.entry(announcer) {
            *count.get_mut() -= 1;
            if *count.get() == 0 {
                count.remove();
            }
        }
    }

    fn operation(&self, message_id: &[u8; 32]) -> Option<RoomOperationId> {
        self.by_message
            .get(message_id)
            .map(|tracked| tracked.operation)
    }

    /// Records an operation fed as admitted; false if it already was.
    fn admit(&mut self, operation: RoomOperationId, now: Instant) -> bool {
        let id = message_id(&operation);
        let expires_at = now + ROOM_GOSSIP_DUPLICATE_WINDOW;
        match self.by_message.get_mut(&id) {
            Some(tracked) => {
                let Some(announcer) = tracked.announcer.take() else {
                    return false;
                };
                // Admitted after an announcement: its window restarts with
                // the proto's own.
                tracked.expires_at = expires_at;
                self.unannounce(announcer);
            }
            None => {
                self.by_message.insert(
                    id,
                    TrackedOperation {
                        operation,
                        announcer: None,
                        expires_at,
                    },
                );
            }
        }
        self.expiry.push_back((expires_at, id));
        true
    }

    /// Records `from`'s announcement, one of the topic's `neighbours`; false
    /// if the proto must not see it, because the operation was admitted, too
    /// many ids are only announced, or `from` holds its share of them.
    fn announce(
        &mut self,
        operation: RoomOperationId,
        from: AccountId,
        neighbours: usize,
        now: Instant,
    ) -> bool {
        let id = message_id(&operation);
        if let Some(tracked) = self.by_message.get(&id) {
            // A repeated announcement keeps the first one's expiry, so each
            // id has at most two expiry entries.
            return tracked.announcer.is_some();
        }
        let share = MAX_ANNOUNCED_OPERATIONS / neighbours.max(1);
        if self.announced >= MAX_ANNOUNCED_OPERATIONS
            || self.announced_by.get(&from).copied().unwrap_or(0) >= share
        {
            return false;
        }
        let expires_at = now + ROOM_GOSSIP_DUPLICATE_WINDOW;
        self.by_message.insert(
            id,
            TrackedOperation {
                operation,
                announcer: Some(from),
                expires_at,
            },
        );
        self.expiry.push_back((expires_at, id));
        self.announced += 1;
        *self.announced_by.entry(from).or_default() += 1;
        true
    }

    /// Forgets ids whose window has ended; true if one of them had only been
    /// announced.
    fn expire(&mut self, now: Instant) -> bool {
        let mut announced_expired = false;
        while let Some(&(expires_at, id)) = self.expiry.front()
            && expires_at <= now
        {
            self.expiry.pop_front();
            // Otherwise the entry is stale: the id was admitted after it was
            // announced and expires later.
            if let hash_map::Entry::Occupied(entry) = self.by_message.entry(id)
                && entry.get().expires_at == expires_at
            {
                let tracked = entry.remove();
                if let Some(announcer) = tracked.announcer {
                    self.unannounce(announcer);
                    announced_expired = true;
                }
            }
        }
        announced_expired
    }
}

/// SplitMix64 for HyParView, the only proto part that takes an RNG.
#[derive(Debug)]
struct TopicRng(u64);

impl TopicRng {
    fn new(seed: u64, topic: &RoomScopeId) -> Self {
        let [a, b, c, d, e, f, g, h, ..] = *topic.as_bytes();
        Self(seed ^ u64::from_le_bytes([a, b, c, d, e, f, g, h]))
    }

    fn step(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

impl rand_core::TryRng for TopicRng {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        Ok((self.step() >> 32) as u32)
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        Ok(self.step())
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        rand_core::utils::fill_bytes_via_next_word(dst, || Ok(self.step()))
    }
}

fn proto_config() -> ProtoConfig {
    ProtoConfig {
        membership: HyparviewConfig {
            // Never full, so HyParView never evicts a neighbour the session
            // runtime chose.
            active_view_capacity: usize::MAX,
            ..HyparviewConfig::default()
        },
        broadcast: PlumtreeConfig {
            graft_timeout_1: ROOM_GOSSIP_GRAFT_TIMEOUT,
            graft_timeout_2: ROOM_GOSSIP_GRAFT_RETRY,
            dispatch_timeout: ROOM_GOSSIP_DISPATCH_TIMEOUT,
            // The duplicate window holds only while the proto remembers ids
            // at least as long.
            message_id_retention: ROOM_GOSSIP_DUPLICATE_WINDOW,
            ..PlumtreeConfig::default()
        },
        ..ProtoConfig::default()
    }
}

fn clamp_round(round: u16) -> u16 {
    round.min(ROOM_GOSSIP_MAX_ROUND)
}

/// PlumTree's id for an operation: the blake3 hash of the pushed content,
/// which is the operation id.
fn message_id(operation: &RoomOperationId) -> [u8; 32] {
    *blake3::hash(operation.as_bytes()).as_bytes()
}

/// The operation a pushed content names: the core only broadcasts 32-byte
/// operation ids.
fn operation_from_content(content: &[u8]) -> Option<RoomOperationId> {
    content.try_into().ok().map(RoomOperationId::from_bytes)
}

/// A PlumTree message decoded from its postcard encoding.
fn plumtree_message(encoded: &[u8]) -> Option<ProtoMessage<AccountId>> {
    pinned(postcard::from_bytes(encoded)).map(ProtoMessage::Gossip)
}

fn push_message(operation: &RoomOperationId, round: u16) -> Option<ProtoMessage<AccountId>> {
    let content: &[u8] = operation.as_bytes();
    let encoded = pinned(postcard::to_allocvec(&(
        GOSSIP_VARIANT,
        message_id(operation),
        content,
        SWARM_SCOPE_VARIANT,
        round,
    )))?;
    plumtree_message(&encoded)
}

fn prune_message() -> Option<ProtoMessage<AccountId>> {
    plumtree_message(&pinned(postcard::to_allocvec(&PRUNE_VARIANT))?)
}

fn graft_message(
    operation: Option<&RoomOperationId>,
    round: u16,
) -> Option<ProtoMessage<AccountId>> {
    let encoded = pinned(postcard::to_allocvec(&(
        GRAFT_VARIANT,
        operation.map(message_id),
        round,
    )))?;
    plumtree_message(&encoded)
}

fn ihave_message(entries: &[([u8; 32], u16)]) -> Option<ProtoMessage<AccountId>> {
    plumtree_message(&pinned(postcard::to_allocvec(&(IHAVE_VARIANT, entries)))?)
}

/// HyParView's unsolicited high-priority `Neighbor` without peer data: it puts
/// the sender in the active view, which tells PlumTree a neighbour is up.
fn neighbour_message() -> Option<ProtoMessage<AccountId>> {
    let encoded = pinned(postcard::to_allocvec(&(
        NEIGHBOR_VARIANT,
        HIGH_PRIORITY_VARIANT,
        None::<()>,
    )))?;
    pinned(postcard::from_bytes(&encoded)).map(ProtoMessage::Swarm)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use iroh_gossip::proto::topic::Message as ProtoMessage;

    use super::{
        ROOM_GOSSIP_DUPLICATE_WINDOW, forget_process_state, graft_message, ihave_message,
        neighbour_message, pinned, plumtree_message, proto_config, prune_message, push_message,
        room_gossip_layout_broken,
    };

    /// net-room-mailbox #9: every message this module builds round-trips
    /// through iroh-gossip's own encoding byte for byte, so a release that
    /// changes the layout fails here, never in production.
    #[test]
    fn every_built_message_round_trips_through_the_pinned_layout() {
        let operation = hub_core::ids::RoomOperationId::from_bytes([7; 32]);
        let messages = [
            push_message(&operation, 3),
            prune_message(),
            graft_message(Some(&operation), 2),
            graft_message(None, 0),
            ihave_message(&[([9; 32], 1), ([8; 32], 4)]),
            neighbour_message(),
        ];
        for message in messages {
            let message = message.expect("the pinned layout builds every message");
            let encoded = postcard::to_allocvec(&message).unwrap();
            let decoded: ProtoMessage<hub_core::ids::AccountId> =
                postcard::from_bytes(&encoded).unwrap();
            assert_eq!(postcard::to_allocvec(&decoded).unwrap(), encoded);
        }
        assert!(!room_gossip_layout_broken());
    }

    /// A message that does not decode in the pinned layout is no panic: it
    /// turns gossip off and builds nothing.
    #[test]
    fn a_layout_mismatch_turns_gossip_off_without_a_panic() {
        assert!(pinned(postcard::from_bytes::<u16>(&[]).map(|_| ())).is_none());
        assert!(room_gossip_layout_broken());
        assert!(plumtree_message(&postcard::to_allocvec(&9_u32).unwrap()).is_none());
    }

    /// A swap clears the latch for the next account; a layout that is still
    /// wrong latches again on its first message.
    #[test]
    fn a_swap_clears_the_layout_latch_for_the_next_account() {
        assert!(pinned(postcard::from_bytes::<u16>(&[]).map(|_| ())).is_none());
        assert!(room_gossip_layout_broken());

        forget_process_state();

        assert!(!room_gossip_layout_broken());
        assert!(pinned(postcard::from_bytes::<u16>(&[]).map(|_| ())).is_none());
        assert!(room_gossip_layout_broken());
    }

    /// SYNC-ROBUST (PB-D): the proto runs with the PlumTree timers this
    /// module sets, never the defaults, and the retry waits at least a
    /// 100 ms round trip plus an admission.
    #[test]
    fn proto_config_pins_the_plumtree_timers() {
        let broadcast = proto_config().broadcast;
        assert_eq!(broadcast.graft_timeout_1, Duration::from_millis(80));
        assert_eq!(broadcast.graft_timeout_2, Duration::from_millis(200));
        assert_eq!(broadcast.dispatch_timeout, Duration::from_millis(20));
        assert_eq!(broadcast.message_id_retention, ROOM_GOSSIP_DUPLICATE_WINDOW);
        // The first graft is short for latency; the retry waits out a round
        // trip plus an admission, so announcers are not all grafted at once.
        assert!(broadcast.graft_timeout_2 > broadcast.graft_timeout_1);
    }
}
