//! The M11a gossip core ([`hub_net::RoomGossipCore`]): focused cases, then a
//! deterministic simulator of 50 and 500 cores.
//!
//! The simulator links cores into random graphs of degree about ten and moves
//! their frames in virtual time: each link has a fixed latency and keeps its
//! frames in order, a seeded share of eager pushes is refused and replaced by
//! an announcement (as the driver will do with a push its queue refuses), as
//! many prunes are lost, nodes leave and rejoin, and one node's link also
//! forges pushes and announcements of operations nobody may admit. The
//! monotonic clock is read once for an epoch; everything else is an offset
//! from it, so one seed replays one run.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use hub_core::ids::{AccountId, RoomOperationId, RoomScopeId};
use hub_net::{
    ROOM_GOSSIP_DISPATCH_TIMEOUT, ROOM_GOSSIP_DUPLICATE_WINDOW, ROOM_GOSSIP_GRAFT_TIMEOUT,
    ROOM_GOSSIP_MAX_ROUND, RoomGossipAction, RoomGossipAnnouncement, RoomGossipCore,
    RoomGossipTimer, RoomGossipTopicStats,
};

const TOPIC: RoomScopeId = RoomScopeId::from_bytes([0x5a; 32]);

fn account(index: u32) -> AccountId {
    let mut bytes = [0; 32];
    bytes[..4].copy_from_slice(&index.to_be_bytes());
    AccountId::from_bytes(bytes)
}

fn operation(index: u32) -> RoomOperationId {
    operation_id(0xa0, index)
}

fn operation_id(fill: u8, index: u32) -> RoomOperationId {
    let mut bytes = [fill; 32];
    bytes[..4].copy_from_slice(&index.to_be_bytes());
    RoomOperationId::from_bytes(bytes)
}

fn announcement(operation: RoomOperationId, round: u16) -> RoomGossipAnnouncement {
    RoomGossipAnnouncement { operation, round }
}

/// Pushes as (to, operation, round), sorted.
fn pushes(actions: &[RoomGossipAction]) -> Vec<(AccountId, RoomOperationId, u16)> {
    let mut pushes: Vec<_> = actions
        .iter()
        .filter_map(|action| match action {
            RoomGossipAction::Push {
                to,
                operation,
                round,
                ..
            } => Some((*to, *operation, *round)),
            _ => None,
        })
        .collect();
    pushes.sort_unstable();
    pushes
}

fn prunes(actions: &[RoomGossipAction]) -> Vec<AccountId> {
    actions
        .iter()
        .filter_map(|action| match action {
            RoomGossipAction::Prune { to, .. } => Some(*to),
            _ => None,
        })
        .collect()
}

/// Grafts as (to, operation, round).
fn grafts(actions: &[RoomGossipAction]) -> Vec<(AccountId, Option<RoomOperationId>, u16)> {
    actions
        .iter()
        .filter_map(|action| match action {
            RoomGossipAction::Graft {
                to,
                operation,
                round,
                ..
            } => Some((*to, *operation, *round)),
            _ => None,
        })
        .collect()
}

/// Delivery notices as (operation, from, round).
fn deliveries(actions: &[RoomGossipAction]) -> Vec<(RoomOperationId, AccountId, u16)> {
    actions
        .iter()
        .filter_map(|action| match action {
            RoomGossipAction::Delivered {
                operation,
                from,
                round,
                ..
            } => Some((*operation, *from, *round)),
            _ => None,
        })
        .collect()
}

/// One core and the timers it asked for, fired in deadline order.
struct Harness {
    core: RoomGossipCore,
    epoch: Instant,
    timers: Vec<(Instant, RoomGossipTimer)>,
}

impl Harness {
    fn new(me: u32, neighbours: &[u32]) -> Self {
        let epoch = Instant::now();
        let mut harness = Self {
            core: RoomGossipCore::new(account(me), u64::from(me)),
            epoch,
            timers: Vec::new(),
        };
        for &peer in neighbours {
            let actions = harness.core.neighbour_up(TOPIC, account(peer), epoch);
            assert!(
                harness.keep(actions).is_empty(),
                "a neighbour coming up sends nothing"
            );
        }
        harness
    }

    fn at(&self, millis: u64) -> Instant {
        self.epoch + Duration::from_millis(millis)
    }

    /// Keeps the timers among `actions` and returns the rest.
    fn keep(&mut self, actions: Vec<RoomGossipAction>) -> Vec<RoomGossipAction> {
        let mut rest = Vec::new();
        for action in actions {
            match action {
                RoomGossipAction::ScheduleTimer { at, timer } => self.timers.push((at, timer)),
                other => rest.push(other),
            }
        }
        rest
    }

    /// Fires every timer due by `now`, each at its own instant, and returns
    /// what they produced besides further timers.
    fn advance(&mut self, now: Instant) -> Vec<RoomGossipAction> {
        let mut produced = Vec::new();
        loop {
            let due = self
                .timers
                .iter()
                .enumerate()
                .filter(|(_, (at, _))| *at <= now)
                .min_by_key(|(_, timer)| **timer)
                .map(|(position, _)| position);
            let Some(position) = due else {
                return produced;
            };
            let (at, timer) = self.timers.remove(position);
            let actions = self.core.timer_fired(timer, at);
            produced.extend(self.keep(actions));
        }
    }
}

