// Outside tests the scale lab builds this module for its session event
// counters, and the bot swarm's build (`swarm-hooks`) for the phase timers.
#![cfg_attr(not(test), allow(dead_code))]

//! Phase timers for ADR 0055 plan slice B1a (baseline measurement and
//! profile) and the bot swarm's CPU-by-path report: a process-wide registry
//! of per-phase call counts, total elapsed nanoseconds and the slowest
//! single call's elapsed nanoseconds, used by
//! [`super::b1_measurement_tests`] to show where `admit_batch`
//! (`super::admission`) and the reads (`super::authoring`) actually spend
//! their time, ahead of S28's "stop refolding" redesign, and read by the
//! bot swarm's bloat report (`crate::swarm_hooks::cpu_paths`) for the hot
//! paths of a running device: admission, decryption, gossip, pull and
//! history serving and receiving, attachment serving and fetching,
//! presence and the account sync loop.
//!
//! This whole module is compiled only under `#[cfg(test)]`, for the scale
//! lab's build, whose runs read its session event counters, and for the
//! `swarm-hooks` build (see `scoped_room/mod.rs`'s own `mod metrics;`) --
//! and every call site that records a phase into it is itself wrapped in
//! `#[cfg(any(test, feature = "swarm-hooks"))]` (two lines: a
//! `Timer::start` binding, dropped at the end of its own tight scope), so a
//! shipped build carries zero cost -- no atomics, no [`Instant::now`], not
//! even this module's own code exists in that build -- and no unused-import
//! warning either, since the call sites name this module by path.
//!
//! A phase measures elapsed time, which is time on a CPU for the
//! synchronous sections most sites bracket. A few sites span an `.await`
//! (`GossipForward`, `AccountSyncPass`), and their doc says so. Phases may
//! nest (`AdmitBatch` holds most admission phases, `HistoryReceive` the
//! admission of its page), so their totals overlap and never add up to the
//! process's CPU time.
//!
//! # Every B1 test must run alone
//!
//! The registry below is genuinely global: one set of atomics for the whole
//! test binary process, shared by every account and every store in it. Rust's
//! default test harness runs `#[test]`/`#[tokio::test]` functions
//! concurrently on a thread pool, so a B1 test sharing a process with any
//! other test that also exercises `admit_batch` or a read would have its
//! [`snapshot`] polluted by that other test's timings, and two B1 tests
//! running at once would corrupt each other's per-round [`reset`].
//! Both B1 tests are already `#[ignore]`, so an ordinary `cargo test` run
//! never touches this registry at all; the coordinator runs each one alone,
//! one process invocation per test:
//!
//! ```text
//! cargo test --release -p hub-app --lib -- --ignored --exact <full test path>
//! ```
//!
//! `--exact` selects exactly one test; running the whole `--ignored` set in
//! one process would let two B1 tests interleave on the harness's own thread
//! pool and corrupt each other's snapshots.
//!
//! # What a snapshot actually bounds
//!
//! Every instrumentation site is exactly two lines -- a `Timer::start`
//! binding placed immediately before the call it measures -- so the timer's
//! `Drop` fires wherever that binding's own lexical scope naturally ends.
//! Most sites are already tight (the timer *is* the whole function, or the
//! last statement before a `?`-propagated return); a site where an
//! unrelated, non-trivial call would otherwise share the same scope
//! (`admission.rs`'s commit step, followed by the publishes in the same
//! `if` block, or its candidate pooling and checks, followed by the rest of
//! `admit_batch`) drops the guard explicitly with
//! `drop(_timer)` right after what it measures, rather than letting it fall
//! out at the block's end. A couple of sites let a few adjacent,
//! genuinely cheap statements (a `BTreeMap` insert, a handful of lookups
//! against an already-built state) share the timer's tail; see each call
//! site's own comment for exactly what it brackets.
//!
//! # Writer-queue backlog watch
//!
//! ADR 0055 plan slice M11g's B1 delivery measurement also needs to know how
//! far behind the sessions' writer queues fall: [`observe_writer_backlog`],
//! called by `super::sync` whenever a queue takes a frame or its writer task
//! writes one, records the largest backlog and the longest stretch any queue
//! held more than its soft budget. It records nothing until a test calls
//! [`watch_writer_backlogs`], and is as process-wide as the phase timers.

