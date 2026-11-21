//! Privacy mode's LAN sockets follow the network (owner decision 2026-11-13).
//!
//! A privacy-mode endpoint binds one socket on each private interface address
//! (`hub_net::endpoint`'s `private_lan`), fixed at bind: after a move to another Wi-Fi the
//! old address would stay and the new one would be missing, so no direct LAN path forms
//! there. When the device's private addresses change ([`hub_net::PrivateLanWatch`]), a
//! running privacy-mode network restarts the way a changed setting restarts it
//! ([`DesktopState::restart_network_for_settings`]) and binds on the new ones. A burst of
//! interface changes restarts it once, [`QUIET`] after its last change. The public mode
//! binds every interface itself and never restarts here.

use std::time::Duration;

use hub_net::{EndpointMode, PrivateLanWatch};

use super::DesktopState;

/// How long the private addresses must stay unchanged before the network restarts.
pub(crate) const QUIET: Duration = Duration::from_secs(2);

impl DesktopState {
    /// Follows the device's private addresses and restarts a running privacy-mode network
    /// once they change (see the module doc), calling `on_rebind` with the revision after
    /// each restart. Ends when the interface monitor stops, or never starts.
    pub(crate) async fn run_private_lan_rebind(&self, mut on_rebind: impl FnMut(u64)) {
        let Some(mut watch) = PrivateLanWatch::start().await else {
            return;
        };
        while watch.changed().await.is_some() {
            settle(&mut watch).await;
            if let Some(revision) = self.rebind_network_for_lan().await {
                on_rebind(revision);
            }
        }
    }

    /// Restarts a running privacy-mode network so it binds on the private addresses the
    /// device has now; the revision once it runs again, `None` when nothing restarted.
    async fn rebind_network_for_lan(&self) -> Option<u64> {
        let generation = {
            let _operation = self.operations.write().await;
            if self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return None;
            }
            self.network_generation_value
                .load(std::sync::atomic::Ordering::Acquire)
        };
        let restarted = {
            let _transition = self.network_owner_transition.lock().await;
            let mut network = self.network.lock().await;
            if self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
                || network.endpoint_mode() != EndpointMode::RelayOnly
                || !network.is_running()
            {
                return None;
            }
            tracing::info!(
                reason = "private_lan_changed",
                "the device's private addresses changed; restarting the privacy-mode network"
            );
            let restarted = self
                .restart_network_for_settings(&mut network, generation)
                .await;
            if restarted {
                self.push_settings.network_changed();
            }
            restarted
        };
        if !restarted {
            return None;
        }
        // Published again as after any start.
        let _ = self.prepare_friend_invite_if_network_running().await;
        Some(self.revision())
    }
}

/// Waits until `watch` saw no change for [`QUIET`]: one restart for a burst.
async fn settle(watch: &mut PrivateLanWatch) {
    while let Ok(Some(_)) = tokio::time::timeout(QUIET, watch.changed()).await {}
}
