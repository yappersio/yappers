//! The relays of last resort (Wave R3): n0's public relays
//! ([`super::last_resort_relay_map`]) while none of ours connects, on a public endpoint
//! alone. Privacy mode never takes them ([`super::last_resort_allowed`], R7-4): with none of
//! its own relays reachable it stays unreachable, as any endpoint without a relay is.
//!
//! [`LastResortMachine`] is pure; a thin driver feeds it the endpoint's home relay and
//! carries its actions out. It works beside the custom-relay fallback (`fallback`), which
//! only ever adds and removes our relays and the custom ones, never n0's.
//!
//! ## Rules
//!
//! - *Watching*: while a relay is connected, nothing happens. Once none has been for
//!   [`LastResortTimings::grace`], our relays (the custom ones and the defaults) are probed
//!   from a throwaway endpoint.
//! - An answer means our relays work and the trouble is this device's own (no network
//!   yet): it keeps watching, and waits the grace again. No answer adds n0's relays: *in
//!   use*, reported as `last_resort`.
//! - *In use*: our relays are probed again after `probe_initial`, doubling after every
//!   failed probe up to `probe_max`. An answer, or one of our relays becoming the connected
//!   home relay, takes n0's relays out again and goes back to watching. Our relays never
//!   leave the map, so iroh's latency election can pick one the moment it is back.
//! - The wait between probes starts over only once one of our relays stayed connected for
//!   `stable_reset`, so a flapping relay brings n0 in ever less often.
//! - n0 is never added while a probe of ours answers, and never stays once one does.

use std::{collections::BTreeSet, pin::Pin, time::Duration};

use iroh::{Endpoint, RelayMap, RelayUrl, Watcher};
use tokio::{
    sync::oneshot,
    task::{JoinError, JoinHandle},
    time::Instant,
};

use super::{RelayStatusPublisher, RelayTls, probe_any};

/// The last resort's waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastResortTimings {
    /// How long no relay may be connected before our relays are probed.
    pub grace: Duration,
    /// How long one probe of our relays waits for an answer.
    pub probe_timeout: Duration,
    /// The first wait between probes while n0's relays stand in.
    pub probe_initial: Duration,
    /// The longest wait between probes.
    pub probe_max: Duration,
    /// How long one of our relays must stay connected before the waits start over.
    pub stable_reset: Duration,
}

impl Default for LastResortTimings {
    fn default() -> Self {
        Self {
            grace: Duration::from_secs(45),
            probe_timeout: Duration::from_secs(10),
            probe_initial: Duration::from_secs(60),
            probe_max: Duration::from_secs(10 * 60),
            stable_reset: Duration::from_secs(10 * 60),
        }
    }
}

/// Follows `endpoint`, bound in `mode`, whose own relays are `ours` (the custom ones and the
/// defaults), and adds the `last_resort` relays while none of ours connects (see the module
/// doc), publishing whether they stand in to `status`. `engaged` starts with them in at
/// once, as on an endpoint bound again because they came in ([`avoid_dead_relays`]); our
/// relays are then probed after `probe_initial`. In a mode that takes no last resort
/// ([`super::last_resort_allowed`], privacy mode) the task does nothing, `engaged` or not,
/// beyond reporting that no last resort stands in, whatever an earlier runtime left.
/// Must be called within a Tokio runtime; the returned task is aborted when dropped.
pub fn spawn_last_resort(
    endpoint: Endpoint,
    mode: crate::EndpointMode,
    ours: Vec<RelayUrl>,
    last_resort: RelayMap,
    timings: LastResortTimings,
    status: RelayStatusPublisher,
    engaged: bool,
) -> LastResortTask {
    if !super::last_resort_allowed(mode) {
        status.set_last_resort(false);
        return LastResortTask {
            stop: None,
            task: None,
        };
    }
    if engaged {
        avoid_dead_relays(endpoint.id(), &ours, &last_resort);
        // Reported at once, so the restart reads as one stretch on the last resort.
        status.set_last_resort(true);
    }
    let (stop, stopped) = oneshot::channel();
    let driver = Driver {
        endpoint,
        ours,
        last_resort,
        timings,
        status,
        tls: RelayTls::PLATFORM,
        engaged,
    };
    LastResortTask {
        stop: Some(stop),
        task: Some(tokio::spawn(driver.run(stopped))),
    }
}