use std::{
    collections::{BTreeMap, btree_map},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// One phase of the admission/read path B1a measures. See this module's own
/// doc and the instrumentation call sites in `admission.rs`/`authoring.rs`
/// for exactly what each one brackets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The store read plus decode in `authoring::fetch_scope_operations`:
    /// every authoring or read call that reads a scope's whole history.
    FetchScopeOperations,
    /// The per-operation historical signature check in `admit_batch`
    /// (`hub_room::verify_scoped_support_signature`).
    VerifySignature,
    /// The immediately durable commit at the end of `admit_batch`, a join
    /// acceptance's (`hub_store::Store::commit_room_scoped_admission`).
    AdmissionCommitDurable,
    /// The commit at the end of `admit_batch` that defers durability to the
    /// relayed flusher, a pulled or pushed batch's
    /// (`hub_store::Store::commit_room_scoped_relayed_admission`).
    AdmissionCommitDeferred,
    /// `admit_batch` pooling its candidates: the pending buffer and what it
    /// was handed.
    GatherCandidates,
    /// `admit_batch`'s per-candidate room and integrity checks and its
    /// durable duplicate read.
    CandidateChecks,
    /// `admit_batch` resolving one author's accepted authority, once per
    /// author per batch: since ADR 0055 plan slice P3 mostly a stamp read and
    /// an authority-cache hit (`super::authority_cache`).
    ResolveAuthority,
    /// `admit_batch` choosing the channel objects its commit stores.
    SelectObjects,
    /// `admit_batch` publishing what it admitted: the live admission and the
    /// state invalidations.
    PublishAdmission,
    /// `admit_batch` buffering what is still pending.
    SettlePending,
    /// The whole `admit_batch` call, start to finish -- the umbrella every
    /// `admit_batch` phase is a sub-interval of.
    AdmitBatch,
    /// `admit_batch`'s step 4: the content index judging and storing its
    /// writer-lane candidates (`super::index::IndexBatch::judge` and
    /// `store`), the derive queue and late-unread steps below included.
    IndexContent,
    /// `admit_batch`'s fallout: the first chunk the index applies in the
    /// admission's own transaction (`super::index::IndexBatch::finish`), and
    /// the drain after the commit when that left any.
    IndexFallout,
    /// The content index deciding whether stored content goes to the
    /// decrypt worker, and queueing it (`super::index::IndexBatch`'s
    /// `derive`), wherever an index batch runs.
    DeriveQueue,
    /// The content index's late-unread check of a stored create (design
    /// section 3.7, M8), wherever an index batch runs.
    LateUnread,
    /// `admit_batch`'s objectless bookkeeping (ADR 0055 plan slice S46g,
    /// `super::objects`): the publications stored without their objects,
    /// and those whose objects arrive now.
    Objectless,
    /// `admit_batch` writing the governance tables' rows of what it stores
    /// (ADR 0055 plan slice S46m, `super::governance::rows`).
    GovernanceRows,
    /// The room's gossip driver taking one admission off the live broadcast
    /// and handing its forwards to the sessions' writer queues
    /// (`super::gossip`): elapsed time across the driver's own `.await`s
    /// (its peer refresh), which seldom wait.
    GossipForward,
    /// One transaction of the decrypt worker (`super::derived`), under the
    /// room lock, its commit included.
    DecryptChunk,
    /// A session taking one gossip push into its room's duplicate table
    /// (`super::gossip::SessionGossip::triage`), or the room's gossip driver
    /// handling one control event a session sent (`super::gossip`'s
    /// `handle`); the admission of what the push brought is `AdmitBatch`.
    GossipReceive,
    /// A session serving one topic pull window or one `WantOps` answer
    /// (`super::sync`'s `serve_topic_pull` and `serve_want_ops`).
    PullServe,
    /// A session sorting one pull answer before its admission
    /// (`super::gossip::SessionGossip::unknown_operations`).
    PullReceive,
    /// A session serving one ranged history page (`super::sync`'s
    /// `serve_history_pull`).
    HistoryServe,
    /// A session validating and admitting one ranged history page it
    /// received (`super::sync`'s `drive_ranged_history_store`), the page's
    /// admission included.
    HistoryReceive,
    /// Granting one attachment permit (`super::attachment_permit`) and the
    /// store work of admitting one attachment GET (`crate::content_serve`).
    AttachmentServe,
    /// Resolving one attachment fetch's reference, before and after its
    /// guard (`crate::scoped_attachment_fetch`).
    AttachmentFetch,
    /// Taking one presence answer or push from a session, and one presence
    /// tick of a room (`super::space_presence`).
    Presence,
    /// An account sync pass's local catalog work: its background plan and
    /// a deferred pass's catalog adoption (`crate::account_sync`).
    AccountSync,
    /// One whole account sync pass with a sibling device
    /// (`crate::account_sync`), its network round trips included: elapsed
    /// time across `.await`s, not time on a CPU.
    AccountSyncPass,
    /// A room's gossip driver firing the core's due timers, its deferred
    /// grafts and its nudge (`super::gossip`'s `fire_timers`): the gossip
    /// heartbeat.
    GossipTimers,
    /// The session runtime's reconcile pass visiting the rooms its
    /// priorities name (`super::session_runtime`'s `visit_rooms`).
    SessionReconcile,
    /// The delivery retry scheduler picking the routes due
    /// (`crate::delivery_retry_runtime`'s `due`).
    DeliveryRetry,
    /// A presence tick counting its Space's members
    /// (`super::space_presence`'s `tick`): a walk over every member, which
    /// the bloat report measures against the member count.
    PresenceMemberWalk,
    /// Loading a Space's governance from the store on first use
    /// (`super::governance`'s `load`).
    SpaceLoad,
}