#[test]
fn first_broadcast_pushes_to_every_neighbour_at_round_zero() {
    let mut node = Harness::new(1, &[2, 3, 4]);
    let actions = node.core.broadcast(TOPIC, operation(1), node.at(0));
    let sent = node.keep(actions);
    assert_eq!(
        pushes(&sent),
        vec![
            (account(2), operation(1), 0),
            (account(3), operation(1), 0),
            (account(4), operation(1), 0),
        ]
    );
    assert_eq!(sent.len(), 3, "only pushes: {sent:?}");
}

#[test]
fn admitted_push_is_forwarded_one_round_further_except_to_its_sender() {
    let mut node = Harness::new(1, &[2, 3, 4]);
    let actions = node
        .core
        .admitted_push(TOPIC, account(2), operation(1), 3, node.at(0));
    let sent = node.keep(actions);
    assert_eq!(
        pushes(&sent),
        vec![(account(3), operation(1), 4), (account(4), operation(1), 4)]
    );
    assert_eq!(deliveries(&sent), vec![(operation(1), account(2), 3)]);
}

#[test]
fn duplicate_push_prunes_its_sender_only_within_the_duplicate_window() {
    let mut node = Harness::new(1, &[2, 3, 4]);
    let actions = node.core.broadcast(TOPIC, operation(1), node.at(0));
    node.keep(actions);
    assert!(node.advance(node.at(1_000)).is_empty());
    let actions = node
        .core
        .duplicate_push(TOPIC, account(3), operation(1), node.at(1_000));
    assert_eq!(
        node.keep(actions),
        vec![RoomGossipAction::Prune {
            topic: TOPIC,
            to: account(3),
        }]
    );

    // Peer 3 now hears of the next operation only lazily.
    assert!(node.advance(node.at(2_000)).is_empty());
    let actions = node.core.broadcast(TOPIC, operation(2), node.at(2_000));
    assert_eq!(
        pushes(&node.keep(actions)),
        vec![(account(2), operation(2), 0), (account(4), operation(2), 0)]
    );
    assert_eq!(
        node.advance(node.at(2_000) + ROOM_GOSSIP_DISPATCH_TIMEOUT),
        vec![RoomGossipAction::IHave {
            topic: TOPIC,
            to: account(3),
            announcements: vec![announcement(operation(2), 0)],
        }]
    );

    // Past the window the core has forgotten the operation: a late copy is
    // ignored rather than taken for a new operation.
    let late = node.epoch + ROOM_GOSSIP_DUPLICATE_WINDOW + Duration::from_millis(1);
    node.advance(late);
    let actions = node
        .core
        .duplicate_push(TOPIC, account(2), operation(1), late);
    assert!(actions.is_empty(), "{actions:?}");
    let actions = node
        .core
        .duplicate_push(TOPIC, account(4), operation(9), late);
    assert!(
        actions.is_empty(),
        "an operation never fed is ignored: {actions:?}"
    );
}

/// SYNC-ROBUST (PB-D): the core mirrors PlumTree's eager set: a new
/// neighbour is eager, a prune either way makes it lazy, and a graft either
/// way makes it eager again.
#[test]
fn eager_set_follows_neighbours_prunes_and_grafts() {
    let mut node = Harness::new(1, &[2, 3]);
    assert!(node.core.is_eager(&TOPIC, account(2)));
    assert!(!node.core.is_eager(&TOPIC, account(4)), "no neighbour");
    // A duplicate push prunes its sender.
    let actions = node.core.broadcast(TOPIC, operation(1), node.at(0));
    node.keep(actions);
    let actions = node
        .core
        .duplicate_push(TOPIC, account(2), operation(1), node.at(1));
    node.keep(actions);
    assert!(
        !node.core.is_eager(&TOPIC, account(2)),
        "pruned by this device"
    );
    // A graft from it makes it eager again.
    let actions = node.core.graft(TOPIC, account(2), None, 0, node.at(2));
    node.keep(actions);
    assert!(
        node.core.is_eager(&TOPIC, account(2)),
        "grafted by the peer"
    );
    // A prune from the other makes it lazy.
    let actions = node.core.prune(TOPIC, account(3), node.at(3));
    node.keep(actions);
    assert!(
        !node.core.is_eager(&TOPIC, account(3)),
        "pruned by the peer"
    );
    // An announcement from a lazy peer grafts it after the timeout, which
    // makes it eager again.
    let actions = node.core.ihave(
        TOPIC,
        account(3),
        &[announcement(operation(2), 1)],
        node.at(4),
    );
    node.keep(actions);
    let grafted = grafts(&node.advance(node.at(4) + ROOM_GOSSIP_GRAFT_TIMEOUT));
    assert_eq!(grafted, vec![(account(3), Some(operation(2)), 1)]);
    assert!(
        node.core.is_eager(&TOPIC, account(3)),
        "grafted by this device"
    );
    let actions = node.core.neighbour_down(TOPIC, account(3), node.at(5_000));
    node.keep(actions);
    assert!(!node.core.is_eager(&TOPIC, account(3)), "gone");
}

#[test]
fn announcement_of_a_missing_operation_grafts_its_announcer() {
    let mut node = Harness::new(1, &[2, 3]);
    let actions = node.core.ihave(
        TOPIC,
        account(2),
        &[announcement(operation(1), 2)],
        node.at(0),
    );
    assert!(node.keep(actions).is_empty());
    assert_eq!(
        node.advance(node.at(0) + ROOM_GOSSIP_GRAFT_TIMEOUT),
        vec![RoomGossipAction::Graft {
            topic: TOPIC,
            to: account(2),
            operation: Some(operation(1)),
            round: 2,
        }]
    );
    let actions = node.core.admitted_push(
        TOPIC,
        account(2),
        operation(1),
        2,
        node.at(20) + ROOM_GOSSIP_GRAFT_TIMEOUT,
    );
    assert_eq!(
        pushes(&node.keep(actions)),
        vec![(account(3), operation(1), 3)]
    );
    // The pending retry finds the operation received.
    assert!(grafts(&node.advance(node.at(1_000))).is_empty());
}