/// Keeps the endpoint `local` off `ours` from now on (`super::unreachable`), as the last
/// resort does once it comes in, except for any of them that is also a relay of
/// `last_resort`. An endpoint bound again because the last resort came in calls this
/// before anything dials, so no dial of its own queues datagrams for a dead relay.
pub fn avoid_dead_relays(local: iroh::EndpointId, ours: &[RelayUrl], last_resort: &RelayMap) {
    super::unreachable::set_unreachable(
        local,
        super::unreachable::DeadBy::LastResort,
        ours.iter()
            .filter(|url| !last_resort.contains(url))
            .cloned(),
    );
}

/// The running last-resort monitor, owned by whoever owns its endpoint.
#[derive(Debug)]
pub struct LastResortTask {
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl LastResortTask {
    /// Stops the monitor and waits until it has; an error means it panicked.
    pub async fn shutdown(mut self) -> Result<(), JoinError> {
        drop(self.stop.take());
        match self.task.take() {
            Some(task) => task.await,
            None => Ok(()),
        }
    }
}

impl Drop for LastResortTask {
    fn drop(&mut self) {
        if let Some(task) = self.task.as_ref() {
            task.abort();
        }
    }
}

struct Driver {
    endpoint: Endpoint,
    ours: Vec<RelayUrl>,
    last_resort: RelayMap,
    timings: LastResortTimings,
    status: RelayStatusPublisher,
    tls: RelayTls,
    engaged: bool,
}

impl Driver {
    async fn run(self, mut stopped: oneshot::Receiver<()>) {
        let ours = self.ours.iter().cloned().collect();
        let (mut machine, mut actions) = if self.engaged {
            LastResortMachine::engaged(ours, self.timings, Instant::now())
        } else {
            (
                LastResortMachine::new(ours, self.timings, Instant::now()),
                Vec::new(),
            )
        };
        let mut watcher = self.endpoint.home_relay_status();
        let closed = self.endpoint.closed();
        tokio::pin!(closed);
        let mut probe: Option<Pin<Box<dyn Future<Output = bool> + Send>>> = None;
        actions.extend(machine.observe(Instant::now(), connected(&watcher.get())));
        loop {
            for action in std::mem::take(&mut actions) {
                tracing::info!(?action, "last resort");
                match action {
                    Action::AddLastResort => {
                        for config in self.last_resort.relays::<Vec<_>>() {
                            // Test-only: the swarm's direct path mode adds no relay.
                            #[cfg(feature = "swarm-hooks")]
                            if !crate::swarm_hooks::relays_allowed() {
                                continue;
                            }
                            self.endpoint.insert_relay(config.url.clone(), config).await;
                        }
                        // A probe found ours dead: no path over them may hold up the
                        // relay sends over the last resort (`super::unreachable`).
                        avoid_dead_relays(self.endpoint.id(), &self.ours, &self.last_resort);
                        self.status.set_last_resort(true);
                    }
                    Action::RemoveLastResort => {
                        for url in self.last_resort.urls::<Vec<_>>() {
                            if !self.ours.contains(&url) {
                                self.endpoint.remove_relay(&url).await;
                            }
                        }
                        super::unreachable::clear_unreachable(
                            self.endpoint.id(),
                            super::unreachable::DeadBy::LastResort,
                        );
                        self.status.set_last_resort(false);
                    }
                    Action::Probe => {
                        probe = Some(Box::pin(probe_any(
                            self.ours.clone(),
                            self.timings.probe_timeout,
                            self.tls,
                        )));
                    }
                    Action::CancelProbe => probe = None,
                }
            }
            let deadline = machine.deadline();
            actions = tokio::select! {
                biased;
                _ = &mut stopped => break,
                () = &mut closed => break,
                update = watcher.updated() => match update {
                    Ok(statuses) => {
                        tracing::debug!(?statuses, "last resort: the home relays changed");
                        machine.observe(Instant::now(), connected(&statuses))
                    }
                    Err(_) => break,
                },
                () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)),
                    if deadline.is_some() => machine.tick(Instant::now()),
                answered = async { probe.as_mut().expect("a probe runs").as_mut().await },
                    if probe.is_some() =>
                {
                    tracing::info!(answered, "last resort: a probe of our relays ended");
                    probe = None;
                    machine.probe_finished(Instant::now(), answered)
                }
            };
        }
        super::unreachable::clear_unreachable(
            self.endpoint.id(),
            super::unreachable::DeadBy::LastResort,
        );
    }
}

/// The connected home relay among `statuses`, if any.
pub(super) fn connected(statuses: &[iroh::endpoint::RelayStatus]) -> Option<RelayUrl> {
    statuses
        .iter()
        .find(|status| status.is_connected())
        .map(|status| status.url().clone())
}

