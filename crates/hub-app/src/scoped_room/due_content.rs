//! OR-3: the task that shows content dated ahead of this device's clock once
//! it is due. The content index stores such content held back
//! (`index::ContentStanding::NotDue`), each beside a due row; the runtime
//! keeps, per room, the earliest due time it knows of
//! ([`super::registry::ScopedRoomRuntime::note_content_due`]). This task
//! learns those times from the store once as it starts, then about once
//! every [`DUE_CONTENT_INTERVAL`] judges again what came due in each room
//! ([`super::ScopedRoomUseCases::release_due_content`]), off the async
//! workers. A room's admissions release what is due too, under the lock
//! they hold (`index::drain`).
//!
//! One runs beside each `super::session_runtime::ScopedRoomSessionRuntime`
//! and stops with it. It waits on no channel, so it never spins.

use std::{sync::Arc, time::Duration};

use tokio::{task::JoinHandle, time::MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

/// How long held content waits at most past its due time before it shows.
pub(super) const DUE_CONTENT_INTERVAL: Duration = Duration::from_secs(1);

/// Starts `app`'s due-content task, which runs until `cancel` fires.
pub(super) fn spawn(app: Arc<HubApp>, cancel: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(run(app, cancel))
}

async fn run(app: Arc<HubApp>, cancel: CancellationToken) {
    let seeding = Arc::clone(&app);
    match tokio::task::spawn_blocking(move || seeding.scoped_rooms().seed_due_content()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(?error, "due content: reading held content failed"),
        Err(error) => tracing::warn!(?error, "due content: the seeding task ended early"),
    }
    let mut ticks = tokio::time::interval(DUE_CONTENT_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            _ = ticks.tick() => {}
        }
        let rooms = match app.scoped_rooms().due_content_rooms() {
            Ok(rooms) if !rooms.is_empty() => rooms,
            Ok(_) => continue,
            Err(error) => {
                tracing::warn!(?error, "due content: reading the clock failed");
                continue;
            }
        };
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
    }
}
