//! One session's private report policy, bounded peer view, rates and worker.
use super::*;
use budget::{BoundedSet, REPORTER_BYTES, REPORTER_FRAMES, SESSION_BYTES, SESSION_FRAMES};
use hub_store::reporting::MAX_ROOM_ENTRIES;
use std::{collections::BTreeSet, sync::OnceLock};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

pub(super) const REPORT_WORK_BACKLOG: usize = 7;
// Report store work of every session together takes at most eight blocking threads.
static REPORT_BLOCKING_JOBS: Semaphore = Semaphore::const_new(8);
// One refill per sync interval, on the monotonic clock; a second covers tick jitter.
const REFILL: std::time::Duration = super::super::sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL
    .saturating_sub(std::time::Duration::from_secs(1));
pub(super) const RETRY_MIN_MS: u32 = 60_000;
pub(super) const RETRY_MAX_MS: u32 = 3_600_000;
type Job = Box<dyn FnOnce() + Send>;
#[derive(Clone, Copy, PartialEq, Eq)]
struct Access {
    local: AccountId,
    peer: AccountId,
    member: bool,
    local_mod: bool,
    peer_mod: bool,
}
/// What the peer holds, and what still waits for its answer.
#[derive(Default)]
struct PeerView {
    offered: Option<Option<ReportId>>,
    requested: Option<Option<ReportId>>,
    received: bool,
    status: Option<ReportId>,
    pending_status: Option<ReportId>,
    in_flight: bool,
    /// Zero until an unanswered or refused send arms the row.
    retry_at: u64,
    retry_ms: u32,
}
impl PeerView {
    fn holds(&self, status: Option<ReportId>) -> bool {
        self.status == status && (status.is_some() || self.received)
    }
    // A status-carrying offer needs no receipt: a peer without the row has nothing to want.
    fn waits(&self) -> bool {
        (self.offered == Some(None) && !self.received)
            || self.requested.is_some()
            || self.pending_status.is_some()
            || self.in_flight
    }
    fn arm(&mut self, at: u64) {
        if self.retry_at == 0 {
            self.retry_ms = self.retry_ms.max(RETRY_MIN_MS);
            self.retry_at = at.saturating_add(self.retry_ms.into());
        }
    }
    fn settle(&mut self) {
        if !self.waits() {
            self.retry_at = 0;
            self.retry_ms = 0;
        }
    }
}
#[derive(Default)]
struct PeerState {
    view: BoundedSet<ReportId, PeerView>,
    /// Status hash to its report, for status receipts.
    statuses: BoundedSet<ReportId, ReportId>,
    wants: BTreeSet<ReportId>,
    dirty: BTreeSet<ReportId>,
    full: bool,
    refreshing: bool,
    inbound: usize,
    inbound_frames: usize,
    outbound: usize,
    refilled_at: Option<tokio::time::Instant>,
    access: Option<Access>,
    unsupported: bool,
}
#[derive(Default)]
pub(crate) struct Session {
    // Sending and access changes take this before the writer queue mutex.
    state: Mutex<PeerState>,
    changes: Notify,
    worker: OnceLock<mpsc::Sender<Job>>,
    pub(crate) stop: CancellationToken,
}
impl PeerState {
    fn peer(&mut self, id: ReportId) -> &mut PeerView {
        if !self.view.contains(&id) {
            self.view.insert(id, PeerView::default());
        }
        self.view.get_mut(&id).expect("inserted peer view")
    }
    fn want(&mut self, id: ReportId) {
        if self.wants.len() < MAX_ROOM_ENTRIES {
            self.wants.insert(id);
        }
    }
    fn mark(&mut self, id: Option<ReportId>) -> bool {
        if !self.access.is_some_and(|a| a.member && a.peer_mod) {
            return false;
        }
        if let Some(id) = id.filter(|_| !self.full) {
            self.dirty.insert(id);
        }
        if id.is_none() || self.dirty.len() >= MAX_ROOM_ENTRIES {
            self.full = true;
            self.dirty.clear();
        }
        true
    }
}
pub(in crate::scoped_room) fn is_report(frame: &RoomScopedFrameKind) -> bool {
    matches!(
        frame,
        RoomScopedFrameKind::ReportRelay { .. }
            | RoomScopedFrameKind::ReportStatusRelay { .. }
            | RoomScopedFrameKind::ReportExchange { .. }
            | RoomScopedFrameKind::ReportReceipt { .. }
    )
}
fn permits(frame: &RoomScopedFrameKind, sender_mod: bool, receiver_mod: bool) -> bool {
    match frame {
        RoomScopedFrameKind::ReportRelay { .. } => receiver_mod,
        RoomScopedFrameKind::ReportStatusRelay { .. } => sender_mod && receiver_mod,
        RoomScopedFrameKind::ReportReceipt { ext, .. } => {
            sender_mod && (!ext.status_receipt.unwrap_or(false) || receiver_mod)
        }
        RoomScopedFrameKind::ReportExchange { offers, want, .. } => {
            (offers.is_empty() || receiver_mod) && (want.is_empty() || sender_mod)
        }
        _ => false,
    }
}
/// Both ends use one rule: neither party is the target, and the sender moderates or reported it.
/// The receiver must independently hold report rights.
pub(super) fn sharing(
    sender: AccountId,
    sender_mod: bool,
    receiver: AccountId,
    reporter: AccountId,
    target: Option<AccountId>,
) -> bool {
    target != Some(sender) && target != Some(receiver) && (sender_mod || reporter == sender)
}
impl Session {
    fn state(&self) -> std::sync::MutexGuard<'_, PeerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn new(stop: CancellationToken) -> Self {
        Self {
            stop,
            ..Default::default()
        }
    }

    /// Seven queued jobs plus one running job; frame size is already wire-bounded.
    fn worker(&self) -> &mpsc::Sender<Job> {
        self.worker.get_or_init(|| {
            let (sender, mut receiver) = mpsc::channel::<Job>(REPORT_WORK_BACKLOG);
            let stop = self.stop.clone();
            tokio::spawn(async move {
                loop {
                    let run = tokio::select! {
                        biased;
                        _ = stop.cancelled() => break,
                        run = receiver.recv() => match run { Some(run) => run, None => break },
                    };
                    let permit = tokio::select! {
                        biased;
                        _ = stop.cancelled() => break,
                        permit = REPORT_BLOCKING_JOBS.acquire() =>
                            permit.expect("report limiter stays open"),
                    };
                    // A pool-queued task must not retain its captures after session cancellation.
                    let work = Arc::new(Mutex::new(Some(run)));
                    let slot = work.clone();
                    let cancelled = stop.clone();
                    let mut task = tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        let run = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
                        if let Some(run) = run
                            && !cancelled.is_cancelled()
                        {
                            run();
                        }
                    });
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => {
                            drop(work.lock().unwrap_or_else(PoisonError::into_inner).take());
                            task.abort();
                            break;
                        }
                        result = &mut task => if result.is_err() { break; },
                    }
                }
            });
            sender
        })
    }
    pub(crate) async fn work(&self, run: impl FnOnce() + Send + 'static) -> bool {
        if self.stop.is_cancelled() {
            return false;
        }
        let worker = self.worker();
        tokio::select! {
            biased;
            _ = self.stop.cancelled() => false,
            result = worker.send(Box::new(run)) => result.is_ok(),
        }
    }
    pub(crate) fn try_work(&self, run: impl FnOnce() + Send + 'static) -> bool {
        !self.stop.is_cancelled() && self.worker().try_send(Box::new(run)).is_ok()
    }
    pub(crate) fn changed(&self, id: Option<ReportId>) {
        if self.state().mark(id) {
            self.changes.notify_one();
        }
    }
    pub(crate) async fn changes(&self) {
        self.changes.notified().await;
    }
    /// Whether the caller schedules the refresh; one already scheduled takes these changes too.
    pub(crate) fn begin_refresh(&self, snapshot: bool) -> bool {
        let mut s = self.state();
        if snapshot {
            s.full = true;
            s.dirty.clear();
        }
        !std::mem::replace(&mut s.refreshing, true)
    }
    /// A refresh that ran wakes the session again for changes made meanwhile.
    pub(crate) fn finish_refresh(&self, ran: bool) {
        let mut s = self.state();
        s.refreshing = false;
        if ran && (s.full || !s.dirty.is_empty()) {
            self.changes.notify_one();
        }
    }
    pub(crate) fn take_changes(&self) -> Option<Vec<ReportId>> {
        let mut s = self.state();
        let ids = std::mem::take(&mut s.dirty).into_iter().collect();
        (!std::mem::take(&mut s.full)).then_some(ids)
    }
    pub(crate) fn accepts(&self, frame: &RoomScopedFrameKind) -> bool {
        self.state()
            .access
            .is_none_or(|a| a.member && permits(frame, a.peer_mod, a.local_mod))
    }
    pub(crate) fn request(&self, id: ReportId, status: Option<ReportId>) -> bool {
        let mut s = self.state();
        let v = s.peer(id);
        if v.requested == Some(status) {
            return false;
        }
        v.requested = Some(status);
        s.want(id);
        self.changes.notify_one();
        true
    }
    pub(crate) fn charge(&self, bytes: usize) -> bool {
        let mut s = self.state();
        let (frames, budget) = if s.access.is_some_and(|a| !a.peer_mod) {
            (REPORTER_FRAMES, REPORTER_BYTES)
        } else {
            (SESSION_FRAMES, SESSION_BYTES)
        };
        if s.inbound_frames >= frames || s.inbound.saturating_add(bytes) > budget {
            return false;
        }
        s.inbound_frames += 1;
        s.inbound += bytes;
        true
    }
    pub(crate) fn refused(&self, id: ReportId, at: u64, minimum: u32) -> u32 {
        let mut s = self.state();
        s.wants.remove(&id);
        let v = s.peer(id);
        v.in_flight = false;
        v.pending_status = None;
        v.requested = None;
        v.retry_ms = v.retry_ms.max(minimum).clamp(RETRY_MIN_MS, RETRY_MAX_MS);
        v.retry_at = at.saturating_add(v.retry_ms.into());
        v.retry_ms
    }
    /// Refills rates once per sync interval of `now`, however often the session wakes, and
    /// retries each row due by the wall clock `at`, doubling its backoff up to the maximum.
    pub(crate) fn tick(&self, at: u64, now: tokio::time::Instant) {
        let mut s = self.state();
        if s.refilled_at
            .is_none_or(|t| now.saturating_duration_since(t) >= REFILL)
        {
            (s.inbound, s.inbound_frames, s.outbound) = (0, 0, 0);
            s.refilled_at = Some(now);
        }
        let mut due = Vec::new();
        for (id, v) in s.view.iter_mut() {
            if v.retry_at == 0 || v.retry_at > at {
                continue;
            }
            v.retry_ms = v
                .retry_ms
                .saturating_mul(2)
                .clamp(RETRY_MIN_MS, RETRY_MAX_MS);
            v.retry_at = at.saturating_add(v.retry_ms.into());
            v.offered = None;
            v.in_flight = false;
            v.pending_status = None;
            due.push((*id, v.requested.is_some()));
        }
        for (id, wanted) in &due {
            if *wanted {
                s.want(*id);
            }
            s.mark(Some(*id));
        }
        if !due.is_empty() || s.full || !s.dirty.is_empty() {
            self.changes.notify_one();
        }
    }
    pub(crate) fn has_report(&self, id: ReportId) -> bool {
        self.state().view.get(&id).is_some_and(|v| v.received)
    }
    pub(crate) fn received(&self, id: ReportId) {
        let mut s = self.state();
        let v = s.peer(id);
        v.received = true;
        v.in_flight = false;
        v.settle();
    }
    #[cfg(test)]
    pub(crate) fn has_version(&self, id: ReportId, status: Option<ReportId>) -> bool {
        self.state().view.get(&id).is_some_and(|v| v.holds(status))
    }
    pub(crate) fn version(&self, id: ReportId, status: Option<ReportId>) {
        let mut s = self.state();
        if let Some(hash) = status {
            s.statuses.remove(&hash);
        }
        let v = s.peer(id);
        v.received = true;
        v.status = status;
        if status.is_some() && v.pending_status == status {
            v.pending_status = None;
        }
        v.settle();
    }
    pub(crate) fn accepted(&self, id: ReportId) {
        let mut s = self.state();
        s.wants.remove(&id);
        let v = s.peer(id);
        v.requested = None;
        v.settle();
    }
    pub(crate) fn pending_status(&self, hash: ReportId) -> Option<ReportId> {
        self.state().statuses.get(&hash).copied()
    }
}
#[path = "outgoing.rs"]
mod outgoing;
#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
