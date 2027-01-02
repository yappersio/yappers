//! PB-A (Phase B item 1): each room's admission queue, which keeps the
//! admission of what a room's sessions receive off the async workers, and
//! admits what they hand it together.
//!
//! A session hands its peer's batch to [`admit_queued`], which queues it in
//! its room's queue and waits for the outcome. While anything waits, one
//! drainer task runs for the room: it takes what waits within
//! [`MAX_GROUP_OPERATIONS`] operations and [`MAX_GROUP_BYTES`] -- live
//! pushes first, oldest first, and then what was pulled, oldest first, which
//! live pushes pass over at most [`MAX_PASSED_OVER`] times -- admits it as
//! one group -- one pass and one commit, in [`AdmitMode::Woken`]
//! (`super::ScopedRoomUseCases::admit_group`) -- hands each submitter the
//! group's outcome, and goes on with what queued meanwhile. A group of live
//! pushes from two sources or more, or from one while another pushed to the
//! room within the last [`GROUP_COMMIT_WINDOW`], waits until that window
//! after its oldest push came, or until it is full, so a burst -- one
//! message relayed by many peers, a busy channel -- is one commit, not one
//! per push: every relayed commit writes its pages to the file. A lone
//! source's pushes wait for nothing: its session awaits each outcome before
//! it reads on, so a window would only slow it. A group of what was pulled
//! waits for nothing; a pull's page is one submission already. Authored
//! operations and a join's acceptance never come here: they commit at once,
//! waiting for the disk. A room's queue holds at most
//! [`MAX_QUEUED_SUBMISSIONS`] submissions, waiting or admitted, and one more
//! waits for room; a room with nothing queued keeps no queue.
//!
//! The drainer is an async task. Each group's admission runs on tokio's
//! blocking pool as a blocking task of its own, which the drainer awaits:
//! it admits that one group and ends, so no blocking task ever waits for
//! the async side -- a submission, a session -- and none outlives the
//! admission it runs. Under a paused test clock, tokio does not advance the
//! clock on its own while a group's admission runs, and does again the
//! moment it ended.
//!
//! A group that fails admits each of its submissions alone once more, so
//! only one that fails alone fails its session. An admission that panics
//! fails the submitters of its group, each as a panicked session task
//! would, and the drainer goes on with what waits.
//!
//! A group that leaves the room's pending buffer judged only in part, or
//! after a governance move, arms the room's trailing sweep
//! ([`arm_trailing_sweep`]): one task, at most one per room, that sleeps
//! until the next sweep is due and then queues an empty submission, which
//! the room's next group judges whole, so what only a sweep releases is
//! released with no further traffic. No session takes that sweep's outcome,
//! so what it leaves missing goes to the room's repairs
//! (`super::super::repair::Repairs::want_unclaimed`).
//!
//! Known and left for later (the PB-A review): an operation that makes
//! admission fail, relayed again and again, fails every group it joins
//! before it fails alone (m5); a group of more than one submission clones
//! them for that retry (m6); a candidate throttled by its own peer's budget
//! leaves a co-grouped candidate naming it pending on nothing named (m8);
//! and every newly admitted operation is stamped for the tests' harness, not
//! only a message (m9).

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    room_scope::RoomScopeIdBody,
};
use tokio::{
    sync::{Notify, OwnedSemaphorePermit, Semaphore, oneshot},
    time::Instant,
};

use super::{
    AdmissionSubmission, AdmitMode, GroupAdmission, ScopedAdmissionPendingReason, ScopedArrival,
};
use crate::{
    HubApp,
    scoped_room::{ScopedRoomError, registry},
};

/// How many submissions one room's queue holds, waiting or in the group
/// being admitted. A session hands its room one batch at a time and awaits
/// its outcome before it reads on, so this is a backstop: a submitter that
/// finds the queue full waits for room, and nothing is dropped.
pub(super) const MAX_QUEUED_SUBMISSIONS: usize = 64;

/// The most operations one group takes past its first submission, which it
/// always takes: the pending buffer's own bound, so one group never leaves
/// more waiting than the buffer holds.
const MAX_GROUP_OPERATIONS: usize = registry::MAX_PENDING_IMPORT_OPERATIONS;

/// The most bytes one group takes past its first submission: its channel
/// objects' ciphertext, and [`OPERATION_BYTES`] for each operation.
const MAX_GROUP_BYTES: usize = 4 * 1024 * 1024;

