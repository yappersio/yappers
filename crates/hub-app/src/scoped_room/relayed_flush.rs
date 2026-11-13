//! The relayed-admission flusher (ADR 0055 plan slice PB-B). Operations that
//! arrive from peers are committed without waiting for the disk
//! (`hub_store::Store::commit_room_scoped_relayed_admission`); this task puts
//! them on disk [`RELAYED_FLUSH_INTERVAL`] after the first of them, and at
//! once when the store wakes it after
//! [`hub_store::ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS`] of them, with one
//! durable commit on a blocking thread
//! (`hub_store::Store::flush_relayed_admissions`). B15: the store wakes it
//! when a commit finds it clean, so while nothing waits for the disk it
//! sleeps, looking only every [`RELAYED_FLUSH_IDLE_CHECK`] for what wakes
//! nobody: delivery watermarks and local diagnostics coming due.
//!
//! One runs beside each `super::session_runtime::ScopedRoomSessionRuntime`,
//! whose sessions admit every relayed operation in production, and stops
//! with it: the runtime's cancellation ends the loop, which removes its
//! waker and flushes a last time. It waits on no channel, so a runtime
//! shutting down never leaves it spinning.
//!
//! SP-4: a crash inside the flush window loses the relayed commits not
//! flushed yet, so nothing that makes their authors show "Delivered" leaves
//! this device before the flush that holds them: a session's `OpsAdmitted`,
//! a heads round of its peer's writer lanes and a heads digest wait in its
//! writer queue ([`DurabilityGate`], `super::writer`) until the flusher
//! publishes that the relayed commits made before they were queued are on
//! disk. Flushes stay batched: evidence waits for the next one, at most
//! [`RELAYED_FLUSH_INTERVAL`]. Anti-entropy brings back what a crash lost.
//! The store's reopen of its database in place after an I/O error (SW-16)
//! loses them as a crash would while the app runs on: a session that ran
//! across it ends without its evidence ([`DurabilityGate::durable`]), and
//! the store wakes this task, whose publication first has the runtime let go
//! of what it kept of the lost commits ([`publish_durable`]), so the next
//! sessions sync them back.
//! The decrypt worker's deferred index commits count as relayed commits too.
//! The store's local deferred commits -- read markers -- and the delivery
//! watermarks it holds in memory reach the disk with the same flush, though
//! no evidence waits for them, and so do its local diagnostics once due.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use hub_store::RelayedFlushWaker;
use tokio::{
    sync::Notify,
    task::JoinHandle,
    time::{Instant, sleep_until},
};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

/// How long a relayed admission waits for the disk at most, unless the
/// store wakes the flusher sooner.
pub(super) const RELAYED_FLUSH_INTERVAL: Duration = Duration::from_secs(1);

/// B15: how often a flusher with nothing armed looks for what does not wake
/// it -- delivery watermarks held in memory, local diagnostics coming due.
const RELAYED_FLUSH_IDLE_CHECK: Duration = Duration::from_secs(30);

/// Starts `app`'s flusher, which runs until `cancel` fires. Its waker is
/// registered before this returns, so a relayed commit after it never goes
/// unnoticed.
pub(super) fn spawn(app: Arc<HubApp>, cancel: CancellationToken) -> JoinHandle<()> {
    let wake = Arc::new(Notify::new());
    let notify = Arc::clone(&wake);
    let waker: RelayedFlushWaker = Arc::new(move || notify.notify_one());
    app.store().set_relayed_flush_waker(Arc::clone(&waker));
    tokio::spawn(run(app, wake, waker, cancel))
}

async fn run(
    app: Arc<HubApp>,
    wake: Arc<Notify>,
    waker: RelayedFlushWaker,
    cancel: CancellationToken,
) {
    // When the next flush is due: an interval after the first commit the
    // store woke us for, or an idle check.
    let mut due = Instant::now() + RELAYED_FLUSH_IDLE_CHECK;
    let mut armed = false;
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            () = wake.notified() => {
                // The bound woke us, or a store reopen: at once. A commit
                // that found the store clean: an interval from now.
                let full = app.store().relayed_unflushed_commits()
                    >= hub_store::ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS;
                if !full {
                    if !armed {
                        armed = true;
                        due = Instant::now() + RELAYED_FLUSH_INTERVAL;
                    }
                    continue;
                }
            }
            () = sleep_until(due) => {}
        }
        flush(&app).await;
        armed = app.store().relayed_flush_pending();
        due = Instant::now()
            + if armed {
                RELAYED_FLUSH_INTERVAL
            } else {
                RELAYED_FLUSH_IDLE_CHECK
            };
    }
    app.store().clear_relayed_flush_waker(&waker);
    flush(&app).await;
}

