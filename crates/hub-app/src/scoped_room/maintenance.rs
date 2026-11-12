//! Bounded background passes that must not wait for later traffic, run once as the scoped
//! session runtime starts and then every [`MAINTENANCE_INTERVAL`]:
//!
//! - M17: the join key seals this device owes as an issuer whose acceptance committed and whose
//!   seals did not -- a crash between the two commits
//!   ([`super::ScopedRoomUseCases::pay_owed_join_seals`]).
//!
//! Each pass runs on a blocking thread and does at most a page of work. One task runs beside
//! each `super::session_runtime::ScopedRoomSessionRuntime` and stops with it.

use std::{sync::Arc, time::Duration};

use hub_crypto::DeviceKeyBundle;
use tokio::{task::JoinHandle, time::MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

/// How often the passes run after the first one at start.
pub(super) const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60);

/// Starts `app`'s maintenance task, which runs until `cancel` fires.
pub(super) fn spawn(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(run(app, device, cancel))
}

async fn run(app: Arc<HubApp>, device: Arc<DeviceKeyBundle>, cancel: CancellationToken) {
    // The first tick completes at once: the first pass runs at start.
    let mut ticks = tokio::time::interval(MAINTENANCE_INTERVAL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            _ = ticks.tick() => {}
        }
        let (app, device) = (Arc::clone(&app), Arc::clone(&device));
        if let Err(error) = tokio::task::spawn_blocking(move || pass(&app, &device)).await {
            tracing::warn!(?error, "scoped maintenance: the pass ended early");
        }
    }
}

/// One pass: the owed join seals.
pub(super) fn pass(app: &Arc<HubApp>, device: &DeviceKeyBundle) {
    app.scoped_rooms()
        .pay_owed_join_seals(device, hub_core::time::unix_now_ms_saturating());
}