/// What the machine asks its driver to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    AddLastResort,
    RemoveLastResort,
    /// Probe our relays and report with [`LastResortMachine::probe_finished`].
    Probe,
    /// Drop the probe that runs; its result no longer matters.
    CancelProbe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Our relays are the map's; `unconnected_since` while none is connected.
    Watching { unconnected_since: Option<Instant> },
    /// No relay for the grace: our relays are being probed.
    Probing,
    /// n0's relays stand in; `next_probe` is `None` while a probe runs.
    InUse { next_probe: Option<Instant> },
}

/// The rules of the module doc, with no I/O and no clock of its own.
struct LastResortMachine {
    ours: BTreeSet<RelayUrl>,
    timings: LastResortTimings,
    phase: Phase,
    /// The wait before the next probe while n0 stands in.
    wait: Duration,
    /// Since when one of our relays is the connected home relay.
    ours_since: Option<Instant>,
}

impl LastResortMachine {
    fn new(ours: BTreeSet<RelayUrl>, timings: LastResortTimings, now: Instant) -> Self {
        Self {
            ours,
            timings,
            phase: Phase::Watching {
                unconnected_since: Some(now),
            },
            wait: timings.probe_initial,
            ours_since: None,
        }
    }

    /// A machine that starts with the last resort in, as after the probe that brought it
    /// in: our relays are probed again after the first wait. Its first action brings the
    /// last resort in.
    fn engaged(
        ours: BTreeSet<RelayUrl>,
        timings: LastResortTimings,
        now: Instant,
    ) -> (Self, Vec<Action>) {
        let mut machine = Self::new(ours, timings, now);
        let wait = machine.next_wait();
        machine.phase = Phase::InUse {
            next_probe: Some(now + wait),
        };
        (machine, vec![Action::AddLastResort])
    }