/// What one operation counts toward [`MAX_GROUP_BYTES`].
const OPERATION_BYTES: usize = 2 * 1024;

/// PB-A (review m7): how many groups of live pushes a pulled submission --
/// a pull's answer, a repair's -- waits behind at most before a group takes
/// it, oldest first, whatever else waits.
const MAX_PASSED_OVER: u8 = 2;

/// How long a group of live pushes from more than one source waits for more
/// after its oldest push came, and how recently another source must have
/// pushed for one source's group to wait (see the module doc): a few relay
/// hops' spread, short against the relayed flusher's second.
pub(super) const GROUP_COMMIT_WINDOW: Duration = Duration::from_millis(50);

/// PB-A (review m3): the most references one sweep no session consumed
/// hands the room's repairs to want by id.
const MAX_UNCLAIMED_REFERENCES: usize = registry::MAX_PENDING_IMPORT_OPERATIONS;

/// Why [`admit_queued`] returned no outcome.
#[derive(Debug)]
pub(crate) enum QueuedAdmissionError {
    /// The submission's admission failed, admitted alone.
    Admission(ScopedRoomError),
    /// The submission's admission ended without an outcome: it panicked,
    /// or the runtime is shutting down.
    WorkerGone,
}

/// What a drainer hands one submitter.
type Reply = Result<Arc<GroupAdmission>, ScopedRoomError>;

/// One submission in its room's queue, with where its outcome goes and its
/// place in the queue's bound.
struct Queued {
    submission: AdmissionSubmission,
    reply: oneshot::Sender<Reply>,
    permit: OwnedSemaphorePermit,
    /// PB-A (review m7): how many groups of live pushes passed it over.
    passed_over: u8,
    /// When it was queued.
    queued_at: Instant,
}

impl Queued {
    /// Whether it is a live push, which goes before what was pulled.
    fn pushed(&self) -> bool {
        matches!(self.submission.arrival, ScopedArrival::Pushed { .. })
    }
}

#[derive(Default)]
struct QueueState {
    waiting: VecDeque<Queued>,
    /// A drainer runs for the room.
    draining: bool,
}

/// One room's queue.
struct RoomQueue {
    state: Mutex<QueueState>,
    permits: Arc<Semaphore>,
    /// Woken as a submission is queued, for a drainer waiting out a group's
    /// window ([`window_end`]).
    arrived: Notify,
}

impl RoomQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(QueueState::default()),
            permits: Arc::new(Semaphore::new(MAX_QUEUED_SUBMISSIONS)),
            arrived: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The last two sources that pushed to a room, the latest first, each with
/// when it last pushed: enough to tell whether a source other than the one
/// a group's pushes came from pushed within [`GROUP_COMMIT_WINDOW`].
#[derive(Clone, Copy, Default)]
struct RecentPushes([Option<(AccountId, Instant)>; 2]);

impl RecentPushes {
    /// Notes a push from `from` at `at`.
    fn note(&mut self, from: AccountId, at: Instant) {
        if self.0[0].is_none_or(|(latest, _)| latest != from) {
            self.0[1] = self.0[0];
        }
        self.0[0] = Some((from, at));
    }

    /// Whether any source pushed within the window before `now`.
    fn any_within(&self, now: Instant) -> bool {
        self.0[0].is_some_and(|(_, at)| at + GROUP_COMMIT_WINDOW > now)
    }

    /// Whether a source other than `from` pushed within the window before
    /// `now`.
    fn other_within(&self, from: AccountId, now: Instant) -> bool {
        self.0
            .iter()
            .flatten()
            .any(|&(source, at)| source != from && at + GROUP_COMMIT_WINDOW > now)
    }
}

/// Every room's admission queue (see the module doc), one per room while
/// anything is queued in it. Its lock is held for one lookup, never across
/// an admission; a room's queue lock is taken after it, never before.
#[derive(Default)]
pub(crate) struct AdmissionQueues {
    rooms: Mutex<BTreeMap<RoomId, Arc<RoomQueue>>>,
    /// Who pushed to each room within [`GROUP_COMMIT_WINDOW`], kept apart
    /// from the queues, which a room loses whenever nothing waits in it. Its
    /// lock is held for one lookup or note, and no other lock is taken while
    /// it is held.
    recent: Mutex<BTreeMap<RoomId, RecentPushes>>,
    #[cfg(test)]
    knobs: QueueTestKnobs,
}