/// Puts what waits for `app`'s disk there if anything does -- its relayed
/// admissions, the local commits that did not wait for the disk, the delivery
/// watermarks the store holds, and the local diagnostics it holds once they
/// are due -- then publishes how many relayed commits are on disk (SP-4),
/// also when another durable commit put them there. A failure is logged and
/// left for the next tick; the relayed operations stay admitted either way.
async fn flush(app: &Arc<HubApp>) {
    let store = app.store();
    let relayed = store.relayed_flush_pending();
    let diagnostics = store.local_diagnostics_due();
    if relayed || diagnostics {
        let flushing = Arc::clone(app);
        let task = tokio::task::spawn_blocking(move || {
            let store = flushing.store();
            // First: a durable commit of its own, it takes the relayed ones with it.
            if diagnostics && let Err(error) = store.flush_local_diagnostics_if_due() {
                tracing::warn!(
                    ?error,
                    "relayed flush: writing the local diagnostics held failed; trying again later"
                );
            }
            if relayed && let Err(error) = store.flush_relayed_admissions() {
                tracing::warn!(
                    ?error,
                    "relayed flush: putting relayed admissions on disk failed; trying again later"
                );
            }
        });
        if let Err(error) = task.await {
            tracing::warn!(
                ?error,
                "relayed flush: the flush task ended early; trying again later"
            );
        }
    }
    publish_durable(app);
}

/// SP-4: publishes how many of `app`'s relayed commits are on disk now --
/// after the store opened its database again (SW-16), once the runtime let
/// go of what it kept of the lost commits and the presence books stored
/// again what they hold.
pub(super) fn publish_durable(app: &HubApp) {
    let counts = app.store().relayed_commit_counts();
    if app
        .scoped_room_runtime
        .forget_what_a_store_reopen_lost(counts.epoch)
    {
        super::space_presence::store_reopened(app);
    }
    app.scoped_room_runtime
        .publish_relayed_durable(counts.durable);
}

/// SP-4: what a session's writer queue asks before delivery evidence leaves
/// (`super::writer`): how many relayed commits the store made, how many are
/// on disk, and a wait for more of them to be. Holds the app weakly, so a
/// writer task never keeps it alive.
///
/// SW-16: the store may open its database again in place after an I/O error,
/// from what is on disk; every relayed commit not flushed then is gone, the
/// counts' epoch moves on (`hub_store::RelayedCommitCounts::epoch`), and no
/// later flush puts the lost ones on disk. What the session holds or stated
/// before may name them, so a gate from an earlier epoch reports nothing on
/// disk any more ([`Self::durable`]), and its session ends.
pub(super) struct DurabilityGate {
    app: Weak<HubApp>,
    /// The store's relayed epoch when the session started.
    epoch: u64,
}

impl DurabilityGate {
    pub(super) fn new(app: &Arc<HubApp>) -> Self {
        Self {
            app: Arc::downgrade(app),
            epoch: app.store().relayed_commit_counts().epoch,
        }
    }

    /// The relayed commits a frame queued now waits for -- every one made so
    /// far -- or `None` while every one is on disk, or the app is gone.
    pub(super) fn mark(&self) -> Option<u64> {
        let app = self.app.upgrade()?;
        let counts = app.store().relayed_commit_counts();
        (counts.committed > counts.durable).then_some(counts.committed)
    }

    /// How many relayed commits are on disk; with the app gone, every one
    /// there will ever be. `None` once the store opened its database again
    /// since the gate was made: none of the session's evidence counts on disk
    /// from then on.
    pub(super) fn durable(&self) -> Option<u64> {
        let Some(app) = self.app.upgrade() else {
            return Some(u64::MAX);
        };
        let counts = app.store().relayed_commit_counts();
        (counts.epoch == self.epoch).then_some(counts.durable)
    }

    /// Waits until `mark` relayed commits are on disk: the flusher's next
    /// flush publishes it. With no flusher registered -- a session run
    /// outside a session runtime -- this flushes itself, at most once per
    /// [`RELAYED_FLUSH_INTERVAL`] after a failure. Returns at once with the
    /// app gone.
    pub(super) async fn reached(&self, mark: u64) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if app.store().relayed_flusher_registered() {
            let mut published = app.scoped_room_runtime.relayed_durable();
            drop(app);
            let _ = published.wait_for(|durable| *durable >= mark).await;
            return;
        }
        let flushing = Arc::clone(&app);
        drop(app);
        let flushed =
            tokio::task::spawn_blocking(move || flushing.store().flush_relayed_admissions()).await;
        if !matches!(flushed, Ok(Ok(_))) {
            tracing::warn!(
                ?flushed,
                "relayed flush: a flush for delivery evidence failed; trying again later"
            );
            tokio::time::sleep(RELAYED_FLUSH_INTERVAL).await;
        }
        if let Some(app) = self.app.upgrade() {
            publish_durable(&app);
        }
    }
}