/// Kept in sync with [`Phase`]'s own variant count; a mismatch here is a
/// compile error at [`COUNTERS`]'s definition (array length vs
/// [`Phase::ALL`]'s length), never a silent truncation.
const PHASE_COUNT: usize = 34;

impl Phase {
    /// Every phase, in the fixed order [`snapshot`] reports them.
    const ALL: [Phase; PHASE_COUNT] = [
        Phase::FetchScopeOperations,
        Phase::VerifySignature,
        Phase::AdmissionCommitDurable,
        Phase::AdmissionCommitDeferred,
        Phase::GatherCandidates,
        Phase::CandidateChecks,
        Phase::ResolveAuthority,
        Phase::SelectObjects,
        Phase::PublishAdmission,
        Phase::SettlePending,
        Phase::AdmitBatch,
        Phase::IndexContent,
        Phase::IndexFallout,
        Phase::DeriveQueue,
        Phase::LateUnread,
        Phase::Objectless,
        Phase::GovernanceRows,
        Phase::GossipForward,
        Phase::DecryptChunk,
        Phase::GossipReceive,
        Phase::PullServe,
        Phase::PullReceive,
        Phase::HistoryServe,
        Phase::HistoryReceive,
        Phase::AttachmentServe,
        Phase::AttachmentFetch,
        Phase::Presence,
        Phase::AccountSync,
        Phase::AccountSyncPass,
        Phase::GossipTimers,
        Phase::SessionReconcile,
        Phase::DeliveryRetry,
        Phase::PresenceMemberWalk,
        Phase::SpaceLoad,
    ];

    const fn index(self) -> usize {
        match self {
            Phase::FetchScopeOperations => 0,
            Phase::VerifySignature => 1,
            Phase::AdmissionCommitDurable => 2,
            Phase::AdmissionCommitDeferred => 3,
            Phase::GatherCandidates => 4,
            Phase::CandidateChecks => 5,
            Phase::ResolveAuthority => 6,
            Phase::SelectObjects => 7,
            Phase::PublishAdmission => 8,
            Phase::SettlePending => 9,
            Phase::AdmitBatch => 10,
            Phase::IndexContent => 11,
            Phase::IndexFallout => 12,
            Phase::DeriveQueue => 13,
            Phase::LateUnread => 14,
            Phase::Objectless => 15,
            Phase::GovernanceRows => 16,
            Phase::GossipForward => 17,
            Phase::DecryptChunk => 18,
            Phase::GossipReceive => 19,
            Phase::PullServe => 20,
            Phase::PullReceive => 21,
            Phase::HistoryServe => 22,
            Phase::HistoryReceive => 23,
            Phase::AttachmentServe => 24,
            Phase::AttachmentFetch => 25,
            Phase::Presence => 26,
            Phase::AccountSync => 27,
            Phase::AccountSyncPass => 28,
            Phase::GossipTimers => 29,
            Phase::SessionReconcile => 30,
            Phase::DeliveryRetry => 31,
            Phase::PresenceMemberWalk => 32,
            Phase::SpaceLoad => 33,
        }
    }

