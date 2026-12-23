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
//!   all: a stretch that starts within the gap waits for it to pass, then rebinds without
//!   any further status. The stretch ends when a running network settles on relays that
//!   work, not while the restart itself stops the network or connects again, and its end
//!   drops a rebind still waiting. A fallen-back network's next start keeps the endpoint
//!   off the custom relays until one connects (`hub_net::avoid_dead_custom_relays`).
//! - A call, screen share or file transfer on a direct path survives our relays' outage,
//!   and a rebind would break it: while one runs (`hub_net::direct_live_connections`), the
//!   rebind waits for those connections to close, then looks again. One on the dead relay
//!   is broken already and waits for nothing.
//! - The cause is logged once, and the caller shows one notice.

use std::time::Duration;

use hub_net::{IrohEndpointId, RelayRouteStatus, RelayStatusUpdate};
use tokio::{sync::watch, time::Instant};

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
    /// Whether the stretch that runs still waits for its rebind.
    pending: bool,
    last_rebind: Option<Instant>,
}

impl RebindPolicy {
    /// Takes `update`: a new stretch of dead relays waits for its rebind, and relays that
    /// work again end the stretch and drop the rebind it waits for.
    pub(crate) fn observe(&mut self, update: &RelayStatusUpdate) {
        match DeadRelays::of(update) {
            Some(dead) if self.dead != Some(dead) => {
                self.dead = Some(dead);
                self.pending = true;
            }
            // A stopping network clears the status, and a starting one connects first;
            // only a running one settled on relays that work ends the stretch.
            None if matches!(
                update.status,
                RelayRouteStatus::Default
                    | RelayRouteStatus::Custom { .. }
                    | RelayRouteStatus::Space { .. }
            ) =>
            {
                self.dead = None;
                self.pending = false;
            }
            _ => {}
        }
    }

    /// What to rebind for at `now`: the stretch that runs waits for its rebind and the gap
    /// since the last one has passed.
    pub(crate) fn due(&self, now: Instant) -> Option<DeadRelays> {
        self.dead
            .filter(|_| self.pending && self.deferred_until().is_none_or(|at| now >= at))
    }

    /// When the rebind the stretch waits for may run, while the gap since the last one
    /// holds it.
    pub(crate) fn deferred_until(&self) -> Option<Instant> {
        if !self.pending {
            return None;
        }
        self.last_rebind.map(|last| last + MIN_REBIND_GAP)
    }

    /// A rebind ran at `now`.
    pub(crate) fn rebound(&mut self, now: Instant) {
        self.last_rebind = Some(now);
        self.pending = false;
    }

    /// The stretch that runs gets no rebind: it was there before anyone watched, or
    /// nothing restarted for it.
    pub(crate) fn forgo(&mut self) {
        self.pending = false;
    }
}

impl DesktopState {
    /// Follows the relay status and rebinds the account endpoint once the last resort comes
    /// in (see the module doc), calling `on_rebind` with the revision after each rebind.
    /// Ends when the status publisher is gone.
    pub(crate) async fn run_last_resort_rebind(&self, on_rebind: impl FnMut(u64)) {
        follow_dead_relays(
            self.subscribe_relay_status(),
            move || self.wait_for_direct_live_connections(),
            move |dead| self.rebind_network_off(dead),
            on_rebind,
        )
        .await;
    }

    /// Waits while the running account endpoint carries a call, a screen share or a file
    /// transfer on a direct path ([`wait_while_direct_live`]).
    async fn wait_for_direct_live_connections(&self) {
        if let Some(local) = self.running_endpoint_id().await {
            wait_while_direct_live(local).await;
        }
    }

