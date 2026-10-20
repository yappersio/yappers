//! Wave R3: one rebind of the account endpoint once the relays of last resort come in, or
//! once the custom relays' fallback dropped them.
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
//! - At most one rebind per stretch of dead relays ([`DeadRelays`]: ours on the last
//!   resort, or the custom ones fallen back), and at most one per [`MIN_REBIND_GAP`] in
//!   all. The stretch ends when a running network reports neither, not while the restart
//!   itself stops the network. A fallen-back network's next start keeps the endpoint off
//!   the custom relays until one connects (`hub_net::avoid_dead_custom_relays`).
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

/// Which of our relays the status says are dead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeadRelays {
    /// The last resort stands in for all of ours.
    Ours,
    /// The custom relays' fallback dropped them for the defaults.
    Custom,
    /// Both preferred tiers failed; the operator's relays are in use.
    Preferred,
}

impl DeadRelays {
    /// What `update` says is dead, if anything.
    pub(crate) fn of(update: &RelayStatusUpdate) -> Option<Self> {
        if update.last_resort {
            Some(Self::Ours)
        } else if matches!(update.status, RelayRouteStatus::FallenBack { .. }) {
            Some(
                if matches!(update.choice, hub_net::RelayChoice::Space { .. }) {
                    Self::Preferred
                } else {
                    Self::Custom
                },
            )
        } else if matches!(update.status, RelayRouteStatus::Space { .. })
            && matches!(
                update.choice,
                hub_net::RelayChoice::Space {
                    custom: Some(_),
                    ..
                }
            )
        {
            Some(Self::Custom)
        } else {
            None
        }
    }
}

/// When dead relays call for a rebind (see the module doc). Pure: the caller feeds it the
/// relay status and the clock.
#[derive(Debug, Default)]
pub(crate) struct RebindPolicy {
    /// What is dead in the stretch that runs, as far as the statuses seen tell.
    dead: Option<DeadRelays>,
    last_rebind: Option<Instant>,
}

impl RebindPolicy {
    /// Takes `update`; what to rebind for when it starts a stretch of dead relays and a
    /// rebind is due.
    pub(crate) fn observe(
        &mut self,
        update: &RelayStatusUpdate,
        now: Instant,
    ) -> Option<DeadRelays> {
        match (self.dead, DeadRelays::of(update)) {
            (seen, Some(dead)) if seen != Some(dead) => {
                self.dead = Some(dead);
                self.gap_passed(now).then_some(dead)
            }
            // A stopping network clears the status; only a running one ends the stretch.
            (Some(_), None)
                if !matches!(
                    update.status,
                    RelayRouteStatus::Off | RelayRouteStatus::SpaceConnecting
                ) =>
            {
                self.dead = None;
                None
            }
            _ => None,
        }
    }

    /// What is dead in the stretch that runs, as far as the statuses seen tell.
    pub(crate) const fn dead(&self) -> Option<DeadRelays> {
        self.dead
    }