impl AdmissionQueues {
    /// `room_id`'s queue, created now when it has none.
    fn room(&self, room_id: RoomId) -> Arc<RoomQueue> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            rooms
                .entry(room_id)
                .or_insert_with(|| Arc::new(RoomQueue::new())),
        )
    }

    /// Notes a push from `from` to `room_id` now, and forgets every room no
    /// source pushed to within [`GROUP_COMMIT_WINDOW`].
    fn note_push(&self, room_id: RoomId, from: AccountId) {
        let now = Instant::now();
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|_, pushes| pushes.any_within(now));
        recent.entry(room_id).or_default().note(from, now);
    }

    /// Who pushed to `room_id` lately.
    fn recent_pushes(&self, room_id: RoomId) -> RecentPushes {
        let recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        recent.get(&room_id).copied().unwrap_or_default()
    }

    /// Forgets `room_id`'s queue once nothing is queued in it and no drainer
    /// runs for it -- `queue`, the one its drainer ran for, never another the
    /// room was given meanwhile. A submitter still holding `queue` queues
    /// there all the same and starts its drainer, and the room's lock keeps
    /// one admission at a time.
    fn forget_idle(&self, room_id: RoomId, queue: &Arc<RoomQueue>) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(current) = rooms.get(&room_id) else {
            return;
        };
        if !Arc::ptr_eq(current, queue) {
            return;
        }
        let idle = {
            let state = queue.state();
            !state.draining && state.waiting.is_empty()
        };
        if idle {
            rooms.remove(&room_id);
        }
    }
}

/// Admits `submission`, one batch a session of `room_id` received, in the
/// room's next group (see the module doc), returning the group's outcome,
/// which its other submitters share. Waits while the room's queue is full.
/// Dropped while it waits, its submission is admitted all the same.
pub(crate) async fn admit_queued(
    app: &Arc<HubApp>,
    room_id: RoomId,
    submission: AdmissionSubmission,
) -> Result<Arc<GroupAdmission>, QueuedAdmissionError> {
    let queues = app.scoped_room_runtime.admission_queues();
    let queue = queues.room(room_id);
    let permit = Arc::clone(&queue.permits)
        .acquire_owned()
        .await
        .map_err(|_| QueuedAdmissionError::WorkerGone)?;
    let (reply, outcome) = oneshot::channel();
    if let ScopedArrival::Pushed { from, .. } = &submission.arrival {
        queues.note_push(room_id, *from);
    }
    let start = {
        let mut state = queue.state();
        #[cfg(test)]
        queues.knobs.queued.send_modify(|queued| *queued += 1);
        state.waiting.push_back(Queued {
            submission,
            reply,
            permit,
            passed_over: 0,
            queued_at: Instant::now(),
        });
        let start = !state.draining;
        state.draining = true;
        start
    };
    queue.arrived.notify_one();
    if start {
        tokio::spawn(drain(Arc::downgrade(app), room_id, queue));
    }
    match outcome.await {
        Ok(Ok(group)) => Ok(group),
        Ok(Err(error)) => Err(QueuedAdmissionError::Admission(error)),
        Err(_) => Err(QueuedAdmissionError::WorkerGone),
    }
}

/// `room_id`'s drainer, an async task (see the module doc): admits `queue`'s
/// groups, each on the blocking pool, until nothing waits. It holds the app
/// only while it reads the queues or admits one group, so it never keeps a
/// closed app alive: once the app is gone it stops before the next group,
/// failing what still waits (its [`DrainGuard`]).
async fn drain(app: Weak<HubApp>, room_id: RoomId, queue: Arc<RoomQueue>) {
    let mut guard = DrainGuard {
        app: app.clone(),
        room_id,
        queue: &queue,
        finished: false,
    };
    loop {
        #[cfg(test)]
        {
            let Some(held) = app
                .upgrade()
                .map(|app| app.scoped_room_runtime.admission_queues().knobs.held())
            else {
                return;
            };
            QueueTestKnobs::pass_hold(held).await;
        }
        // A group of live pushes waits out its window, unless it fills first.
        loop {
            let end = {
                let Some(app) = app.upgrade() else {
                    return;
                };
                let recent = app
                    .scoped_room_runtime
                    .admission_queues()
                    .recent_pushes(room_id);
                window_end(&queue.state().waiting, &recent)
            };
            let Some(end) = end else {
                break;
            };
            tokio::select! {
                () = tokio::time::sleep_until(end) => break,
                () = queue.arrived.notified() => {}
            }
        }
        let Some(app) = app.upgrade() else {
            return;
        };
        let group = {
            let mut state = queue.state();
            let group = take_group(&mut state.waiting);
            if group.is_empty() {
                state.draining = false;
                break;
            }
            #[cfg(test)]
            app.scoped_room_runtime
                .admission_queues()
                .knobs
                .queued
                .send_modify(|queued| *queued = queued.saturating_sub(group.len()));
            group
        };
        admit(&app, room_id, group).await;
    }
    guard.finished = true;
}