#[test]
fn graft_is_answered_only_with_admitted_operations() {
    let mut node = Harness::new(1, &[2, 3]);
    let actions = node
        .core
        .graft(TOPIC, account(2), Some(operation(1)), 0, node.at(0));
    assert!(
        node.keep(actions).is_empty(),
        "an unknown operation is never sent"
    );
    let actions = node.core.ihave(
        TOPIC,
        account(2),
        &[announcement(operation(2), 1)],
        node.at(0),
    );
    node.keep(actions);
    let actions = node
        .core
        .graft(TOPIC, account(3), Some(operation(2)), 1, node.at(1));
    assert!(
        node.keep(actions).is_empty(),
        "an operation only announced is never sent"
    );
    let actions = node.core.broadcast(TOPIC, operation(1), node.at(2));
    node.keep(actions);
    let actions = node
        .core
        .graft(TOPIC, account(3), Some(operation(1)), 0, node.at(3));
    assert_eq!(
        pushes(&node.keep(actions)),
        vec![(account(3), operation(1), 0)]
    );
}

#[test]
fn frames_from_peers_outside_the_topic_are_ignored() {
    let mut node = Harness::new(1, &[2, 3]);
    let actions = node.core.broadcast(TOPIC, operation(1), node.at(0));
    node.keep(actions);
    let stranger = account(9);
    let now = node.at(1);
    assert!(
        node.core
            .graft(TOPIC, stranger, Some(operation(1)), 0, now)
            .is_empty()
    );
    assert!(
        node.core
            .ihave(TOPIC, stranger, &[announcement(operation(2), 0)], now)
            .is_empty()
    );
    assert!(node.core.prune(TOPIC, stranger, now).is_empty());
    assert!(
        node.core
            .admitted_push(TOPIC, stranger, operation(3), 0, now)
            .is_empty()
    );
    assert!(
        node.core
            .duplicate_push(TOPIC, stranger, operation(1), now)
            .is_empty()
    );
    // A neighbour on one topic is a stranger on another.
    let other = RoomScopeId::from_bytes([0x6b; 32]);
    assert!(
        node.core
            .admitted_push(other, account(2), operation(4), 0, now)
            .is_empty()
    );
    assert_eq!(node.core.topic_stats(&other), None);

    let actions = node.core.broadcast(TOPIC, operation(5), node.at(2));
    assert_eq!(
        pushes(&node.keep(actions)),
        vec![(account(2), operation(5), 0), (account(3), operation(5), 0)]
    );
    let stats = node
        .core
        .topic_stats(&TOPIC)
        .expect("the topic has neighbours");
    assert_eq!(stats.neighbours, 2);
    assert_eq!(
        stats.tracked_operations, 2,
        "only the two broadcasts are tracked"
    );
}

#[test]
fn removed_neighbour_gets_no_announcement_queued_before_its_removal() {
    let mut node = Harness::new(1, &[2, 3, 4]);
    let actions = node.core.broadcast(TOPIC, operation(1), node.at(0));
    node.keep(actions);
    let actions = node
        .core
        .duplicate_push(TOPIC, account(3), operation(1), node.at(1));
    assert_eq!(prunes(&node.keep(actions)), vec![account(3)]);
    // Peer 3 is lazy now, so the next broadcast queues an announcement for
    // it...
    let actions = node.core.broadcast(TOPIC, operation(2), node.at(2));
    assert_eq!(pushes(&node.keep(actions)).len(), 2);
    // ...which must stay home once its session is gone.
    let actions = node.core.neighbour_down(TOPIC, account(3), node.at(3));
    assert!(node.keep(actions).is_empty());
    let dispatched = node.advance(node.at(2) + ROOM_GOSSIP_DISPATCH_TIMEOUT);
    assert!(dispatched.is_empty(), "{dispatched:?}");
}

#[test]
fn topic_state_is_dropped_with_its_last_neighbour() {
    let mut node = Harness::new(1, &[2, 3]);
    assert_eq!(node.timers.len(), 1, "the cache eviction timer");
    let stale = node.timers[0].1;
    let actions = node.core.neighbour_down(TOPIC, account(2), node.at(1));
    assert!(actions.is_empty(), "{actions:?}");
    assert_eq!(
        node.core.topic_stats(&TOPIC).map(|stats| stats.neighbours),
        Some(1)
    );
    let actions = node.core.neighbour_down(TOPIC, account(3), node.at(2));
    assert!(actions.is_empty(), "{actions:?}");
    assert_eq!(node.core.topic_stats(&TOPIC), None);

    // Nothing is left to send to: a broadcast and the old timer do nothing.
    assert!(
        node.core
            .broadcast(TOPIC, operation(1), node.at(3))
            .is_empty()
    );
    assert!(node.core.timer_fired(stale, node.at(1_000)).is_empty());

    // A new session starts a fresh state that old timer tokens cannot reach.
    let actions = node.core.neighbour_up(TOPIC, account(2), node.at(1_001));
    assert!(
        matches!(actions.as_slice(), [RoomGossipAction::ScheduleTimer { .. }]),
        "{actions:?}"
    );
    assert_eq!(
        node.core.topic_stats(&TOPIC),
        Some(RoomGossipTopicStats {
            neighbours: 1,
            tracked_operations: 0,
            pending_timers: 1,
        })
    );
    assert!(node.core.timer_fired(stale, node.at(1_002)).is_empty());
    assert_eq!(
        node.core
            .topic_stats(&TOPIC)
            .map(|stats| stats.pending_timers),
        Some(1)
    );
}

