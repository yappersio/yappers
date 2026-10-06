//! The scale lab's seam (`docs/design/proposals/P-SCALE-LAB.md`, step 2),
//! compiled only with the `scale-lab` feature, which no shipped crate
//! enables: the per-account scoped session runtime, crate-private
//! everywhere else, started over a caller's transport so
//! `crates/hub-scale-lab` can run many devices in one process over
//! `hub_net::MemoryNetwork`, as this crate's own `b1_measurement_tests` and
//! `g2_scale_tests` do.

use std::sync::Arc;

use hub_core::ids::{AccountId, RoomId};
use hub_crypto::DeviceKeyBundle;
use hub_net::{ScopedDialer, ScopedListener};
use hub_store::LocalIdentity;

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