/// Takes the next group from `waiting` (review m7): the live pushes waiting,
/// oldest first, while the group stays within [`MAX_GROUP_OPERATIONS`]
/// operations and [`MAX_GROUP_BYTES`], every pulled submission they pass
/// over counting it; or, with none waiting, or once the oldest submission
/// was passed over [`MAX_PASSED_OVER`] times, what waits oldest first. Its
/// first submission is always taken.
fn take_group(waiting: &mut VecDeque<Queued>) -> Vec<Queued> {
    let overdue = waiting
        .front()
        .is_some_and(|oldest| oldest.passed_over >= MAX_PASSED_OVER);
    let pushes_first = !overdue && waiting.iter().any(Queued::pushed);
    let mut group = Vec::new();
    let mut operations = 0;
    let mut bytes = 0;
    let mut full = false;
    let mut left = VecDeque::with_capacity(waiting.len());
    for mut queued in waiting.drain(..) {
        if !full && (!pushes_first || queued.pushed()) {
            let next_operations = queued.submission.operations.len();
            let next_bytes = submission_bytes(&queued.submission);
            let fits = operations + next_operations <= MAX_GROUP_OPERATIONS
                && bytes + next_bytes <= MAX_GROUP_BYTES;
            if group.is_empty() || fits {
                operations += next_operations;
                bytes += next_bytes;
                group.push(queued);
                continue;
            }
            full = true;
        }
        if pushes_first && !queued.pushed() {
            queued.passed_over = queued.passed_over.saturating_add(1);
        }
        left.push_back(queued);
    }
    *waiting = left;
    group
}

/// Until when the next group waits for more submissions (see the module
/// doc): [`GROUP_COMMIT_WINDOW`] after the oldest live push waiting came,
/// while that is still ahead; `None` -- take it now -- when no live push
/// waits, when the pushes waiting all came from one source and no other
/// source pushed to the room within the window (`recent`), when the oldest
/// submission waited past [`MAX_PASSED_OVER`] groups, or when the queue or
/// the pushes waiting would fill a group.
fn window_end(waiting: &VecDeque<Queued>, recent: &RecentPushes) -> Option<Instant> {
    if waiting.len() >= MAX_QUEUED_SUBMISSIONS
        || waiting
            .front()
            .is_some_and(|oldest| oldest.passed_over >= MAX_PASSED_OVER)
    {
        return None;
    }
    let mut oldest = None;
    let mut several = false;
    let mut operations = 0;
    let mut bytes = 0;
    for queued in waiting {
        let ScopedArrival::Pushed { from, .. } = &queued.submission.arrival else {
            continue;
        };
        let (_, source) = *oldest.get_or_insert((queued.queued_at, *from));
        several |= *from != source;
        operations += queued.submission.operations.len();
        bytes += submission_bytes(&queued.submission);
    }
    if operations >= MAX_GROUP_OPERATIONS || bytes >= MAX_GROUP_BYTES {
        return None;
    }
    let (oldest, source) = oldest?;
    let now = Instant::now();
    if !several && !recent.other_within(source, now) {
        return None;
    }
    let end = oldest + GROUP_COMMIT_WINDOW;
    (end > now).then_some(end)
}

/// What `submission` counts toward [`MAX_GROUP_BYTES`].
fn submission_bytes(submission: &AdmissionSubmission) -> usize {
    let objects: usize = submission
        .objects
        .iter()
        .map(|object| object.ciphertext.len())
        .sum();
    objects.saturating_add(OPERATION_BYTES.saturating_mul(submission.operations.len()))
}