    /// A rebind ran at `now`.
    pub(crate) fn rebound(&mut self, now: Instant) {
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
            let Some(dead) = policy.observe(&update, Instant::now()) else {
                continue;
            };
            self.wait_for_direct_live_connections().await;
            // The stretch may have ended while a call ran.
            if policy.dead() != Some(dead)
                || DeadRelays::of(&self.relay_status.current()) != Some(dead)
            {
                continue;
            }
            tracing::info!(
                ?dead,
                "relays: ours are dead; the account endpoint binds again, so no datagram \
                 queued for a dead relay holds up the relay that works"
            );
            policy.rebound(Instant::now());
            if let Some(revision) = self.rebind_network_off(dead).await {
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

    /// Restarts a running public network with its next start off the `dead` relays (on the
    /// last resort for ours), as a changed relay choice restarts it; the revision once it
    /// runs again, `None` when nothing restarted.
    async fn rebind_network_off(&self, dead: DeadRelays) -> Option<u64> {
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
            match dead {
                DeadRelays::Ours => network.start_next_on_last_resort(),
                DeadRelays::Custom => network.start_next_off_custom_relays(),
                DeadRelays::Preferred => network.start_next_off_preferred_relays(
                    self.relay_status.current().choice.space_urls().to_vec(),
                ),
            }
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

    fn fallen_back() -> RelayRouteStatus {
        RelayRouteStatus::FallenBack {
            home: "https://eu-1.relay.yappers.io".parse().unwrap(),
        }
    }

    /// The last resort coming in rebinds once; the restart's own statuses, and the last
    /// resort staying, bring no second one.
    #[test]
    fn the_rebind_fires_once_when_the_last_resort_comes_in() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert_eq!(
            policy.observe(&update(RelayRouteStatus::Default, false), start),
            None
        );
        assert_eq!(
            policy.observe(&update(RelayRouteStatus::Default, true), start),
            Some(DeadRelays::Ours)
        );
        policy.rebound(start);
        // The restart: the network stops, starts again, and the last resort is back in.
        assert_eq!(
            policy.observe(&update(RelayRouteStatus::Off, false), start),
            None
        );
        assert_eq!(
            policy.observe(&update(RelayRouteStatus::Default, true), start),
            None
        );
        assert_eq!(
            policy.observe(&update(RelayRouteStatus::Default, true), start),
            None
        );
        assert_eq!(policy.dead(), Some(DeadRelays::Ours));
    }

    /// The custom relays' fallback rebinds as the last resort does, and the last resort
    /// coming in soon after rebinds no second time.
    #[test]
    fn a_fallback_rebinds_once_and_the_gap_holds_after_it() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert_eq!(
            policy.observe(&update(RelayRouteStatus::FallbackConnecting, false), start),
            None
        );
        assert_eq!(
            policy.observe(&update(fallen_back(), false), start),
            Some(DeadRelays::Custom)
        );
        policy.rebound(start);
        assert_eq!(
            policy.observe(&update(RelayRouteStatus::Off, false), start),
            None
        );
        assert_eq!(policy.observe(&update(fallen_back(), true), start), None);
        assert_eq!(policy.dead(), Some(DeadRelays::Ours));
    }

    #[test]
    fn space_relay_fallback_rebinds_only_the_failed_tiers() {
        let mut state = update(fallen_back(), false);
        state.choice =
            RelayChoice::Default.with_space_relays(["https://space.example/".parse().unwrap()]);
        assert_eq!(DeadRelays::of(&state), Some(DeadRelays::Preferred));
        state.status = RelayRouteStatus::Space {
            home: state.choice.space_urls()[0].clone(),
        };
        assert_eq!(DeadRelays::of(&state), None);
        state.choice =
            RelayChoice::Custom(hub_net::CustomRelays::parse(&["https://own.example/"]).unwrap())
                .with_space_relays(state.choice.space_urls().to_vec());
        assert_eq!(DeadRelays::of(&state), Some(DeadRelays::Custom));
    }

    /// A new stretch of dead relays rebinds again only once the gap has passed.
    #[test]
    fn rebinds_are_at_least_the_gap_apart() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert!(
            policy
                .observe(&update(RelayRouteStatus::Default, true), start)
                .is_some()
        );
        policy.rebound(start);
        // Ours come back, then fail again soon.
        assert!(
            policy
                .observe(&update(RelayRouteStatus::Default, false), start)
                .is_none()
        );
        let soon = start + MIN_REBIND_GAP / 2;
        assert!(
            policy
                .observe(&update(RelayRouteStatus::Default, true), soon)
                .is_none()
        );
        assert!(
            policy
                .observe(&update(RelayRouteStatus::Default, false), soon)
                .is_none()
        );
        let later = start + MIN_REBIND_GAP;
        assert!(
            policy
                .observe(&update(RelayRouteStatus::Default, true), later)
                .is_some()
        );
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
