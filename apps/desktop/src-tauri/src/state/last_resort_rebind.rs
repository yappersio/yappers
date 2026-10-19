//! Wave R3: one rebind of the account endpoint once the relays of last resort come in.
//!
//! iroh 1.3 forwards relay datagrams one at a time, and the datagrams it queued for our dead
//! relay during the outage, with every relay path it learned toward a peer, stay until the
//! endpoint is bound again: for minutes nothing goes out over the relay that works. So when
//! the last resort comes in, the network restarts the way a changed relay choice restarts
//! it ([`DesktopState::restart_network_for_settings`]), its next start beginning with the
//! last resort in and the endpoint kept off our relays from its bind on
//! (`hub_net::spawn_last_resort`'s `engaged`). App state and the account stay; the routes
//! and the friend invite are published again, as after any start.
//!
//! ## Rules ([`RebindPolicy`])
//!
//! - At most one rebind per stretch on the last resort, and at most one per
//!   [`MIN_REBIND_GAP`] in all. The stretch ends when the last resort leaves a running
//!   network, not while the restart itself stops the network.
//! - A call, screen share or file transfer on a direct path survives our relays' outage,
//!   and a rebind would break it: while one runs (`hub_net::direct_live_connections`), the
//!   rebind waits for those connections to close, then looks again. One on the dead relay
//!   is broken already and waits for nothing.
//! - The cause is logged once, and the caller shows one notice.

use std::time::{Duration, Instant};

use hub_net::{IrohEndpointId, RelayRouteStatus, RelayStatusUpdate};

use super::DesktopState;

/// The shortest time between two rebinds, whatever brings them.
pub(crate) const MIN_REBIND_GAP: Duration = Duration::from_secs(10 * 60);

/// When the last resort calls for a rebind (see the module doc). Pure: the caller feeds it
/// the relay status and the clock.
#[derive(Debug, Default)]
pub(crate) struct RebindPolicy {
    /// The last resort stands in, as far as the statuses seen tell.
    engaged: bool,
    /// This stretch on the last resort had its rebind.
    rebound: bool,
    last_rebind: Option<Instant>,
}

impl RebindPolicy {
    /// Takes `update`; `true` when it brings the last resort in and a rebind is due.
    pub(crate) fn observe(&mut self, update: &RelayStatusUpdate, now: Instant) -> bool {
        match (self.engaged, update.last_resort) {
            (false, true) => {
                self.engaged = true;
                !self.rebound && self.gap_passed(now)
            }
            // A stopping network clears the flag; only a running one ends the stretch.
            (true, false) if update.status != RelayRouteStatus::Off => {
                self.engaged = false;
                self.rebound = false;
                false
            }
            _ => false,
        }
    }

    /// Whether the last resort still stands in, as far as the statuses seen tell.
    pub(crate) const fn engaged(&self) -> bool {
        self.engaged
    }

    /// The rebind of this stretch ran at `now`.
    pub(crate) fn rebound(&mut self, now: Instant) {
        self.rebound = true;
        self.last_rebind = Some(now);
    }

    fn gap_passed(&self, now: Instant) -> bool {
        self.last_rebind
            .is_none_or(|last| now.saturating_duration_since(last) >= MIN_REBIND_GAP)
    }
}

impl DesktopState {
    /// Follows the relay status and rebinds the account endpoint once the last resort comes
    /// in (see the module doc), calling `on_rebind` with the revision after each rebind.
    /// Ends when the status publisher is gone.
    pub(crate) async fn run_last_resort_rebind(&self, mut on_rebind: impl FnMut(u64)) {
        let mut statuses = self.subscribe_relay_status();
        let mut policy = RebindPolicy::default();
        policy.observe(&statuses.borrow_and_update(), Instant::now());
        while statuses.changed().await.is_ok() {
            let update = statuses.borrow_and_update().clone();
            if !policy.observe(&update, Instant::now()) {
                continue;
            }
            self.wait_for_direct_live_connections().await;
            // The stretch may have ended while a call ran.
            if !policy.engaged() || !self.relay_status.current().last_resort {
                continue;
            }
            tracing::info!(
                "relays: the last resort came in; the account endpoint binds again, so no \
                 datagram queued for our dead relays holds up the relay that works"
            );
            policy.rebound(Instant::now());
            if let Some(revision) = self.rebind_network_on_last_resort().await {
                on_rebind(revision);
            }
            // What the restart published meanwhile belongs to this stretch.
            let current = statuses.borrow_and_update().clone();
            policy.observe(&current, Instant::now());
        }
    }

    /// Waits while the running account endpoint carries a call, a screen share or a file
    /// transfer on a direct path ([`wait_while_direct_live`]).
    async fn wait_for_direct_live_connections(&self) {
        if let Some(local) = self.running_endpoint_id().await {
            wait_while_direct_live(local).await;
        }
    }

