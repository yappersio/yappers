//! The relayed-admission flusher (ADR 0055 plan slice PB-B). Operations that
//! arrive from peers are committed without waiting for the disk
//! (`hub_store::Store::commit_room_scoped_relayed_admission`); this task puts
//! them on disk about once every [`RELAYED_FLUSH_INTERVAL`], and at once
//! when the store wakes it after
//! [`hub_store::ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS`] of them, with one
//! empty durable commit on a blocking thread
//! (`hub_store::Store::flush_relayed_admissions`). A tick on a clean store
//! costs one lock and no thread.
//!
//! One runs beside each `super::session_runtime::ScopedRoomSessionRuntime`,
//! whose sessions admit every relayed operation in production, and stops
//! with it: the runtime's cancellation ends the loop, which removes its
//! waker and flushes a last time. It waits on no channel, so a runtime
//! shutting down never leaves it spinning.
//!
//! What a session acknowledges with `OpsAdmitted` is therefore admitted,
//! and durable only within the flush window: a crash inside it loses the
//! relayed commits not flushed yet, and their authors show delivered for
//! them until anti-entropy brings them back from a peer. The decrypt
//! worker's deferred index commits count as relayed commits too.

use std::{sync::Arc, time::Duration};

use hub_store::RelayedFlushWaker;
use tokio::{
    sync::Notify,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at},
};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

/// How long a relayed admission waits for the disk at most, unless the
/// store wakes the flusher sooner.
pub(super) const RELAYED_FLUSH_INTERVAL: Duration = Duration::from_secs(1);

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
    let first = Instant::now() + RELAYED_FLUSH_INTERVAL;
    let mut ticks = interval_at(first, RELAYED_FLUSH_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            () = wake.notified() => {}
            _ = ticks.tick() => {}
        }
        flush(&app).await;
    }
    app.store().clear_relayed_flush_waker(&waker);
    flush(&app).await;
}

/// Puts `app`'s relayed admissions on disk if any wait. A failure is logged
/// and left for the next tick; the relayed operations stay admitted either
/// way.
async fn flush(app: &Arc<HubApp>) {
    if app.store().relayed_dirty_since().is_none() {
        return;
    }
    let flushing = Arc::clone(app);
    let task = tokio::task::spawn_blocking(move || flushing.store().flush_relayed_admissions());
    match task.await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => tracing::warn!(
            ?error,
            "relayed flush: putting relayed admissions on disk failed; trying again later"
        ),
        Err(error) => tracing::warn!(
            ?error,
            "relayed flush: the flush task ended early; trying again later"
        ),
    }
}