#[test]
fn peer_down_removes_the_peer_from_every_topic() {
    let channel = RoomScopeId::from_bytes([0x6b; 32]);
    let now = Instant::now();
    let mut core = RoomGossipCore::new(account(1), 7);
    for (topic, peer) in [
        (TOPIC, 2),
        (TOPIC, 3),
        (channel, 2),
        (channel, 3),
        (channel, 4),
    ] {
        let _ = core.neighbour_up(topic, account(peer), now);
    }
    let _ = core.peer_down(account(2), now);
    assert_eq!(
        pushes(&core.broadcast(TOPIC, operation(1), now)),
        vec![(account(3), operation(1), 0)]
    );
    assert_eq!(
        pushes(&core.broadcast(channel, operation(2), now)),
        vec![(account(3), operation(2), 0), (account(4), operation(2), 0)]
    );
    // A topic's state goes with the last of its peers; the others keep theirs.
    let _ = core.peer_down(account(3), now);
    assert_eq!(core.topic_stats(&TOPIC), None);
    assert_eq!(
        core.topic_stats(&channel).map(|stats| stats.neighbours),
        Some(1)
    );
}

#[test]
fn rounds_are_clamped_to_the_wire_bound() {
    let mut node = Harness::new(1, &[2, 3]);
    let actions = node
        .core
        .admitted_push(TOPIC, account(2), operation(1), u16::MAX, node.at(0));
    let sent = node.keep(actions);
    assert_eq!(
        pushes(&sent),
        vec![(account(3), operation(1), ROOM_GOSSIP_MAX_ROUND)]
    );
    assert_eq!(
        deliveries(&sent),
        vec![(operation(1), account(2), ROOM_GOSSIP_MAX_ROUND)]
    );
    let actions = node.core.ihave(
        TOPIC,
        account(3),
        &[announcement(operation(2), u16::MAX)],
        node.at(1),
    );
    node.keep(actions);
    assert_eq!(
        grafts(&node.advance(node.at(1) + ROOM_GOSSIP_GRAFT_TIMEOUT)),
        vec![(account(3), Some(operation(2)), ROOM_GOSSIP_MAX_ROUND)]
    );
}

#[test]
fn tracked_operations_are_forgotten_after_the_duplicate_window() {
    let mut node = Harness::new(1, &[2]);
    let actions = node.core.broadcast(TOPIC, operation(1), node.at(0));
    node.keep(actions);
    let actions = node.core.ihave(
        TOPIC,
        account(2),
        &[announcement(operation(2), 1)],
        node.at(0),
    );
    node.keep(actions);
    assert_eq!(
        node.core
            .topic_stats(&TOPIC)
            .map(|stats| stats.tracked_operations),
        Some(2)
    );
    node.advance(node.epoch + ROOM_GOSSIP_DUPLICATE_WINDOW + Duration::from_secs(1));
    assert_eq!(
        node.core.topic_stats(&TOPIC),
        Some(RoomGossipTopicStats {
            neighbours: 1,
            tracked_operations: 0,
            pending_timers: 1,
        })
    );
}

#[test]
fn core_can_move_into_a_driver_task() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<RoomGossipCore>();
}

/// Every operation must reach, within this much virtual time, each node linked
/// to its author through links that stay up for the whole window.
const DELIVERY_WINDOW: Duration = Duration::from_secs(3);
/// How often each core's topic state is checked against its bounds.
const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// Timers one topic may have pending: cache eviction, lazy dispatch and a few
/// graft retries.
const MAX_PENDING_TIMERS: usize = 32;
/// The node whose link also forges pushes and announcements; it never leaves.
const FORGER: usize = 0;

/// SplitMix64, the simulator's only randomness.
struct SimRng(u64);

impl SimRng {
    fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.draw() % bound
    }

    fn pick(&mut self, len: usize) -> usize {
        usize::try_from(self.below(len as u64)).expect("an index below a length fits usize")
    }

    fn per_mille(&mut self, rate: u64) -> bool {
        self.below(1_000) < rate
    }
}

#[derive(Clone, Copy)]
struct Scenario {
    nodes: usize,
    /// Links each node opens at the start and on rejoining; the degree is
    /// about twice this.
    links_per_node: usize,
    seed: u64,
    operations: usize,
    warmup_operations: usize,
    operation_interval: Duration,
    churn_interval: Duration,
    forge_interval: Duration,
    /// Share of eager pushes refused (and announced instead) and of prunes
    /// lost.
    drop_per_mille: u64,
}

/// What one run measured; two runs of one scenario agree exactly.
#[derive(Debug, Default, PartialEq, Eq)]
struct Report {
    /// First receipts by push of operations authored after the warm-up.
    deliveries: u64,
    /// Pushes of those operations to nodes that already held them.
    duplicate_pushes: u64,
    /// (operation, node) pairs the delivery property covered.
    required_deliveries: u64,
    max_delivery_latency: Duration,
    max_round: u16,
    dropped_pushes: u64,
    rejected_forgeries: u64,
    forged_grafts: u64,
    leaves: u64,
    rejoins: u64,
    max_tracked_operations: usize,
    max_pending_timers: usize,
}

