//! The scale lab's seam (`docs/design/proposals/P-SCALE-LAB.md`, step 2),
//! compiled only with the `scale-lab` feature, which no shipped crate
//! enables: the per-account scoped session runtime, crate-private
//! everywhere else, started over a caller's transport so
//! `crates/hub-scale-lab` can run many devices in one process over
//! `hub_net::MemoryNetwork`, as this crate's own `b1_measurement_tests` and
//! `g2_scale_tests` do.

use std::sync::Arc;

use hub_core::ids::{AccountId, RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;
use hub_net::{ScopedDialer, ScopedListener};
use hub_store::LocalIdentity;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{HubApp, scoped_room::ScopedRoomSessionRuntime};

/// One account's scoped session runtime, as the account network runtime
/// starts it, but over `dialer` and `listener`.
pub struct LabSessionRuntime(ScopedRoomSessionRuntime);

impl LabSessionRuntime {
    /// Starts the runtime on the current tokio runtime.
    #[must_use]
    pub fn spawn(
        app: Arc<HubApp>,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        dialer: Arc<dyn ScopedDialer>,
        listener: Arc<dyn ScopedListener>,
    ) -> Self {
        Self(ScopedRoomSessionRuntime::spawn(
            app, identity, device, dialer, listener,
        ))
    }

    /// The accounts this runtime holds a live session with in `room_id`.
    pub async fn connected_peers(&self, room_id: RoomId) -> Vec<AccountId> {
        self.0.connected_peers(room_id).await
    }

    /// Stops the runtime; whether its tasks ended cleanly.
    pub async fn shutdown(self) -> bool {
        self.0.shutdown().await.is_ok()
    }
}

/// How each operation one room newly admits on one device came to it, as
/// it is admitted (`crate::scoped_room::lab_admission_paths`): what tells a
/// delivery's path apart in a run.
pub struct LabAdmissionPaths(UnboundedReceiver<(RoomOperationId, &'static str)>);

impl LabAdmissionPaths {
    /// Starts watching `room_id` on `app`, on the current tokio runtime.
    #[must_use]
    pub fn watch(app: &HubApp, room_id: RoomId) -> Self {
        Self(crate::scoped_room::lab_admission_paths(app, room_id))
    }

    /// Every session event the process counted so far, as `name=count`
    /// pairs: why sessions were dialed and ended and what the live path shed.
    #[must_use]
    pub fn session_events() -> String {
        crate::scoped_room::lab_session_events()
    }

    /// Why `operation_id` last waited in `app`'s pending buffer, as its
    /// pending reason reads, with the operations it was missing; `None`
    /// when it never waited there.
    #[must_use]
    pub fn pending_reason(
        app: &HubApp,
        operation_id: RoomOperationId,
    ) -> Option<(String, Vec<RoomOperationId>)> {
        crate::scoped_room::lab_pending_reason(app, operation_id)
    }

    /// Every admission seen since the last call, in order: each operation
    /// and `"authored"`, `"pushed"`, `"released"` or `"pulled"`.
    pub fn drain(&mut self) -> Vec<(RoomOperationId, &'static str)> {
        let mut seen = Vec::new();
        while let Ok(admitted) = self.0.try_recv() {
            seen.push(admitted);
        }
        seen
    }
}