    /// Waits while the running account endpoint carries a call, a screen share or a file
    /// transfer on any path.
    pub(super) async fn wait_for_live_connections(&self) {
        if let Some(local) = self.running_endpoint_id().await {
            wait_while_live(|| hub_net::live_connections(local)).await;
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

/// [`DesktopState::run_last_resort_rebind`] over its seams: `direct_idle` waits while a call
/// or a transfer runs on a direct path, and `rebind` rebinds off the dead relays, with the
/// revision once the network runs again, `None` when nothing restarted.
async fn follow_dead_relays<Idle, Rebind>(
    mut statuses: watch::Receiver<RelayStatusUpdate>,
    direct_idle: impl Fn() -> Idle,
    mut rebind: impl FnMut(DeadRelays) -> Rebind,
    mut on_rebind: impl FnMut(u64),
) where
    Idle: Future<Output = ()>,
    Rebind: Future<Output = Option<u64>>,
{
    let mut policy = RebindPolicy::default();
    policy.observe(&statuses.borrow_and_update());
    policy.forgo();
    loop {
        let Some(dead) = policy.due(Instant::now()) else {
            let deferred = policy.deferred_until();
            tokio::select! {
                changed = statuses.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    policy.observe(&statuses.borrow_and_update());
                }
                () = tokio::time::sleep_until(deferred.unwrap_or_else(Instant::now)),
                    if deferred.is_some() => {}
            }
            continue;
        };
        direct_idle().await;
        // The stretch may have ended, or other relays died, while a call ran.
        policy.observe(&statuses.borrow_and_update());
        if policy.due(Instant::now()) != Some(dead) {
            continue;
        }
        tracing::info!(
            ?dead,
            "relays: ours are dead; the account endpoint binds again, so no datagram \
             queued for a dead relay holds up the relay that works"
        );
        match rebind(dead).await {
            Some(revision) => {
                policy.rebound(Instant::now());
                on_rebind(revision);
            }
            None => policy.forgo(),
        }
        // What the restart published meanwhile belongs to this stretch.
        policy.observe(&statuses.borrow_and_update());
    }
}

/// Waits while the endpoint `local` carries a call, a screen share or a file transfer on a
/// direct path, for those connections to close, and looks again; at once without one.
async fn wait_while_direct_live(local: IrohEndpointId) {
    wait_while_live(|| hub_net::direct_live_connections(local)).await;
}

/// Waits until `live` names no connection.
async fn wait_while_live(live: impl Fn() -> Vec<hub_net::WeakConnectionHandle>) {
    loop {
        let live = live();
        if live.is_empty() {
            return;
        }
        tracing::info!(
            connections = live.len(),
            "the rebind waits for the running calls and transfers to end"
        );
        let closes: Vec<_> = live.iter().map(|handle| handle.closed()).collect();
        for closed in closes {
            closed.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use hub_net::{RelayChoice, RelayStatusPublisher};
    use tokio::sync::mpsc::UnboundedReceiver;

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

    /// Gives `policy` the status `update` and says what is due at `now`.
    fn see(
        policy: &mut RebindPolicy,
        update: &RelayStatusUpdate,
        now: Instant,
    ) -> Option<DeadRelays> {
        policy.observe(update);
        policy.due(now)
    }

    /// The last resort coming in rebinds once; the restart's own statuses, and the last
    /// resort staying, bring no second one.
    #[test]
    fn the_rebind_fires_once_when_the_last_resort_comes_in() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert_eq!(
            see(
                &mut policy,
                &update(RelayRouteStatus::Default, false),
                start
            ),
            None
        );
        assert_eq!(
            see(&mut policy, &update(RelayRouteStatus::Default, true), start),
            Some(DeadRelays::Ours)
        );
        policy.rebound(start);
        // The restart: the network stops, starts again, and the last resort is back in.
        assert_eq!(
            see(&mut policy, &update(RelayRouteStatus::Off, false), start),
            None
        );
        assert_eq!(
            see(&mut policy, &update(RelayRouteStatus::Default, true), start),
            None
        );
        assert_eq!(
            see(
                &mut policy,
                &update(RelayRouteStatus::Default, true),
                start + MIN_REBIND_GAP
            ),
            None
        );
        assert_eq!(policy.dead, Some(DeadRelays::Ours));
    }

    /// The custom relays' fallback rebinds as the last resort does, and the last resort
    /// coming in soon after rebinds a second time only once the gap has passed.
    #[test]
    fn a_fallback_rebinds_once_and_the_gap_holds_after_it() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert_eq!(
            see(
                &mut policy,
                &update(RelayRouteStatus::FallbackConnecting, false),
                start
            ),
            None
        );
        assert_eq!(
            see(&mut policy, &update(fallen_back(), false), start),
            Some(DeadRelays::Custom)
        );
        policy.rebound(start);
        assert_eq!(
            see(&mut policy, &update(RelayRouteStatus::Off, false), start),
            None
        );
        assert_eq!(see(&mut policy, &update(fallen_back(), true), start), None);
        assert_eq!(policy.dead, Some(DeadRelays::Ours));
        assert_eq!(policy.deferred_until(), Some(start + MIN_REBIND_GAP));
        assert_eq!(policy.due(start + MIN_REBIND_GAP), Some(DeadRelays::Ours));
    }

    /// A restart off the dead custom relays connects again before it falls back again:
    /// the same stretch, with no rebind waiting, however long it lasts.
    #[test]
    fn a_restart_connecting_again_keeps_the_stretch() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert_eq!(
            see(&mut policy, &update(fallen_back(), false), start),
            Some(DeadRelays::Custom)
        );
        policy.rebound(start);
        for status in [
            RelayRouteStatus::Off,
            RelayRouteStatus::CustomConnecting,
            RelayRouteStatus::FallbackConnecting,
            fallen_back(),
        ] {
            assert_eq!(see(&mut policy, &update(status, false), start), None);
        }
        assert_eq!(policy.deferred_until(), None);
        assert_eq!(policy.due(start + MIN_REBIND_GAP * 3), None);
    }

    /// Only a rebind that ran starts the gap: one that restarted nothing leaves the next
    /// stretch free to rebind at once.
    #[test]
    fn a_rebind_that_restarted_nothing_starts_no_gap() {
        let start = Instant::now();
        let mut policy = RebindPolicy::default();
        assert_eq!(
            see(&mut policy, &update(RelayRouteStatus::Default, true), start),
            Some(DeadRelays::Ours)
        );
        policy.forgo();
        assert_eq!(policy.due(start), None);
        assert_eq!(
            see(
                &mut policy,
                &update(RelayRouteStatus::Default, false),
                start
            ),
            None
        );
        assert_eq!(
            see(&mut policy, &update(RelayRouteStatus::Default, true), start),
            Some(DeadRelays::Ours)
        );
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
        assert!(see(&mut policy, &update(RelayRouteStatus::Default, true), start).is_some());
        policy.rebound(start);
        // Ours come back, then fail again soon.
        assert!(
            see(
                &mut policy,
                &update(RelayRouteStatus::Default, false),
                start
            )
            .is_none()
        );
        let soon = start + MIN_REBIND_GAP / 2;
        assert!(see(&mut policy, &update(RelayRouteStatus::Default, true), soon).is_none());
        assert!(see(&mut policy, &update(RelayRouteStatus::Default, false), soon).is_none());
        let later = start + MIN_REBIND_GAP;
        assert!(see(&mut policy, &update(RelayRouteStatus::Default, true), later).is_some());
    }

    /// Runs [`follow_dead_relays`] on `statuses`, a call holding its rebinds while `calls`
    /// says one runs; what each rebind was for.
    fn follow(
        statuses: &RelayStatusPublisher,
        calls: watch::Receiver<bool>,
    ) -> UnboundedReceiver<DeadRelays> {
        let (rebinds, rebound) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(follow_dead_relays(
            statuses.subscribe(),
            move || {
                let mut calls = calls.clone();
                async move {
                    let _ = calls.wait_for(|running| !running).await;
                }
            },
            move |dead| {
                let _ = rebinds.send(dead);
                std::future::ready(Some(1))
            },
            |_| {},
        ));
        rebound
    }

    /// Lets the follower take what was published.
    async fn settle() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }

    /// Ours die and the follower rebinds, they come back, and they die again half a gap
    /// after the rebind, for good; when the rebind ran.
    async fn second_outage_in_the_gap(
        statuses: &RelayStatusPublisher,
        rebinds: &mut UnboundedReceiver<DeadRelays>,
    ) -> Instant {
        settle().await;
        statuses.set_last_resort(true);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), rebinds.recv()).await,
            Ok(Some(DeadRelays::Ours))
        );
        let rebound = Instant::now();
        statuses.set_last_resort(false);
        settle().await;
        tokio::time::sleep_until(rebound + MIN_REBIND_GAP / 2).await;
        statuses.set_last_resort(true);
        settle().await;
        rebound
    }

    fn running_on_defaults() -> RelayStatusPublisher {
        let statuses = RelayStatusPublisher::default();
        statuses.publish(&RelayChoice::Default, RelayRouteStatus::Default);
        statuses
    }

    /// A second outage within the gap rebinds once the gap has passed, with no status
    /// after it, and only once.
    #[tokio::test(start_paused = true)]
    async fn a_second_outage_in_the_gap_rebinds_once_the_gap_has_passed() {
        let statuses = running_on_defaults();
        let (_call, calls) = watch::channel(false);
        let mut rebinds = follow(&statuses, calls);
        let rebound = second_outage_in_the_gap(&statuses, &mut rebinds).await;
        let seq = statuses.current().seq;
        assert_eq!(
            tokio::time::timeout(MIN_REBIND_GAP, rebinds.recv()).await,
            Ok(Some(DeadRelays::Ours))
        );
        assert!(Instant::now() >= rebound + MIN_REBIND_GAP);
        assert_eq!(statuses.current().seq, seq, "no status brought the rebind");
        assert!(
            tokio::time::timeout(MIN_REBIND_GAP * 3, rebinds.recv())
                .await
                .is_err(),
            "one rebind for the stretch"
        );
    }

    /// Ours coming back within the gap drop the rebind the second outage waits for.
    #[tokio::test(start_paused = true)]
    async fn a_recovery_in_the_gap_drops_the_waiting_rebind() {
        let statuses = running_on_defaults();
        let (_call, calls) = watch::channel(false);
        let mut rebinds = follow(&statuses, calls);
        second_outage_in_the_gap(&statuses, &mut rebinds).await;
        statuses.set_last_resort(false);
        assert!(
            tokio::time::timeout(MIN_REBIND_GAP * 3, rebinds.recv())
                .await
                .is_err()
        );
    }

    /// A call on a direct path holds the rebind that waited for the gap until it ends.
    #[tokio::test(start_paused = true)]
    async fn a_call_holds_the_waiting_rebind_past_the_gap() {
        let statuses = running_on_defaults();
        let (call, calls) = watch::channel(false);
        let mut rebinds = follow(&statuses, calls);
        second_outage_in_the_gap(&statuses, &mut rebinds).await;
        call.send_replace(true);
        assert!(
            tokio::time::timeout(MIN_REBIND_GAP * 2, rebinds.recv())
                .await
                .is_err(),
            "the call holds the rebind"
        );
        call.send_replace(false);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), rebinds.recv()).await,
            Ok(Some(DeadRelays::Ours))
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