    async fn running_endpoint_id(&self) -> Option<IrohEndpointId> {
        let identity = self.network.lock().await.running_identity()?;
        IrohEndpointId::from_bytes(identity.iroh_endpoint_id().as_bytes()).ok()
    }

    /// Restarts a running public network with its next start on the last resort, as a
    /// changed relay choice restarts it; the revision once it runs again, `None` when
    /// nothing restarted.
    async fn rebind_network_on_last_resort(&self) -> Option<u64> {
        let generation = {
            let _operation = self.operations.lock().await;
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
                || network.endpoint_mode() == hub_net::EndpointMode::LocalOnly
                || !network.is_running()
            {
                return None;
            }
            network.start_next_on_last_resort();
            let restarted = self
                .restart_network_for_settings(&mut network, generation)
                .await;
            if restarted {
                self.note_mailbox_applied(&network);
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

/// Waits while the endpoint `local` carries a call, a screen share or a file transfer on a
/// direct path, for those connections to close, and looks again; at once without one.
async fn wait_while_direct_live(local: IrohEndpointId) {
    loop {
        let live = hub_net::direct_live_connections(local);
        if live.is_empty() {
            return;
        }
        tracing::info!(
            connections = live.len(),
            "relays: the rebind waits for the calls and transfers on direct paths to end"
        );
        let closes: Vec<_> = live.iter().map(|handle| handle.closed()).collect();
        for closed in closes {
            closed.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_net::RelayChoice;

    use super::*;

    fn update(status: RelayRouteStatus, last_resort: bool) -> RelayStatusUpdate {
        RelayStatusUpdate {
            seq: 0,
            choice: RelayChoice::Default,
            status,
            last_resort,
        }
    }

    /// The last resort coming in rebinds once; the restart's own statuses, and the last
    /// resort staying, bring no second one.
    #[test]
    fn the_rebind_fires_once_when_the_last_resort_comes_in() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert!(!policy.observe(&update(RelayRouteStatus::Default, false), start));
        assert!(policy.observe(&update(RelayRouteStatus::Default, true), start));
        policy.rebound(start);
        // The restart: the network stops, starts again, and the last resort is back in.
        assert!(!policy.observe(&update(RelayRouteStatus::Off, false), start));
        assert!(!policy.observe(&update(RelayRouteStatus::Default, true), start));
        assert!(!policy.observe(&update(RelayRouteStatus::Default, true), start));
        assert!(policy.engaged());
    }

    /// A new stretch on the last resort rebinds again only once the gap has passed.
    #[test]
    fn rebinds_are_at_least_the_gap_apart() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert!(policy.observe(&update(RelayRouteStatus::Default, true), start));
        policy.rebound(start);
        // Ours come back, then fail again soon.
        assert!(!policy.observe(&update(RelayRouteStatus::Default, false), start));
        let soon = start + MIN_REBIND_GAP / 2;
        assert!(!policy.observe(&update(RelayRouteStatus::Default, true), soon));
        assert!(!policy.observe(&update(RelayRouteStatus::Default, false), soon));
        let later = start + MIN_REBIND_GAP;
        assert!(policy.observe(&update(RelayRouteStatus::Default, true), later));
    }

    /// A call on a direct path holds the rebind until it ends.
    #[tokio::test]
    async fn the_rebind_waits_while_a_direct_call_runs() {
        let bind = |key: u8| {
            hub_net::EndpointConfig::new(
                hub_net::IrohSecretKey::from_bytes(&[key; 32]),
                hub_net::EndpointMode::LocalOnly,
            )
            .bind()
        };
        let (caller, callee) = (bind(0xc1).await.unwrap(), bind(0xc2).await.unwrap());
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), wait_while_direct_live(caller.id())).await,
            Ok(()),
            "nothing runs: no wait"
        );
        let call = hub_net::HubProtocol::LiveAudio.alpn();
        callee.set_alpns(vec![call.to_vec()]);
        let accepted = {
            let callee = callee.clone();
            tokio::spawn(async move { callee.accept().await?.await.ok() })
        };
        let outgoing = caller.connect(callee.addr(), call).await.unwrap();
        let incoming = accepted.await.unwrap().unwrap();
        // The endpoint's hook observes the call just after its handshake.
        tokio::time::timeout(Duration::from_secs(5), async {
            while hub_net::direct_live_connections(caller.id()).is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the call is observed");

        let wait = tokio::spawn(wait_while_direct_live(caller.id()));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!wait.is_finished(), "the rebind waits while the call runs");
        outgoing.close(0u32.into(), b"hung up");
        tokio::time::timeout(Duration::from_secs(5), wait)
            .await
            .expect("the wait ends with the call")
            .unwrap();
        drop((outgoing, incoming));
        caller.close().await;
        callee.close().await;
    }
}
