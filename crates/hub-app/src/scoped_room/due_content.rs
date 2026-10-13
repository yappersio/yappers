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
//! and stops with it. It waits on no channel, so it never spins: a room whose
//! release leaves what is due held -- an error, a room not ready -- is tried
//! again after [`DUE_CONTENT_RETRY`], a wait that doubles with each further
//! failure of that room in a row up to [`DUE_CONTENT_RETRY_MAX`] (LOW-3).

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use hub_core::{ids::RoomId, limits::ALLOWED_CLOCK_SKEW_MS};
use tokio::{task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

use super::governance;
use crate::HubApp;

/// How long a room whose release left due content held waits before its
/// next try, after its first failure.
pub(super) const DUE_CONTENT_RETRY: Duration = Duration::from_secs(1);

/// LOW-3: the longest wait between two tries of a room whose release keeps
/// failing.
pub(super) const DUE_CONTENT_RETRY_MAX: Duration = Duration::from_secs(60);

/// The wait before a room's next try after its `failures`-th failure in a
/// row: [`DUE_CONTENT_RETRY`], doubled per further failure, at most
/// [`DUE_CONTENT_RETRY_MAX`].
fn retry_delay(failures: u32) -> Duration {
    DUE_CONTENT_RETRY
        .saturating_mul(1 << failures.saturating_sub(1).min(6))
        .min(DUE_CONTENT_RETRY_MAX)
}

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
    // LOW-3: per room whose release failed, its failures in a row and when it
    // is tried next.
    let mut failing = BTreeMap::<RoomId, (u32, Instant)>::new();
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
        let due_rooms = app.scoped_room_runtime.content_due_rooms(now_ms);
        let now = Instant::now();
        failing.retain(|room_id, _| due_rooms.contains(room_id));
        let rooms = due_rooms
            .into_iter()
            .filter(|room_id| failing.get(room_id).is_none_or(|(_, next)| *next <= now))
            .collect::<Vec<_>>();
        if !rooms.is_empty() {
            let tried = rooms.clone();
            let releasing = Arc::clone(&app);
            let released = tokio::task::spawn_blocking(move || {
                rooms
                    .into_iter()
                    .map(|room_id| {
                        let result = releasing.scoped_rooms().release_due_content(room_id);
                        if let Err(error) = &result {
                            tracing::warn!(
                                room = ?room_id,
                                ?error,
                                "due content: showing what came due failed; trying again later"
                            );
                        }
                        // A release that leaves what is due held failed too.
                        let released = result.is_ok()
                            && !releasing
                                .scoped_room_runtime
                                .content_due_by(room_id, now_ms);
                        (room_id, released)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(?error, "due content: the release task ended early");
                tried.into_iter().map(|room_id| (room_id, false)).collect()
            });
            for (room_id, released) in released {
                if released {
                    failing.remove(&room_id);
                } else {
                    let failures = failing
                        .get(&room_id)
                        .map_or(0, |(failures, _)| *failures)
                        .saturating_add(1);
                    failing.insert(room_id, (failures, now + retry_delay(failures)));
                }
            }
        }
        // What is still due was not released: try again when the first
        // failing room's wait ends, not at once.
        if deadline_ms(&app).is_some_and(|deadline| deadline <= now_ms) {
            let next = failing
                .values()
                .map(|(_, next)| *next)
                .min()
                .unwrap_or(now + DUE_CONTENT_RETRY);
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = &mut notified => {}
                () = tokio::time::sleep_until(next) => {}
            }
        }
    }
}
