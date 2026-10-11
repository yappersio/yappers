//! OR-3: the task that shows content dated ahead of this device's clock once
//! it is due. The content index stores such content held back
//! (`index::ContentStanding::NotDue`), each beside a due row its signed time
//! orders; the runtime keeps, per room, the earliest one it knows of
//! ([`super::registry::ScopedRoomRuntime::note_content_due`]), learned from
//! the store once as this task starts and from every admission that holds
//! one back after.
//!
//! The task arms one timer, to the earliest held time less
//! `ALLOWED_CLOCK_SKEW_MS` -- when that content becomes due -- and judges
//! again what came due then ([`super::ScopedRoomUseCases::release_due_content`],
//! off the async workers). An item held back earlier than the deadline wakes
//! it at once to arm the timer again. With nothing held it arms none and
//! only waits to be told of an item, so idle Spaces cost nothing. A room's
//! admissions release what is due too, under the lock they hold
//! (`index::drain`).
//!
//! One runs beside each `super::session_runtime::ScopedRoomSessionRuntime`
//! and stops with it. It waits on no channel, so it never spins: a release
//! that leaves what is due held -- an error, a room not ready -- is tried
//! again after [`DUE_CONTENT_RETRY`].

use std::{sync::Arc, time::Duration};

use hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::governance;
use crate::HubApp;

/// How long a release that left due content held waits before the next try.
pub(super) const DUE_CONTENT_RETRY: Duration = Duration::from_secs(1);

/// Starts `app`'s due-content task, which runs until `cancel` fires.
pub(super) fn spawn(app: Arc<HubApp>, cancel: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(run(app, cancel))
}

/// The clock time the earliest held content becomes due at: its signed time
/// less the allowed skew. `None` while nothing is held.
fn deadline_ms(app: &HubApp) -> Option<u64> {
    app.scoped_room_runtime
        .earliest_content_due()
        .map(|created_at_ms| created_at_ms.saturating_sub(ALLOWED_CLOCK_SKEW_MS))
}

async fn run(app: Arc<HubApp>, cancel: CancellationToken) {
    let seeding = Arc::clone(&app);
    match tokio::task::spawn_blocking(move || seeding.scoped_rooms().seed_due_content()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(?error, "due content: reading held content failed"),
        Err(error) => tracing::warn!(?error, "due content: the seeding task ended early"),
    }
    let wake = app.scoped_room_runtime.content_due_wake();
    loop {
        let notified = wake.notified();
        tokio::pin!(notified);
        // Registered before the deadline is read, so an item held back after
        // the read still wakes this wait.
        notified.as_mut().enable();
        let deadline = deadline_ms(&app);
        app.scoped_room_runtime.publish_content_deadline(deadline);
        let Some(deadline) = deadline else {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = &mut notified => continue,
            }
        };
        let now_ms = match governance::content_clock_ms(&app) {
            Ok(now_ms) => now_ms,
            Err(error) => {
                tracing::warn!(?error, "due content: the clock is unavailable");
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    () = &mut notified => continue,
                    () = tokio::time::sleep(DUE_CONTENT_RETRY) => continue,
                }
            }
        };
        if deadline > now_ms {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = &mut notified => continue,
                () = tokio::time::sleep(Duration::from_millis(deadline - now_ms)) => continue,
            }
        }
        let rooms = app.scoped_room_runtime.content_due_rooms(now_ms);
        let releasing = Arc::clone(&app);
        let released = tokio::task::spawn_blocking(move || {
            for room_id in rooms {
                if let Err(error) = releasing.scoped_rooms().release_due_content(room_id) {
                    tracing::warn!(
                        room = ?room_id,
                        ?error,
                        "due content: showing what came due failed; trying again later"
                    );
                }
            }
        })
        .await;
        if let Err(error) = released {
            tracing::warn!(?error, "due content: the release task ended early");
        }
        // What is still due was not released: try again later, not at once.
        if deadline_ms(&app).is_some_and(|deadline| deadline <= now_ms) {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = &mut notified => {}
                () = tokio::time::sleep(DUE_CONTENT_RETRY) => {}
            }
        }
    }
}