    /// A short, stable, lowercase identifier for this phase -- used as the
    /// JSON key and the human summary label in `b1_measurement_tests`, never
    /// [`std::fmt::Debug`]'s own derived spelling, so a report's shape does
    /// not shift if this enum's variant names ever change.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Phase::FetchScopeOperations => "fetch_scope_operations",
            Phase::VerifySignature => "verify_signature",
            Phase::AdmissionCommitDurable => "admission_commit_durable",
            Phase::AdmissionCommitDeferred => "admission_commit_deferred",
            Phase::GatherCandidates => "gather_candidates",
            Phase::CandidateChecks => "candidate_checks",
            Phase::ResolveAuthority => "resolve_authority",
            Phase::SelectObjects => "select_objects",
            Phase::PublishAdmission => "publish_admission",
            Phase::SettlePending => "settle_pending",
            Phase::AdmitBatch => "admit_batch",
            Phase::IndexContent => "index_content",
            Phase::IndexFallout => "index_fallout",
            Phase::DeriveQueue => "derive_queue",
            Phase::LateUnread => "late_unread",
            Phase::Objectless => "objectless",
            Phase::GovernanceRows => "governance_rows",
            Phase::GossipForward => "gossip_forward",
            Phase::DecryptChunk => "decrypt_chunk",
            Phase::GossipReceive => "gossip_receive",
            Phase::PullServe => "pull_serve",
            Phase::PullReceive => "pull_receive",
            Phase::HistoryServe => "history_serve",
            Phase::HistoryReceive => "history_receive",
            Phase::AttachmentServe => "attachment_serve",
            Phase::AttachmentFetch => "attachment_fetch",
            Phase::Presence => "presence",
            Phase::AccountSync => "account_sync",
            Phase::AccountSyncPass => "account_sync_pass",
            Phase::GossipTimers => "gossip_timers",
            Phase::SessionReconcile => "session_reconcile",
            Phase::DeliveryRetry => "delivery_retry",
            Phase::PresenceMemberWalk => "presence_member_walk",
            Phase::SpaceLoad => "space_load",
        }
    }
}

/// One phase's accumulated counters: call count, total elapsed nanoseconds
/// across every [`Timer`] that recorded this phase since the last [`reset`],
/// and the single slowest call's elapsed nanoseconds. Nanoseconds saturate at
/// [`u64::MAX`] rather than wrapping (see [`Timer::drop`]); a real process
/// would need to run for roughly 584 years to reach that ceiling, so this is
/// purely a defensive bound, never expected to matter.
#[derive(Default)]
struct Counter {
    calls: AtomicU64,
    total_nanos: AtomicU64,
    max_nanos: AtomicU64,
}

impl Counter {
    fn record(&self, elapsed_nanos: u64) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.total_nanos.fetch_add(elapsed_nanos, Ordering::Relaxed);
        self.max_nanos.fetch_max(elapsed_nanos, Ordering::Relaxed);
    }

    fn reset(&self) {
        self.calls.store(0, Ordering::Relaxed);
        self.total_nanos.store(0, Ordering::Relaxed);
        self.max_nanos.store(0, Ordering::Relaxed);
    }

    fn snapshot(&self) -> PhaseSnapshot {
        PhaseSnapshot {
            calls: self.calls.load(Ordering::Relaxed),
            total_nanos: self.total_nanos.load(Ordering::Relaxed),
            max_nanos: self.max_nanos.load(Ordering::Relaxed),
        }
    }
}

/// [`Counter`]'s own state, read out as plain numbers for a report. Each
/// field mirrors that struct's own doc.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PhaseSnapshot {
    pub(crate) calls: u64,
    pub(crate) total_nanos: u64,
    pub(crate) max_nanos: u64,
}