struct SimNode {
    account: AccountId,
    core: RoomGossipCore,
    online: bool,
    neighbours: BTreeSet<usize>,
    /// Operations this device holds, with the virtual time it got each.
    held: BTreeMap<RoomOperationId, Duration>,
    /// Operations its core was given as admitted.
    fed: BTreeSet<RoomOperationId>,
}

struct Link {
    session: u64,
    latency: Duration,
    /// Last arrival in each direction, from the lower node first, so frames
    /// keep their order as on one stream.
    last_arrival: [Duration; 2],
    span: usize,
}

/// When a link was up.
struct Span {
    a: usize,
    b: usize,
    from: Duration,
    until: Option<Duration>,
}

struct Authored {
    operation: RoomOperationId,
    source: usize,
    at: Duration,
}

enum Event {
    Deliver {
        from: usize,
        to: usize,
        session: u64,
        frame: Frame,
    },
    Timer {
        node: usize,
        timer: RoomGossipTimer,
    },
    Author,
    Periodic(Periodic),
}

#[derive(Clone, Copy)]
enum Periodic {
    Churn,
    Forge,
    Sample,
}

enum Frame {
    Push {
        operation: RoomOperationId,
        round: u16,
    },
    IHave(Vec<RoomGossipAnnouncement>),
    Graft {
        operation: Option<RoomOperationId>,
        round: u16,
    },
    Prune,
}

struct Simulation {
    scenario: Scenario,
    epoch: Instant,
    now: Duration,
    rng: SimRng,
    nodes: Vec<SimNode>,
    accounts: BTreeMap<AccountId, usize>,
    links: BTreeMap<(usize, usize), Link>,
    spans: Vec<Span>,
    queue: BTreeMap<(Duration, u64), Event>,
    next_event: u64,
    next_session: u64,
    next_operation: u32,
    authored: Vec<Authored>,
    authored_index: BTreeMap<RoomOperationId, usize>,
    forged: BTreeSet<RoomOperationId>,
    forged_at: Vec<Duration>,
    report: Report,
}