    /// When [`Self::tick`] next has something to do.
    fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Watching { unconnected_since } => {
                unconnected_since.map(|since| since + self.timings.grace)
            }
            Phase::Probing => None,
            Phase::InUse { next_probe } => next_probe,
        }
    }

    /// Whether the relays of last resort stand in.
    #[cfg(test)]
    fn in_use(&self) -> bool {
        matches!(self.phase, Phase::InUse { .. })
    }

    /// The connected home relay is now `home`.
    fn observe(&mut self, now: Instant, home: Option<RelayUrl>) -> Vec<Action> {
        let ours = home.as_ref().is_some_and(|url| self.ours.contains(url));
        if ours {
            let since = *self.ours_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= self.timings.stable_reset {
                self.wait = self.timings.probe_initial;
            }
        } else {
            self.ours_since = None;
        }
        match self.phase {
            // A relay that keeps reconnecting and failing reports again and again: the
            // grace runs from the first time none was connected.
            Phase::Watching { unconnected_since } => {
                self.phase = Phase::Watching {
                    unconnected_since: if home.is_some() {
                        None
                    } else {
                        unconnected_since.or(Some(now))
                    },
                };
                Vec::new()
            }
            // A relay connected while ours were being probed: no last resort.
            Phase::Probing if home.is_some() => {
                self.phase = Phase::Watching {
                    unconnected_since: None,
                };
                vec![Action::CancelProbe]
            }
            Phase::Probing => Vec::new(),
            // One of ours is back as the home relay: n0 leaves.
            Phase::InUse { .. } if ours => {
                self.phase = Phase::Watching {
                    unconnected_since: None,
                };
                vec![Action::CancelProbe, Action::RemoveLastResort]
            }
            Phase::InUse { .. } => Vec::new(),
        }
    }

    /// The deadline passed.
    fn tick(&mut self, now: Instant) -> Vec<Action> {
        match self.phase {
            Phase::Watching {
                unconnected_since: Some(since),
            } if now >= since + self.timings.grace => {
                self.phase = Phase::Probing;
                vec![Action::Probe]
            }
            Phase::InUse {
                next_probe: Some(due),
            } if now >= due => {
                self.phase = Phase::InUse { next_probe: None };
                vec![Action::Probe]
            }
            _ => Vec::new(),
        }
    }

    /// A probe of our relays finished; `answered` when one of them answered.
    fn probe_finished(&mut self, now: Instant, answered: bool) -> Vec<Action> {
        match (self.phase, answered) {
            // Ours work: the trouble is this device's own. Watch again.
            (Phase::Probing, true) => {
                self.phase = Phase::Watching {
                    unconnected_since: Some(now),
                };
                Vec::new()
            }
            (Phase::Probing, false) => {
                let wait = self.next_wait();
                self.phase = Phase::InUse {
                    next_probe: Some(now + wait),
                };
                vec![Action::AddLastResort]
            }
            (Phase::InUse { next_probe: None }, true) => {
                self.phase = Phase::Watching {
                    unconnected_since: None,
                };
                vec![Action::RemoveLastResort]
            }
            (Phase::InUse { next_probe: None }, false) => {
                let wait = self.next_wait();
                self.phase = Phase::InUse {
                    next_probe: Some(now + wait),
                };
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// The wait before the next probe, doubling the one after it.
    fn next_wait(&mut self) -> Duration {
        let wait = self.wait.min(self.timings.probe_max);
        self.wait = wait.saturating_mul(2).min(self.timings.probe_max);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> RelayUrl {
        text.parse().unwrap()
    }

    fn machine(now: Instant) -> LastResortMachine {
        LastResortMachine::new(
            [
                url("https://eu-1.example.org"),
                url("https://us-1.example.org"),
            ]
            .into_iter()
            .collect(),
            LastResortTimings::default(),
            now,
        )
    }

    /// No relay for the grace and a silent probe of ours: n0 comes in; a probe that
    /// answers later takes it out.
    #[test]
    fn n0_comes_in_only_after_the_grace_and_a_failed_probe_and_leaves_on_an_answer() {
        let start = Instant::now();
        let timings = LastResortTimings::default();
        let mut machine = machine(start);
        assert!(machine.tick(start + timings.grace / 2).is_empty());
        assert_eq!(machine.tick(start + timings.grace), vec![Action::Probe]);
        assert_eq!(
            machine.probe_finished(start + timings.grace, false),
            vec![Action::AddLastResort]
        );
        assert!(machine.in_use());
        let due = machine.deadline().unwrap();
        assert_eq!(due, start + timings.grace + timings.probe_initial);
        assert_eq!(machine.tick(due), vec![Action::Probe]);
        assert!(machine.probe_finished(due, false).is_empty());
        // The wait doubled.
        assert_eq!(machine.deadline(), Some(due + timings.probe_initial * 2));
        let next = machine.deadline().unwrap();
        machine.tick(next);
        assert_eq!(
            machine.probe_finished(next, true),
            vec![Action::RemoveLastResort]
        );
        assert!(!machine.in_use());
    }

    /// A relay that keeps reconnecting reports "not connected" again and again; the
    /// grace still runs from the first report.
    #[test]
    fn an_engaged_start_brings_n0_in_at_once_and_probes_ours_after_the_first_wait() {
        let start = Instant::now();
        let timings = LastResortTimings::default();
        let (mut machine, actions) = LastResortMachine::engaged(
            [url("https://eu-1.relay.yappers.io")].into(),
            timings,
            start,
        );
        assert_eq!(actions, vec![Action::AddLastResort]);
        assert!(machine.in_use());
        assert_eq!(machine.deadline(), Some(start + timings.probe_initial));
        // n0 as the home relay keeps it in; nothing happens before the probe.
        assert!(
            machine
                .observe(start, Some(url("https://use1-1.relay.n0.iroh.link")))
                .is_empty()
        );
        assert_eq!(
            machine.tick(start + timings.probe_initial),
            vec![Action::Probe]
        );
        assert_eq!(
            machine.probe_finished(start + timings.probe_initial, true),
            vec![Action::RemoveLastResort]
        );
    }

    #[test]
    fn repeated_reports_do_not_restart_the_grace() {
        let start = Instant::now();
        let grace = LastResortTimings::default().grace;
        let mut machine = machine(start);
        machine.observe(start, Some(url("https://eu-1.example.org")));
        machine.observe(start + Duration::from_secs(1), None);
        for second in 2..60 {
            machine.observe(start + Duration::from_secs(second), None);
        }
        assert_eq!(
            machine.deadline(),
            Some(start + Duration::from_secs(1) + grace)
        );
    }

    /// A probe of ours that answers keeps n0 out: the device itself was offline.
    #[test]
    fn an_offline_device_never_brings_n0_in_while_ours_answer() {
        let start = Instant::now();
        let grace = LastResortTimings::default().grace;
        let mut machine = machine(start);
        machine.tick(start + grace);
        assert!(machine.probe_finished(start + grace, true).is_empty());
        assert!(!machine.in_use());
        assert_eq!(machine.deadline(), Some(start + grace + grace));
    }

    /// A relay that connects while ours are probed cancels the probe; one of ours that
    /// becomes the home relay while n0 stands in takes n0 out at once.
    #[test]
    fn a_connected_relay_of_ours_ends_the_last_resort() {
        let start = Instant::now();
        let grace = LastResortTimings::default().grace;
        let mut machine = machine(start);
        machine.tick(start + grace);
        assert_eq!(
            machine.observe(start + grace, Some(url("https://eu-1.example.org"))),
            vec![Action::CancelProbe]
        );
        assert_eq!(machine.deadline(), None);

        machine.observe(start + grace * 2, None);
        machine.tick(start + grace * 3);
        machine.probe_finished(start + grace * 3, false);
        assert!(machine.in_use());
        // n0's own relay as home keeps the last resort.
        assert!(
            machine
                .observe(start + grace * 3, Some(url("https://n0.example.org")))
                .is_empty()
        );
        assert_eq!(
            machine.observe(start + grace * 4, Some(url("https://us-1.example.org"))),
            vec![Action::CancelProbe, Action::RemoveLastResort]
        );
        assert!(!machine.in_use());
    }

    /// An endpoint bound in `mode` on `ours`, a relay nothing serves, and its last-resort
    /// monitor with `stand_in` in n0's place, so nothing here reaches n0.
    async fn monitored(
        key: u8,
        mode: crate::EndpointMode,
        ours: &RelayUrl,
        stand_in: &RelayUrl,
    ) -> (Endpoint, RelayStatusPublisher, LastResortTask) {
        let endpoint = crate::EndpointConfig::new(iroh::SecretKey::from_bytes(&[key; 32]), mode)
            .relays(crate::RelayChoice::Custom(
                crate::CustomRelays::parse(&[ours.as_str()]).unwrap(),
            ))
            .test_pkarr_relays(Vec::new())
            .bind()
            .await
            .unwrap();
        let status = RelayStatusPublisher::default();
        let timings = LastResortTimings {
            grace: Duration::from_millis(100),
            probe_timeout: Duration::from_millis(300),
            ..LastResortTimings::default()
        };
        let task = spawn_last_resort(
            endpoint.clone(),
            mode,
            vec![ours.clone()],
            RelayMap::from_iter([stand_in.clone()]),
            timings,
            status.clone(),
            false,
        );
        (endpoint, status, task)
    }

    /// R7-4 (owner decision 2026-10-30): with none of its relays reachable, a privacy
    /// endpoint never takes the last resort, nor trusts n0's relays, not even when started
    /// on it; it stays unreachable. A public endpoint still falls back as before.
    #[tokio::test]
    async fn a_privacy_endpoint_without_a_reachable_relay_never_takes_the_last_resort() {
        use crate::relays::{n0_relay_map, trusted::is_trusted, unreachable::is_unreachable};
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let ours = url(&format!("https://127.0.0.1:{port}"));
        let stand_in = url("https://last-resort.invalid");
        let (public, public_status, public_monitor) =
            monitored(0x8b, crate::EndpointMode::Public, &ours, &stand_in).await;
        let (private, private_status, private_monitor) =
            monitored(0x8c, crate::EndpointMode::RelayOnly, &ours, &stand_in).await;
        tokio::time::timeout(
            Duration::from_secs(20),
            public_status
                .subscribe()
                .wait_for(|update| update.last_resort),
        )
        .await
        .expect("the public endpoint falls back in time")
        .unwrap();
        assert!(public.remove_relay(&stand_in).await.is_some());

        // Over the same stretch the privacy endpoint's monitor did nothing, and one started
        // on the last resort does nothing either, but clear a flag an earlier runtime left.
        assert!(!private_status.current().last_resort);
        private_status.set_last_resort(true);
        let restarted = spawn_last_resort(
            private.clone(),
            crate::EndpointMode::RelayOnly,
            vec![ours.clone()],
            RelayMap::from_iter([stand_in.clone()]),
            LastResortTimings::default(),
            private_status.clone(),
            true,
        );
        assert!(!private_status.current().last_resort);
        assert!(private.remove_relay(&stand_in).await.is_none());
        assert!(!is_unreachable(private.id(), &ours));
        for n0 in n0_relay_map().urls::<Vec<_>>() {
            assert!(!is_trusted(private.id(), &n0));
        }
        for monitor in [public_monitor, private_monitor, restarted] {
            monitor.shutdown().await.unwrap();
        }
        public.close().await;
        private.close().await;
    }
}