impl PhaseSnapshot {
    /// `total_nanos / calls`, or `0.0` for a phase nothing recorded this
    /// round -- never a division-by-zero `NaN`, so a report can print this
    /// unconditionally.
    pub(super) fn mean_nanos(self) -> f64 {
        if self.calls == 0 {
            0.0
        } else {
            self.total_nanos as f64 / self.calls as f64
        }
    }
}

/// The process-wide registry itself, indexed by [`Phase::index`]. See this
/// module's own top doc for why every B1 test must run alone against it.
static COUNTERS: [Counter; PHASE_COUNT] = [const {
    Counter {
        calls: AtomicU64::new(0),
        total_nanos: AtomicU64::new(0),
        max_nanos: AtomicU64::new(0),
    }
}; PHASE_COUNT];

/// An RAII guard that records its own lifetime against `phase` when dropped
/// -- including on an early `?`-return or a panic unwind out of its own
/// scope, so a candidate that bails out mid-batch never silently loses that
/// call's timing. Construct with [`Timer::start`]; every instrumentation
/// call site binds the result to a named, underscore-prefixed variable
/// (`let _timer = ...`), never `let _ = ...`: the latter is a *different*
/// pattern -- a wildcard, not a binding -- that drops the guard immediately
/// at that statement and records approximately zero elapsed time, silently
/// discarding the measurement. `#[must_use]` catches exactly that mistake
/// (and a bare `Timer::start(phase);` statement, which drops just as
/// immediately) with a compiler warning; a real, named binding is "used" by
/// being held until its own scope ends, so it never triggers the lint.
#[must_use = "Timer only records on Drop: bind it with a name (`let _timer = ...`), \
              never `let _ = ...` or a bare statement, or it records ~0ns"]
pub(crate) struct Timer {
    phase: Phase,
    started_at: Instant,
}