/// Admits `group` as one and hands each submitter the outcome. Should the
/// group fail, each submission is admitted alone once more, and only one
/// that fails alone fails: an input that makes admission fail rather than
/// judge it ends only its own session. An admission that panics hands its
/// submitters nothing, which each learns at once.
async fn admit(app: &Arc<HubApp>, room_id: RoomId, group: Vec<Queued>) {
    let mut submissions = Vec::with_capacity(group.len());
    let mut replies = Vec::with_capacity(group.len());
    for queued in group {
        let Queued {
            submission,
            reply,
            permit,
            ..
        } = queued;
        submissions.push(submission);
        replies.push((reply, permit));
    }
    // Kept for the rare retry, only while there is anyone to tell apart.
    let alone = (submissions.len() > 1).then(|| submissions.clone());
    let error = match admit_off_workers(app, room_id, submissions).await {
        Some(Ok(admission)) => {
            let admission = Arc::new(admission);
            for (reply, _permit) in replies {
                let _ = reply.send(Ok(Arc::clone(&admission)));
            }
            return;
        }
        Some(Err(error)) => error,
        None => return,
    };
    let Some(alone) = alone else {
        if let Some((reply, _permit)) = replies.pop() {
            let _ = reply.send(Err(error));
        }
        return;
    };
    tracing::debug!(
        room = ?room_id,
        ?error,
        submissions = alone.len(),
        "scoped admission: a group failed; admitting each of its submissions alone"
    );
    for (submission, (reply, _permit)) in alone.into_iter().zip(replies) {
        if let Some(outcome) = admit_off_workers(app, room_id, vec![submission]).await {
            let _ = reply.send(outcome.map(Arc::new));
        }
    }
}

/// One admission of `submissions` of `room_id` as one group, run on tokio's
/// blocking pool as a blocking task of its own that ends with it (see the
/// module doc); `None` when it panicked.
async fn admit_off_workers(
    app: &Arc<HubApp>,
    room_id: RoomId,
    submissions: Vec<AdmissionSubmission>,
) -> Option<Result<GroupAdmission, ScopedRoomError>> {
    let app = Arc::clone(app);
    let admission = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        {
            let knobs = &app.scoped_room_runtime.admission_queues().knobs;
            knobs.panic_if_asked();
            knobs.note_group(submissions.len());
        }
        let admitted = app
            .scoped_rooms()
            .admit_group(room_id, submissions, AdmitMode::Woken);
        #[cfg(feature = "scale-lab")]
        if let Ok(group) = &admitted {
            app.scoped_room_runtime.lab_note_pending(&group.report);
        }
        admitted
    });
    admission.await.ok()
}

/// PB-A (review M2, m3): arms `room_id`'s trailing sweep, unless one is armed
/// already or the room's pending buffer is empty: a task on the current
/// tokio runtime -- none outside one -- that sleeps until the room's next
/// sweep is due (at once when an admission asked for one), then queues an
/// empty submission ([`admit_queued`]), which the room's next group judges
/// whole, and hands what that leaves missing to the room's repairs. It
/// never polls: it sleeps only until a deadline, again only when an
/// admission judged the whole buffer meanwhile, and ends once the buffer is
/// empty, the sweep ran, or the app or the runtime is gone, holding the app
/// only while it admits.
/// Judges `room_id`'s whole pending buffer now, on the current runtime: the
/// wake-up a settled permission fence owes held content.
pub(in crate::scoped_room) fn arm_pending_sweep_now(app: &Arc<HubApp>, room_id: RoomId) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    app.scoped_room_runtime.request_pending_sweep(room_id);
    let app = Arc::downgrade(app);
    handle.spawn(async move {
        if let Some(app) = app.upgrade() {
            sweep_unclaimed(&app, room_id).await;
        }
    });
}

