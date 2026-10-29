//! One session's private report policy, bounded peer view, rates and worker.
use super::*;
use crate::scoped_room::writer::{FrameClass, QueuedFrame};
use privileged_relay::{BoundedSet, REPORTER_FRAMES, SESSION_BYTES, SESSION_FRAMES};
use std::sync::OnceLock;
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

pub(super) const REPORT_WORK_BACKLOG: usize = 7;
static REPORT_BLOCKING_JOBS: Semaphore = Semaphore::const_new(REPORT_WORK_BACKLOG + 1);
pub(super) const RETRY_MIN_MS: u32 = 60_000;
pub(super) const RETRY_MAX_MS: u32 = 3_600_000;
#[derive(Clone, Copy, PartialEq, Eq)]
struct Access {
    local: AccountId,
    peer: AccountId,
    member: bool,
    local_mod: bool,
    peer_mod: bool,
}
#[derive(Default)]
struct PeerView {
    offered: Option<Option<ReportId>>,
    requested: Option<Option<ReportId>>,
    received: bool,
    status: Option<ReportId>,
    pending_status: Option<ReportId>,
    in_flight: bool,
    retry_at: u64,
    retry_ms: u32,
    want: bool,
}
#[derive(Default)]
struct PeerState {
    view: BoundedSet<ReportId, PeerView>,
    inbound: usize,
    inbound_frames: usize,
    outbound: usize,
    access: Option<Access>,
    unsupported: bool,
    dirty: std::collections::BTreeSet<ReportId>,
    full: bool,
    rate_limited: bool,
    changes: Arc<Notify>,
}
#[derive(Default)]
pub(crate) struct Session {
    // Sending and access changes take this before the writer queue mutex.
    state: Mutex<PeerState>,
    worker: OnceLock<mpsc::Sender<Box<dyn FnOnce() + Send>>>,
    pub(crate) stop: CancellationToken,
}
impl PeerState {
    fn peer(&mut self, id: ReportId) -> &mut PeerView {
        if !self.view.contains(&id) {
            self.view.insert(id, PeerView::default());
        }
        self.view.get_mut(&id).expect("inserted peer view")
    }
    fn ready(&self, id: ReportId, at: u64) -> bool {
        self.view
            .get(&id)
            .is_none_or(|v| !v.in_flight && v.retry_at <= at)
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
fn permits(frame: &RoomScopedFrameKind, local_mod: bool, peer_mod: bool) -> bool {
    match frame {
        RoomScopedFrameKind::ReportRelay { .. } => peer_mod,
        RoomScopedFrameKind::ReportStatusRelay { .. } => local_mod && peer_mod,
        RoomScopedFrameKind::ReportReceipt { ext, .. } => {
            local_mod && (!ext.status_receipt.unwrap_or(false) || peer_mod)
        }
        RoomScopedFrameKind::ReportExchange { offers, want, .. } => {
            (offers.is_empty() || peer_mod) && (want.is_empty() || local_mod)
        }
        _ => false,
    }
}
/// Both ends use the same rule; the receiver must independently hold report rights.
pub(super) fn sharing(
    local: AccountId,
    moderator: bool,
    peer: AccountId,
    reporter: AccountId,
    target: Option<AccountId>,
) -> bool {
    target != Some(peer) && (moderator || reporter == local)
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
    pub(crate) async fn work(&self, run: impl FnOnce() + Send + 'static) -> bool {
        if self.stop.is_cancelled() {
            return false;
        }
        let sender = self.worker.get_or_init(|| {
            let (sender, mut receiver) =
                mpsc::channel::<Box<dyn FnOnce() + Send>>(REPORT_WORK_BACKLOG);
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
        });
        tokio::select! {
            biased;
            _ = self.stop.cancelled() => false,
            result = sender.send(Box::new(run)) => result.is_ok(),
        }
    }
    pub(crate) fn changed(&self, id: Option<ReportId>) {
        let mut s = self.state();
        if !s.access.is_some_and(|a| a.member && a.peer_mod) {
            return;
        }
        if let Some(id) = id.filter(|_| !s.full) {
            s.dirty.insert(id);
        }
        if id.is_none() || s.dirty.len() >= hub_store::reporting::MAX_ROOM_ENTRIES {
            s.full = true;
            s.dirty.clear();
        }
        s.changes.notify_one();
    }
    pub(crate) async fn changes(&self) {
        let changes = self.state().changes.clone();
        changes.notified().await;
    }
    pub(crate) fn take_changes(&self, snapshot: bool) -> Option<Vec<ReportId>> {
        let mut s = self.state();
        let ids = std::mem::take(&mut s.dirty).into_iter().collect();
        (!(std::mem::take(&mut s.full) || snapshot)).then_some(ids)
    }
    pub(crate) fn accepts(&self, frame: &RoomScopedFrameKind) -> bool {
        self.state()
            .access
            .is_none_or(|a| a.member && permits(frame, a.peer_mod, a.local_mod))
    }
    pub(crate) fn offer(&self, id: ReportId, status: Option<ReportId>) -> bool {
        let mut s = self.state();
        let v = s.peer(id);
        if v.offered == Some(status) {
            return false;
        }
        v.offered = Some(status);
        true
    }
    pub(crate) fn request(&self, id: ReportId, status: Option<ReportId>) -> bool {
        let mut s = self.state();
        let v = s.peer(id);
        if v.requested == Some(status) {
            return false;
        }
        v.requested = Some(status);
        v.want = true;
        s.changes.notify_one();
        true
    }
    pub(crate) fn take_wants(&self) -> Vec<ReportId> {
        let mut wants: Vec<_> = self
            .state()
            .view
            .iter_mut()
            .filter_map(|(id, v)| std::mem::take(&mut v.want).then_some(*id))
            .collect();
        wants.sort_unstable();
        wants
    }
    pub(crate) fn charge(&self, bytes: usize) -> bool {
        let mut s = self.state();
        let limit = if s.access.is_some_and(|a| !a.peer_mod) {
            REPORTER_FRAMES
        } else {
            SESSION_FRAMES
        };
        if s.inbound_frames >= limit || s.inbound.saturating_add(bytes) > SESSION_BYTES {
            return false;
        }
        s.inbound_frames += 1;
        s.inbound += bytes;
        true
    }
    pub(crate) fn refused(&self, id: ReportId, at: u64, minimum: u32) -> u32 {
        let mut s = self.state();
        let v = s.peer(id);
        v.in_flight = false;
        v.pending_status = None;
        v.offered = None;
        v.requested = None;
        v.want = false;
        v.retry_ms = v
            .retry_ms
            .saturating_mul(2)
            .max(minimum)
            .clamp(RETRY_MIN_MS, RETRY_MAX_MS);
        v.retry_at = at.saturating_add(u64::from(v.retry_ms));
        v.retry_ms
    }
    #[cfg(test)]
    pub(crate) fn retries(&self, at: u64) -> Vec<ReportId> {
        self.state()
            .view
            .iter_mut()
            .filter_map(|(id, v)| {
                let due = v.retry_at != 0 && v.retry_at <= at;
                if due {
                    v.retry_at = 0;
                }
                due.then_some(*id)
            })
            .collect()
    }
    pub(crate) fn tick(&self, at: u64) {
        let ids = {
            let mut s = self.state();
            s.inbound = 0;
            s.inbound_frames = 0;
            s.outbound = 0;
            s.rate_limited = false;
            s.view
                .iter_mut()
                .filter_map(|(id, v)| {
                    if v.retry_at > at {
                        return None;
                    }
                    let due = v.retry_at != 0
                        || v.in_flight
                        || v.pending_status.is_some()
                        || (v.offered.is_some() && !v.received)
                        || v.requested.is_some();
                    v.retry_at = 0;
                    v.in_flight = false;
                    v.pending_status = None;
                    if due {
                        v.offered = None;
                        if v.requested.is_some() {
                            v.want = true;
                        }
                    }
                    due.then_some(*id)
                })
                .collect::<Vec<_>>()
        };
        if ids.is_empty() {
            return;
        }
        for id in ids {
            self.changed(Some(id));
        }
        self.state().changes.notify_one();
    }
    pub(crate) fn has_report(&self, id: ReportId) -> bool {
        let s = self.state();
        s.view.get(&id).is_some_and(|v| v.received)
    }
    pub(crate) fn received(&self, id: ReportId) {
        let mut s = self.state();
        let v = s.peer(id);
        if !v.received {
            v.retry_at = 0;
            v.retry_ms = 0;
        }
        v.received = true;
        v.in_flight = false;
    }
    pub(crate) fn has_version(&self, id: ReportId, status: Option<ReportId>) -> bool {
        self.state()
            .view
            .get(&id)
            .is_some_and(|v| v.status == status && (status.is_some() || v.received))
    }
    pub(crate) fn version(&self, id: ReportId, status: Option<ReportId>) {
        let mut s = self.state();
        let v = s.peer(id);
        v.received = true;
        v.status = status;
        if status.is_some() && v.pending_status == status {
            v.pending_status = None;
            v.retry_at = 0;
            v.retry_ms = 0;
        }
    }
    pub(crate) fn accepted(&self, id: ReportId) {
        let mut s = self.state();
        let v = s.peer(id);
        v.requested = None;
        v.want = false;
        v.retry_at = 0;
        v.retry_ms = 0;
    }
    pub(crate) fn pending_status(&self, hash: ReportId) -> Option<ReportId> {
        self.state()
            .view
            .iter()
            .find_map(|(id, v)| (v.pending_status == Some(hash)).then_some(*id))
    }
    pub(crate) fn sending_status(&self, id: ReportId, hash: ReportId) {
        self.state().peer(id).pending_status = Some(hash);
    }
}
#[path = "outgoing.rs"]
mod outgoing;
#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