impl Timer {
    pub(crate) fn start(phase: Phase) -> Timer {
        Timer {
            phase,
            started_at: Instant::now(),
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        let elapsed_nanos = u64::try_from(self.started_at.elapsed().as_nanos()).unwrap_or(u64::MAX);
        COUNTERS[self.phase.index()].record(elapsed_nanos);
    }
}

/// Every phase's current counters, keyed by [`Phase::name`], in
/// [`Phase::ALL`]'s fixed order. Call after a round (optionally right after
/// [`reset`], to see exactly that round's cost) or at the end of a whole run
/// (to see the run's cumulative cost).
pub(crate) fn snapshot() -> [(&'static str, PhaseSnapshot); PHASE_COUNT] {
    let mut out = [("", PhaseSnapshot::default()); PHASE_COUNT];
    for phase in Phase::ALL {
        out[phase.index()] = (phase.name(), COUNTERS[phase.index()].snapshot());
    }
    out
}

/// Zeroes every phase's counters. Call between rounds so each round's own
/// [`snapshot`] reports only that round's cost, never a running total across
/// every round so far.
pub(super) fn reset() {
    for counter in &COUNTERS {
        counter.reset();
    }
    reset_session_events();
}

// ---------------------------------------------------------------------
// Writer-queue backlog watch (ADR 0055 plan slice M11g).
// ---------------------------------------------------------------------

/// Whether [`observe_writer_backlog`] records anything: off until a B1 test
/// calls [`watch_writer_backlogs`], so every other test pays one relaxed
/// load per enqueue and write.
static BACKLOG_WATCH_ON: AtomicBool = AtomicBool::new(false);

/// What the writer-queue watch has seen since [`watch_writer_backlogs`].
static BACKLOG_WATCH: Mutex<BacklogWatch> = Mutex::new(BacklogWatch {
    over_since: BTreeMap::new(),
    max_backlog_bytes: 0,
    max_over_soft: Duration::ZERO,
    queues_over_soft: 0,
});

struct BacklogWatch {
    /// Since when each queue above its soft budget has been, by queue key.
    over_since: BTreeMap<usize, Instant>,
    max_backlog_bytes: usize,
    /// The longest a queue stayed above its soft budget, of the stretches
    /// that ended.
    max_over_soft: Duration,
    /// How many times a queue went above its soft budget.
    queues_over_soft: u64,
}

/// The session writer queues' backlog as [`observe_writer_backlog`] saw it
/// since [`watch_writer_backlogs`]: the most bytes any one queue held
/// waiting for its writer task, every class counted; the longest any queue
/// held more than its soft budget -- a stretch still running counts up to
/// the moment of the snapshot; and how many times a queue went above it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct WriterBacklogSnapshot {
    pub(super) max_backlog_bytes: usize,
    pub(super) max_over_soft: Duration,
    pub(super) queues_over_soft: u64,
}

fn backlog_watch() -> std::sync::MutexGuard<'static, BacklogWatch> {
    BACKLOG_WATCH
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Starts the writer-queue watch afresh, forgetting everything it saw.
pub(super) fn watch_writer_backlogs() {
    let mut watch = backlog_watch();
    watch.over_since.clear();
    watch.max_backlog_bytes = 0;
    watch.max_over_soft = Duration::ZERO;
    watch.queues_over_soft = 0;
    BACKLOG_WATCH_ON.store(true, Ordering::Relaxed);
}

/// Records one writer queue's backlog, called by `super::sync` whenever a
/// queue takes a frame or its writer task writes one: `queue` tells queues
/// apart while they live, `backlog_bytes` is what waits in every class,
/// and `over_soft` whether the class the soft budget bounds holds more than
/// it. A queue whose writer task failed while it held more keeps its
/// stretch open until another queue reuses its key.
pub(super) fn observe_writer_backlog(queue: usize, backlog_bytes: usize, over_soft: bool) {
    if !BACKLOG_WATCH_ON.load(Ordering::Relaxed) {
        return;
    }
    let now = Instant::now();
    let mut guard = backlog_watch();
    let watch = &mut *guard;
    watch.max_backlog_bytes = watch.max_backlog_bytes.max(backlog_bytes);
    if over_soft {
        if let btree_map::Entry::Vacant(entry) = watch.over_since.entry(queue) {
            entry.insert(now);
            watch.queues_over_soft += 1;
        }
    } else if let Some(since) = watch.over_since.remove(&queue) {
        watch.max_over_soft = watch
            .max_over_soft
            .max(now.saturating_duration_since(since));
    }
}

/// What the writer-queue watch has seen so far.
pub(super) fn writer_backlog_snapshot() -> WriterBacklogSnapshot {
    let now = Instant::now();
    let watch = backlog_watch();
    let running = watch
        .over_since
        .values()
        .map(|since| now.saturating_duration_since(*since))
        .max()
        .unwrap_or_default();
    WriterBacklogSnapshot {
        max_backlog_bytes: watch.max_backlog_bytes,
        max_over_soft: watch.max_over_soft.max(running),
        queues_over_soft: watch.queues_over_soft,
    }
}

// ---------------------------------------------------------------------
// Session dials, ends and writer-queue sheds (SYNC-ROBUST SR-A2).
// ---------------------------------------------------------------------

/// One thing a session runtime (`super::session_runtime`), a session writer
/// queue (`super::writer`) or a room's gossip driver (`super::gossip`) did
/// that G2 reports, so a run shows why sessions were dialed and ended and
/// what the live path shed. Counted process-wide, always, like the phase
/// timers; [`reset`] zeroes them too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionEvent {
    /// An outbound attempt started: a reconcile pass's dial, a targeted one
    /// or a redemption.
    Dialed,
    /// An ordinary attempt ended without a session.
    DialFailed,
    /// A reconcile pass left a dial for later: the node's dial budget had no
    /// token or no free concurrent dial.
    DialDeferred,
    /// A session the peer closed cleanly (`DONE`).
    EndedByPeer,
    /// A session the peer refused `BUSY`.
    EndedBusy,
    /// A session the peer closed `UNAUTHORIZED`.
    EndedUnauthorized,
    /// A session closed for a protocol violation, by either side.
    EndedProtocol,
    /// A session whose link, stream or task failed: the transport, a peer
    /// the writer took for dead, or this device.
    EndedTransport,
    /// A session this device closed to rotate its neighbours.
    StoppedRotation,
    /// A session this device closed to settle a double dial.
    StoppedDoubleDial,
    /// A session this device closed by policy: a removal, block, hidden
    /// Space, revoked device or unproductive sibling.
    StoppedPolicy,
    /// A push the writer dropped past its deadline, announced instead.
    LiveExpired,
    /// A push refused to a congested peer, announced instead.
    LiveCongested,
    /// An ephemeral frame shed past its class's budget.
    EphemeralDropped,
    /// A control frame that did not coalesce, dropped past its class's cap.
    ControlDropped,
    /// A reply refused past the reply classes' memory cap.
    ReplyRefused,
    /// A gossip frame a session could not hand its room's busy driver.
    GossipEventDropped,
    /// A leaf's deferred graft sent once due (plan slice PB-C).
    GossipGraftDeferredSent,
    /// A leaf's deferred graft dropped, the oldest past the cap.
    GossipGraftDeferredDropped,
    /// A device that was no leaf becoming one, having lagged.
    GossipLeafEntered,
    PresenceColdGreeting,
    PresenceWarmGreeting,
    PresenceRejectFreshness,
    PresenceRejectSupersession,
    PresenceRejectAuthority,
    PresenceRejectMembership,
}