pub(in crate::scoped_room) fn arm_trailing_sweep(app: &Arc<HubApp>, room_id: RoomId) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if !app.scoped_room_runtime.arm_trailing_sweep(room_id) {
        return;
    }
    let app = Arc::downgrade(app);
    handle.spawn(async move {
        loop {
            let step = match app.upgrade() {
                Some(app) => app
                    .scoped_room_runtime
                    .trailing_sweep(room_id, tokio::time::Instant::now()),
                None => return,
            };
            match step {
                registry::TrailingSweep::Done => return,
                registry::TrailingSweep::Wait(due) => tokio::time::sleep_until(due).await,
                registry::TrailingSweep::Run => {
                    if let Some(app) = app.upgrade() {
                        sweep_unclaimed(&app, room_id).await;
                    }
                    return;
                }
            }
        }
    });
}

/// PB-A (review M2, m3): one admission of `room_id`'s whole pending buffer
/// with no session behind it -- a trailing sweep's -- whose lane gaps and
/// missing references, which no session asks for, go to the room's repairs,
/// asking any of its sessions.
async fn sweep_unclaimed(app: &Arc<HubApp>, room_id: RoomId) {
    let runtime = &app.scoped_room_runtime;
    runtime.request_pending_sweep(room_id);
    // One pass can admit an entry a later entry waited on, leaving the
    // later one held on what just arrived; keep sweeping while it moves.
    let mut group = None;
    for _ in 0..8 {
        let before = runtime.pending_ids(room_id);
        let current = match admit_queued(
            app,
            room_id,
            AdmissionSubmission {
                operations: Vec::new(),
                objects: Vec::new(),
                arrival: ScopedArrival::Pulled { origin: None },
            },
        )
        .await
        {
            Ok(group) => group,
            Err(error) => {
                tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped admission: a trailing sweep of the pending buffer failed; the room's                      next admission sweeps it"
                );
                return;
            }
        };
        let after = runtime.pending_ids(room_id);
        let moved = !current.report.newly_admitted.is_empty();
        group = Some(current);
        if after.is_empty() || !moved || after == before {
            break;
        }
    }
    let Some(group) = group else {
        return;
    };
    let held = &group.pending_ids;
    let gaps: Vec<super::ScopedLaneGap> = group
        .report
        .lane_gaps
        .iter()
        .filter(|gap| !held.contains(&gap.operation_id))
        .copied()
        .collect();
    let ranged: Vec<RoomOperationId> = gaps.iter().map(|gap| gap.operation_id).collect();
    let mut references: BTreeMap<RoomOperationId, RoomScopeIdBody> = BTreeMap::new();
    for pending in &group.report.pending {
        let ScopedAdmissionPendingReason::MissingReference { missing } = &pending.reason else {
            continue;
        };
        for (scope, operation_id) in missing {
            if references.len() < MAX_UNCLAIMED_REFERENCES
                && !held.contains(operation_id)
                && !ranged.contains(operation_id)
            {
                references.insert(*operation_id, *scope);
            }
        }
    }
    let references: Vec<(RoomScopeIdBody, RoomOperationId)> = references
        .into_iter()
        .map(|(operation_id, scope)| (scope, operation_id))
        .collect();
    // RH: a chain held nothing of in a channel still backfilling waits for
    // its seed rather than a repair from its start; a failed check repairs.
    let book = runtime.history_backfill();
    let gaps: Vec<super::ScopedLaneGap> = gaps
        .into_iter()
        .filter(|gap| {
            !book
                .holds_cold(
                    app,
                    room_id,
                    &gap.scope,
                    gap.device_id,
                    gap.device_generation,
                )
                .unwrap_or(false)
        })
        .collect();
    if let Err(error) = runtime
        .repairs()
        .want_unclaimed(app.store(), room_id, &gaps, &references)
    {
        tracing::debug!(
            room = ?room_id,
            ?error,
            "scoped admission: what a trailing sweep left missing was not handed to repair"
        );
    }
}

/// Ends a drainer's run: should the drainer end before its queue emptied --
/// it panicked, or its runtime is shutting down -- fails what waits in its
/// queue, each submitter learning it at once, and lets the next submission
/// start another; either way, forgets the room's queue once idle, while the
/// app still lives.
struct DrainGuard<'a> {
    app: Weak<HubApp>,
    room_id: RoomId,
    queue: &'a Arc<RoomQueue>,
    /// The drainer found its queue empty and stopped draining.
    finished: bool,
}