fn link_key(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

fn run(scenario: Scenario) -> Report {
    let mut simulation = Simulation::new(scenario);
    simulation.build_graph();
    let start = Duration::from_millis(100);
    let mut at = start;
    for _ in 0..scenario.operations {
        simulation.schedule(at, Event::Author);
        at += scenario.operation_interval;
    }
    let end = at + DELIVERY_WINDOW;
    for (interval, periodic) in [
        (scenario.churn_interval, Periodic::Churn),
        (scenario.forge_interval, Periodic::Forge),
        (SAMPLE_INTERVAL, Periodic::Sample),
    ] {
        let mut at = start + interval;
        while at < end {
            simulation.schedule(at, Event::Periodic(periodic));
            at += interval;
        }
    }
    while let Some(((at, _), event)) = simulation.queue.pop_first() {
        if at > end {
            break;
        }
        simulation.now = at;
        simulation.handle(event);
    }
    simulation.check_delivery();
    simulation.teardown();
    simulation.report
}

impl Simulation {
    fn new(scenario: Scenario) -> Self {
        let nodes: Vec<SimNode> = (0..scenario.nodes)
            .map(|index| {
                let id = u32::try_from(index + 1).expect("a simulated Space is small");
                SimNode {
                    account: account(id),
                    core: RoomGossipCore::new(account(id), scenario.seed ^ u64::from(id)),
                    online: true,
                    neighbours: BTreeSet::new(),
                    held: BTreeMap::new(),
                    fed: BTreeSet::new(),
                }
            })
            .collect();
        let accounts = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.account, index))
            .collect();
        Self {
            scenario,
            epoch: Instant::now(),
            now: Duration::ZERO,
            rng: SimRng(scenario.seed),
            nodes,
            accounts,
            links: BTreeMap::new(),
            spans: Vec::new(),
            queue: BTreeMap::new(),
            next_event: 0,
            next_session: 0,
            next_operation: 0,
            authored: Vec::new(),
            authored_index: BTreeMap::new(),
            forged: BTreeSet::new(),
            forged_at: Vec::new(),
            report: Report::default(),
        }
    }

    fn instant(&self) -> Instant {
        self.epoch + self.now
    }

    fn online(&self) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&index| self.nodes[index].online)
            .collect()
    }

    fn schedule(&mut self, at: Duration, event: Event) {
        self.next_event += 1;
        self.queue.insert((at, self.next_event), event);
    }

    fn new_operation(&mut self, forged: bool) -> RoomOperationId {
        self.next_operation += 1;
        operation_id(if forged { 0xf0 } else { 0xa0 }, self.next_operation)
    }

    fn build_graph(&mut self) {
        let count = self.nodes.len();
        for node in 0..count {
            for _ in 0..self.scenario.links_per_node {
                let peer = self.rng.pick(count);
                if peer != node && !self.links.contains_key(&link_key(node, peer)) {
                    self.link(node, peer);
                }
            }
        }
        // Join the components, so every node starts reachable from every other.
        let components = self.components();
        for pair in components.windows(2) {
            self.link(pair[0], pair[1]);
        }
    }

    /// One node of each connected component.
    fn components(&self) -> Vec<usize> {
        let mut seen = BTreeSet::new();
        let mut representatives = Vec::new();
        for start in 0..self.nodes.len() {
            if !seen.insert(start) {
                continue;
            }
            representatives.push(start);
            let mut frontier = vec![start];
            while let Some(node) = frontier.pop() {
                for &peer in &self.nodes[node].neighbours {
                    if seen.insert(peer) {
                        frontier.push(peer);
                    }
                }
            }
        }
        representatives
    }

    fn link(&mut self, a: usize, b: usize) {
        self.next_session += 1;
        let latency = Duration::from_millis(1 + self.rng.below(5));
        let span = self.spans.len();
        self.spans.push(Span {
            a,
            b,
            from: self.now,
            until: None,
        });
        self.links.insert(
            link_key(a, b),
            Link {
                session: self.next_session,
                latency,
                last_arrival: [self.now; 2],
                span,
            },
        );
        self.nodes[a].neighbours.insert(b);
        self.nodes[b].neighbours.insert(a);
        let now = self.instant();
        let (account_a, account_b) = (self.nodes[a].account, self.nodes[b].account);
        let actions = self.nodes[a].core.neighbour_up(TOPIC, account_b, now);
        self.perform(a, actions);
        let actions = self.nodes[b].core.neighbour_up(TOPIC, account_a, now);
        self.perform(b, actions);
    }

    fn unlink(&mut self, a: usize, b: usize) {
        let link = self
            .links
            .remove(&link_key(a, b))
            .expect("unlinking an open link");
        self.spans[link.span].until = Some(self.now);
        self.nodes[a].neighbours.remove(&b);
        self.nodes[b].neighbours.remove(&a);
        let now = self.instant();
        let (account_a, account_b) = (self.nodes[a].account, self.nodes[b].account);
        // `b` loses one session; `a` closes it among all of its own.
        let actions = self.nodes[b].core.neighbour_down(TOPIC, account_a, now);
        self.perform(b, actions);
        let actions = self.nodes[a].core.peer_down(account_b, now);
        self.perform(a, actions);
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Deliver {
                from,
                to,
                session,
                frame,
            } => self.deliver(from, to, session, frame),
            Event::Timer { node, timer } => {
                let now = self.instant();
                let actions = self.nodes[node].core.timer_fired(timer, now);
                self.perform(node, actions);
            }
            Event::Author => self.author(),
            Event::Periodic(Periodic::Churn) => self.churn(),
            Event::Periodic(Periodic::Forge) => self.forge(),
            Event::Periodic(Periodic::Sample) => self.sample(),
        }
    }

    fn author(&mut self) {
        let online = self.online();
        let source = online[self.rng.pick(online.len())];
        let operation = self.new_operation(false);
        self.authored_index.insert(operation, self.authored.len());
        self.authored.push(Authored {
            operation,
            source,
            at: self.now,
        });
        let node = &mut self.nodes[source];
        node.held.insert(operation, self.now);
        node.fed.insert(operation);
        let now = self.instant();
        let actions = self.nodes[source].core.broadcast(TOPIC, operation, now);
        self.perform(source, actions);
    }

    fn deliver(&mut self, from: usize, to: usize, session: u64, frame: Frame) {
        // A frame of a closed session is lost with it.
        if self
            .links
            .get(&link_key(from, to))
            .is_none_or(|link| link.session != session)
        {
            return;
        }
        let now = self.instant();
        let sender = self.nodes[from].account;
        let actions = match frame {
            Frame::Push { operation, round } => {
                if self.forged.contains(&operation) {
                    // Admission refuses a forgery, so no core hears of it.
                    self.report.rejected_forgeries += 1;
                    return;
                }
                let measured = self
                    .authored_index
                    .get(&operation)
                    .is_some_and(|&index| index >= self.scenario.warmup_operations);
                let node = &mut self.nodes[to];
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    node.held.entry(operation)
                {
                    self.report.deliveries += u64::from(measured);
                    entry.insert(self.now);
                    node.fed.insert(operation);
                    node.core
                        .admitted_push(TOPIC, sender, operation, round, now)
                } else {
                    self.report.duplicate_pushes += u64::from(measured);
                    node.core.duplicate_push(TOPIC, sender, operation, now)
                }
            }
            Frame::IHave(announcements) => {
                let node = &mut self.nodes[to];
                // The driver announces to its core only what the device lacks.
                let missing: Vec<RoomGossipAnnouncement> = announcements
                    .into_iter()
                    .filter(|announcement| !node.held.contains_key(&announcement.operation))
                    .collect();
                if missing.is_empty() {
                    return;
                }
                node.core.ihave(TOPIC, sender, &missing, now)
            }
            Frame::Graft { operation, round } => {
                if operation.is_some_and(|operation| self.forged.contains(&operation)) {
                    self.report.forged_grafts += 1;
                }
                self.nodes[to]
                    .core
                    .graft(TOPIC, sender, operation, round, now)
            }
            Frame::Prune => self.nodes[to].core.prune(TOPIC, sender, now),
        };
        self.perform(to, actions);
    }

    fn perform(&mut self, node: usize, actions: Vec<RoomGossipAction>) {
        for action in actions {
            match action {
                RoomGossipAction::Push {
                    topic,
                    to,
                    operation,
                    round,
                } => {
                    let to = self.addressee(node, topic, to);
                    assert!(
                        self.nodes[node].fed.contains(&operation),
                        "node {node} pushed {operation:?}, which it was never given as admitted"
                    );
                    if self.rng.per_mille(self.scenario.drop_per_mille) {
                        // The driver replaces a push its queue refused with
                        // an announcement.
                        self.report.dropped_pushes += 1;
                        self.send(node, to, Frame::IHave(vec![announcement(operation, round)]));
                    } else {
                        self.send(node, to, Frame::Push { operation, round });
                    }
                }
                RoomGossipAction::IHave {
                    topic,
                    to,
                    announcements,
                } => {
                    let to = self.addressee(node, topic, to);
                    self.send(node, to, Frame::IHave(announcements));
                }
                RoomGossipAction::Graft {
                    topic,
                    to,
                    operation,
                    round,
                } => {
                    let to = self.addressee(node, topic, to);
                    self.send(node, to, Frame::Graft { operation, round });
                }
                RoomGossipAction::Prune { topic, to } => {
                    let to = self.addressee(node, topic, to);
                    // A lost prune costs one more duplicate, which repeats it.
                    if !self.rng.per_mille(self.scenario.drop_per_mille) {
                        self.send(node, to, Frame::Prune);
                    }
                }
                RoomGossipAction::ScheduleTimer { at, timer } => {
                    let at = at.duration_since(self.epoch).max(self.now);
                    self.schedule(at, Event::Timer { node, timer });
                }
                RoomGossipAction::Delivered {
                    topic,
                    operation,
                    from,
                    round,
                } => {
                    assert_eq!(topic, TOPIC);
                    assert!(self.nodes[node].held.contains_key(&operation));
                    assert!(self.nodes[node].neighbours.contains(&self.accounts[&from]));
                    self.report.max_round = self.report.max_round.max(round);
                }
            }
        }
    }

    /// Resolves a send's addressee, which must still be a neighbour.
    fn addressee(&self, node: usize, topic: RoomScopeId, to: AccountId) -> usize {
        assert_eq!(topic, TOPIC);
        let to = self.accounts[&to];
        assert!(
            self.nodes[node].neighbours.contains(&to),
            "node {node} sent to node {to} after removing it"
        );
        to
    }

    fn send(&mut self, from: usize, to: usize, frame: Frame) {
        let now = self.now;
        let link = self
            .links
            .get_mut(&link_key(from, to))
            .expect("neighbours share an open link");
        let direction = usize::from(from > to);
        let arrival = (now + link.latency).max(link.last_arrival[direction]);
        link.last_arrival[direction] = arrival;
        let session = link.session;
        self.schedule(
            arrival,
            Event::Deliver {
                from,
                to,
                session,
                frame,
            },
        );
    }

    fn churn(&mut self) {
        let offline: Vec<usize> = (0..self.nodes.len())
            .filter(|&index| !self.nodes[index].online)
            .collect();
        // At most about a twentieth of the Space is away; below that, leaving
        // and rejoining are even.
        let rejoin = !offline.is_empty()
            && (offline.len() * 20 >= self.nodes.len() || self.rng.per_mille(500));
        if rejoin {
            let node = offline[self.rng.pick(offline.len())];
            self.rejoin(node);
        } else {
            let leavers: Vec<usize> = self
                .online()
                .into_iter()
                .filter(|&index| index != FORGER)
                .collect();
            let node = leavers[self.rng.pick(leavers.len())];
            self.leave(node);
        }
    }

    fn leave(&mut self, node: usize) {
        self.report.leaves += 1;
        self.nodes[node].online = false;
        let peers: Vec<usize> = self.nodes[node].neighbours.iter().copied().collect();
        for peer in peers {
            self.unlink(node, peer);
        }
        assert_eq!(
            self.nodes[node].core.topic_stats(&TOPIC),
            None,
            "a node without sessions keeps no topic state"
        );
    }

    fn rejoin(&mut self, node: usize) {
        self.report.rejoins += 1;
        self.nodes[node].online = true;
        let online = self.online();
        for _ in 0..self.scenario.links_per_node {
            let peer = online[self.rng.pick(online.len())];
            if peer != node && !self.nodes[node].neighbours.contains(&peer) {
                self.link(node, peer);
            }
        }
    }

    /// The forger's link pushes an operation nobody may admit and announces
    /// another, bypassing its core.
    fn forge(&mut self) {
        let pushed = self.new_operation(true);
        let announced = self.new_operation(true);
        self.forged.extend([pushed, announced]);
        self.forged_at.extend([self.now, self.now]);
        let peers: Vec<usize> = self.nodes[FORGER].neighbours.iter().copied().collect();
        for peer in peers {
            self.send(
                FORGER,
                peer,
                Frame::Push {
                    operation: pushed,
                    round: 0,
                },
            );
            self.send(FORGER, peer, Frame::IHave(vec![announcement(announced, 0)]));
        }
    }

    fn sample(&mut self) {
        // A core tracks an operation for its window after being given it, and
        // is given one at most a message-cache retention after it appeared.
        let horizon = self
            .now
            .saturating_sub(ROOM_GOSSIP_DUPLICATE_WINDOW + Duration::from_secs(35));
        let recent = self
            .authored
            .iter()
            .filter(|authored| authored.at >= horizon)
            .count()
            + self.forged_at.iter().filter(|&&at| at >= horizon).count();
        for (index, node) in self.nodes.iter().enumerate() {
            let Some(stats) = node.core.topic_stats(&TOPIC) else {
                assert!(
                    node.neighbours.is_empty(),
                    "node {index} dropped a topic that still has neighbours"
                );
                continue;
            };
            assert_eq!(stats.neighbours, node.neighbours.len(), "node {index}");
            assert!(
                stats.tracked_operations <= recent,
                "node {index} tracks {} operations, {recent} are recent",
                stats.tracked_operations
            );
            assert!(
                stats.pending_timers <= MAX_PENDING_TIMERS,
                "node {index} has {} timers pending",
                stats.pending_timers
            );
            self.report.max_tracked_operations = self
                .report
                .max_tracked_operations
                .max(stats.tracked_operations);
            self.report.max_pending_timers =
                self.report.max_pending_timers.max(stats.pending_timers);
        }
    }

    /// Every operation reached each node linked to its author, through links
    /// up for the whole window, within the window.
    fn check_delivery(&mut self) {
        for authored in &self.authored {
            let deadline = authored.at + DELIVERY_WINDOW;
            let mut adjacency: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for span in &self.spans {
                if span.from < authored.at && span.until.is_none_or(|until| until > deadline) {
                    adjacency.entry(span.a).or_default().push(span.b);
                    adjacency.entry(span.b).or_default().push(span.a);
                }
            }
            let mut reached = BTreeSet::from([authored.source]);
            let mut frontier = vec![authored.source];
            while let Some(node) = frontier.pop() {
                for &peer in adjacency.get(&node).into_iter().flatten() {
                    if reached.insert(peer) {
                        frontier.push(peer);
                    }
                }
            }
            for node in reached {
                let latency = self.nodes[node]
                    .held
                    .get(&authored.operation)
                    .map(|&at| at - authored.at);
                assert!(
                    latency.is_some_and(|latency| latency <= DELIVERY_WINDOW),
                    "{:?} from node {} at {:?} reached node {node} after {latency:?}",
                    authored.operation,
                    authored.source,
                    authored.at
                );
                self.report.required_deliveries += 1;
                self.report.max_delivery_latency = self
                    .report
                    .max_delivery_latency
                    .max(latency.unwrap_or_default());
            }
        }
    }

    /// Closes every link; no core may keep topic state afterwards.
    fn teardown(&mut self) {
        let links: Vec<(usize, usize)> = self.links.keys().copied().collect();
        for (a, b) in links {
            self.unlink(a, b);
        }
        for node in &self.nodes {
            assert_eq!(
                node.core.topic_stats(&TOPIC),
                None,
                "every topic state goes with its last neighbour"
            );
        }
    }
}