/// Kept in sync with [`SessionEvent`]'s variant count, as [`PHASE_COUNT`] is.
const SESSION_EVENT_COUNT: usize = 26;

impl SessionEvent {
    /// Every event, in the fixed order [`SessionEventsSnapshot`] prints them.
    const ALL: [SessionEvent; SESSION_EVENT_COUNT] = [
        SessionEvent::Dialed,
        SessionEvent::DialFailed,
        SessionEvent::DialDeferred,
        SessionEvent::EndedByPeer,
        SessionEvent::EndedBusy,
        SessionEvent::EndedUnauthorized,
        SessionEvent::EndedProtocol,
        SessionEvent::EndedTransport,
        SessionEvent::StoppedRotation,
        SessionEvent::StoppedDoubleDial,
        SessionEvent::StoppedPolicy,
        SessionEvent::LiveExpired,
        SessionEvent::LiveCongested,
        SessionEvent::EphemeralDropped,
        SessionEvent::ControlDropped,
        SessionEvent::ReplyRefused,
        SessionEvent::GossipEventDropped,
        SessionEvent::GossipGraftDeferredSent,
        SessionEvent::GossipGraftDeferredDropped,
        SessionEvent::GossipLeafEntered,
        SessionEvent::PresenceColdGreeting,
        SessionEvent::PresenceWarmGreeting,
        SessionEvent::PresenceRejectFreshness,
        SessionEvent::PresenceRejectSupersession,
        SessionEvent::PresenceRejectAuthority,
        SessionEvent::PresenceRejectMembership,
    ];

    const fn index(self) -> usize {
        match self {
            SessionEvent::Dialed => 0,
            SessionEvent::DialFailed => 1,
            SessionEvent::DialDeferred => 2,
            SessionEvent::EndedByPeer => 3,
            SessionEvent::EndedBusy => 4,
            SessionEvent::EndedUnauthorized => 5,
            SessionEvent::EndedProtocol => 6,
            SessionEvent::EndedTransport => 7,
            SessionEvent::StoppedRotation => 8,
            SessionEvent::StoppedDoubleDial => 9,
            SessionEvent::StoppedPolicy => 10,
            SessionEvent::LiveExpired => 11,
            SessionEvent::LiveCongested => 12,
            SessionEvent::EphemeralDropped => 13,
            SessionEvent::ControlDropped => 14,
            SessionEvent::ReplyRefused => 15,
            SessionEvent::GossipEventDropped => 16,
            SessionEvent::GossipGraftDeferredSent => 17,
            SessionEvent::GossipGraftDeferredDropped => 18,
            SessionEvent::GossipLeafEntered => 19,
            SessionEvent::PresenceColdGreeting => 20,
            SessionEvent::PresenceWarmGreeting => 21,
            SessionEvent::PresenceRejectFreshness => 22,
            SessionEvent::PresenceRejectSupersession => 23,
            SessionEvent::PresenceRejectAuthority => 24,
            SessionEvent::PresenceRejectMembership => 25,
        }
    }