impl Drop for DrainGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            let failed = {
                let mut state = self.queue.state();
                state.draining = false;
                std::mem::take(&mut state.waiting)
            };
            #[cfg(test)]
            if let Some(app) = self.app.upgrade() {
                app.scoped_room_runtime
                    .admission_queues()
                    .knobs
                    .queued
                    .send_modify(|queued| *queued = queued.saturating_sub(failed.len()));
            }
            drop(failed);
        }
        if let Some(app) = self.app.upgrade() {
            app.scoped_room_runtime
                .admission_queues()
                .forget_idle(self.room_id, self.queue);
        }
    }
}

/// Test-only knobs of the admission queues.
#[cfg(test)]
#[derive(Default)]
struct QueueTestKnobs {
    /// While set, every drainer waits before it takes its next group.
    hold: tokio::sync::watch::Sender<bool>,
    /// How many submissions wait in every queue, not taken yet.
    queued: tokio::sync::watch::Sender<usize>,
    /// How many submissions each admission a drainer ran had, oldest first,
    /// a trailing sweep's empty one counted.
    groups: Mutex<Vec<usize>>,
    /// An admission handed any of these fails.
    poisoned: Mutex<std::collections::BTreeSet<hub_core::ids::RoomOperationId>>,
    /// The next group's admission panics instead.
    panic_next: std::sync::atomic::AtomicBool,
    /// How many of the next admissions meet permission work that waits.
    local_waits: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
impl QueueTestKnobs {
    /// The hold, for [`Self::pass_hold`], which awaits it without the app.
    fn held(&self) -> tokio::sync::watch::Receiver<bool> {
        self.hold.subscribe()
    }

    /// Waits, never blocking the runtime, while the drainers are held.
    async fn pass_hold(mut held: tokio::sync::watch::Receiver<bool>) {
        let _released = held.wait_for(|held| !*held).await.is_ok();
    }

    fn note_group(&self, submissions: usize) {
        self.groups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(submissions);
    }

    fn panic_if_asked(&self) {
        if self
            .panic_next
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            panic!("PB-A test knob: the group's admission panics");
        }
    }
}

#[cfg(test)]
impl AdmissionQueues {
    /// Holds every drainer before it takes its next group while `held`.
    pub(in crate::scoped_room) fn hold(&self, held: bool) {
        self.knobs.hold.send_replace(held);
    }

    /// Waits until at least `count` submissions wait in the queues, not
    /// taken yet.
    pub(super) async fn wait_queued(&self, count: usize) {
        let mut queued = self.knobs.queued.subscribe();
        let reached = queued.wait_for(|queued| *queued >= count).await.is_ok();
        assert!(reached, "the queues' count ends only with the app");
    }

    /// How many submissions wait in the queues, not taken yet.
    pub(super) fn queued(&self) -> usize {
        *self.knobs.queued.borrow()
    }

    /// How many submissions each admission a drainer ran had, oldest first,
    /// a trailing sweep's empty one counted.
    pub(super) fn groups(&self) -> Vec<usize> {
        self.knobs
            .groups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Makes every admission handed `operation_id` fail.
    pub(super) fn poison(&self, operation_id: hub_core::ids::RoomOperationId) {
        self.knobs
            .poisoned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(operation_id);
    }

    /// Whether an admission handed `operation_ids` fails ([`Self::poison`]).
    pub(super) fn poisoned<'a>(
        &self,
        operation_ids: impl IntoIterator<Item = &'a hub_core::ids::RoomOperationId>,
    ) -> bool {
        let poisoned = self
            .knobs
            .poisoned
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        !poisoned.is_empty()
            && operation_ids
                .into_iter()
                .any(|operation_id| poisoned.contains(operation_id))
    }

    /// Makes the next `count` admissions fail as one that reads a channel
    /// whose permission work waits does.
    pub(in crate::scoped_room) fn wait_next(&self, count: usize) {
        self.knobs
            .local_waits
            .store(count, std::sync::atomic::Ordering::SeqCst);
    }

    /// How many admissions [`Self::wait_next`] still fails.
    pub(in crate::scoped_room) fn waits_left(&self) -> usize {
        self.knobs
            .local_waits
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Whether this admission is one [`Self::wait_next`] fails.
    pub(super) fn takes_wait(&self) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        self.knobs
            .local_waits
            .fetch_update(SeqCst, SeqCst, |left| left.checked_sub(1))
            .is_ok()
    }

    /// Makes the next group's admission panic instead of admitting it.
    pub(super) fn panic_next(&self) {
        self.knobs
            .panic_next
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}