fn assert_gossip_properties(report: &Report) {
    println!("{report:?}");
    assert!(report.required_deliveries > 0);
    assert!(report.max_delivery_latency <= DELIVERY_WINDOW);
    assert!(report.max_round >= 1, "operations travelled several hops");
    assert!(report.deliveries > 0);
    assert!(
        report.duplicate_pushes * 5 <= report.deliveries,
        "more than 0.2 duplicate pushes per delivery: {report:?}"
    );
    assert!(report.dropped_pushes > 0, "pushes were refused");
    assert!(
        report.rejected_forgeries > 0 && report.forged_grafts > 0,
        "forgeries were tried"
    );
    assert!(
        report.leaves > 0 && report.rejoins > 0,
        "nodes left and rejoined"
    );
    assert!(report.max_tracked_operations > 0);
    assert!(report.max_pending_timers <= MAX_PENDING_TIMERS);
}

#[test]
fn fifty_member_space_converges_under_drops_churn_and_forgeries() {
    let scenario = Scenario {
        nodes: 50,
        links_per_node: 5,
        seed: 0x5eed_0050,
        operations: 120,
        warmup_operations: 5,
        operation_interval: Duration::from_secs(2),
        churn_interval: Duration::from_secs(6),
        forge_interval: Duration::from_secs(30),
        drop_per_mille: 20,
    };
    let report = run(scenario);
    assert_gossip_properties(&report);
    assert_eq!(run(scenario), report, "one seed replays one run");
    assert_gossip_properties(&run(Scenario {
        seed: 0x5eed_0051,
        ..scenario
    }));
}