    /// A short, stable identifier, as [`Phase::name`] is.
    const fn name(self) -> &'static str {
        match self {
            SessionEvent::Dialed => "dialed",
            SessionEvent::DialFailed => "dial_failed",
            SessionEvent::DialDeferred => "dial_deferred",
            SessionEvent::EndedByPeer => "ended_by_peer",
            SessionEvent::EndedBusy => "ended_busy",
            SessionEvent::EndedUnauthorized => "ended_unauthorized",
            SessionEvent::EndedProtocol => "ended_protocol",
            SessionEvent::EndedTransport => "ended_transport",
            SessionEvent::StoppedRotation => "stopped_rotation",
            SessionEvent::StoppedDoubleDial => "stopped_double_dial",
            SessionEvent::StoppedPolicy => "stopped_policy",
            SessionEvent::LiveExpired => "live_expired",
            SessionEvent::LiveCongested => "live_congested",
            SessionEvent::EphemeralDropped => "ephemeral_dropped",
            SessionEvent::ControlDropped => "control_dropped",
            SessionEvent::ReplyRefused => "reply_refused",
            SessionEvent::GossipEventDropped => "gossip_event_dropped",
            SessionEvent::GossipGraftDeferredSent => "gossip_graft_deferred_sent",
            SessionEvent::GossipGraftDeferredDropped => "gossip_graft_deferred_dropped",
            SessionEvent::GossipLeafEntered => "gossip_leaf_entered",
            SessionEvent::PresenceColdGreeting => "presence_cold_greeting",
            SessionEvent::PresenceWarmGreeting => "presence_warm_greeting",
            SessionEvent::PresenceRejectFreshness => "presence_reject_freshness",
            SessionEvent::PresenceRejectSupersession => "presence_reject_supersession",
            SessionEvent::PresenceRejectAuthority => "presence_reject_authority",
            SessionEvent::PresenceRejectMembership => "presence_reject_membership",
        }
    }
}

/// The session event counters, indexed by [`SessionEvent::index`].
static SESSION_EVENTS: [AtomicU64; SESSION_EVENT_COUNT] =
    [const { AtomicU64::new(0) }; SESSION_EVENT_COUNT];

/// Counts one `event`.
pub(super) fn record_session_event(event: SessionEvent) {
    SESSION_EVENTS[event.index()].fetch_add(1, Ordering::Relaxed);
}

fn reset_session_events() {
    for counter in &SESSION_EVENTS {
        counter.store(0, Ordering::Relaxed);
    }
}

/// Every session event's count at one moment; prints as `name=count` pairs.
#[derive(Clone, Copy, Debug)]
pub(super) struct SessionEventsSnapshot([u64; SESSION_EVENT_COUNT]);

impl std::fmt::Display for SessionEventsSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (position, event) in SessionEvent::ALL.into_iter().enumerate() {
            if position > 0 {
                formatter.write_str(" ")?;
            }
            write!(formatter, "{}={}", event.name(), self.0[event.index()])?;
        }
        Ok(())
    }
}

/// The session event counts so far.
pub(super) fn session_events() -> SessionEventsSnapshot {
    let mut counts = [0; SESSION_EVENT_COUNT];
    for event in SessionEvent::ALL {
        counts[event.index()] = SESSION_EVENTS[event.index()].load(Ordering::Relaxed);
    }
    SessionEventsSnapshot(counts)
}

/// One session event's count so far, for G2's samples (plan slice PB-C).
pub(super) fn session_event(event: SessionEvent) -> u64 {
    SESSION_EVENTS[event.index()].load(Ordering::Relaxed)
}

/// B1: event and audit work are distinct; overlap is counted in each phase,
/// never subtracted from a union. Atomic aggregates do not affect scheduling.
#[cfg(any(test, feature = "scale-lab"))]
static RECONCILE_EVENT_ROOMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(any(test, feature = "scale-lab"))]
static RECONCILE_AUDIT_ROOMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(any(test, feature = "scale-lab"))]
pub(super) fn record_reconcile_work(event: usize, audit: usize) {
    use std::sync::atomic::Ordering;
    RECONCILE_EVENT_ROOMS.fetch_add(event as u64, Ordering::Relaxed);
    RECONCILE_AUDIT_ROOMS.fetch_add(audit as u64, Ordering::Relaxed);
}