#[test]
fn five_hundred_member_space_converges_under_drops_churn_and_forgeries() {
    assert_gossip_properties(&run(Scenario {
        nodes: 500,
        links_per_node: 5,
        seed: 0x5eed_0500,
        operations: 30,
        warmup_operations: 5,
        operation_interval: Duration::from_millis(150),
        churn_interval: Duration::from_millis(300),
        forge_interval: Duration::from_secs(1),
        drop_per_mille: 20,
    }));
}

/// M6: announcements are unsigned, so a neighbour announcing ids nobody holds
/// fills only its own share of what a topic tracks as announced. Another
/// neighbour's announcement after the flood is still taken, and grafted.
#[test]
fn a_flood_of_announcements_fills_only_its_announcer_s_share() {
    let mut node = Harness::new(1, &[2, 3]);
    let flood: Vec<RoomGossipAnnouncement> = (0..4_096)
        .map(|index| announcement(operation_id(0xf1, index), 1))
        .collect();
    let actions = node.core.ihave(TOPIC, account(2), &flood, node.at(0));
    node.keep(actions);
    let honest = operation(7);
    let actions = node
        .core
        .ihave(TOPIC, account(3), &[announcement(honest, 1)], node.at(1));
    node.keep(actions);
    let produced = node.advance(node.at(1) + ROOM_GOSSIP_GRAFT_TIMEOUT);
    assert!(
        grafts(&produced)
            .iter()
            .any(|(to, operation, _)| *to == account(3) && *operation == Some(honest)),
        "the honest announcement is taken and grafted"
    );
    let flooded = grafts(&produced)
        .iter()
        .filter(|(to, _, _)| *to == account(2))
        .count();
    assert!(
        flooded <= 2_048,
        "the flooding neighbour holds at most half: {flooded}"
    );
}
