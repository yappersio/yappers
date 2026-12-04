//! The fallback monitor: [`FallbackMachine`], a pure state machine that turns
//! home relay observations, deadlines and probe results into actions, and a
//! thin driver that feeds it from the endpoint and carries its actions out.
//!
//! ## Rules
//!
//! - "Custom connected" is a connected home relay that is one of the custom
//!   relays.
//! - The monitor starts in *custom connecting* with the grace timer running;
//!   a connected custom relay makes it *custom*.
//! - No connected custom relay for the grace, at start or after one dropped,
//!   puts the default relays in the custom ones' place: every default relay
//!   is added to the endpoint's relay map, then every custom relay is
//!   removed. iroh elects the home relay by probe latency alone, so a custom
//!   relay that answers its latency probes but refuses relay connections
//!   would otherwise keep winning the election with no working relay: this
//!   is *fallback connecting*. Without any default relay the custom relays
//!   stay, so the map is never empty.
//! - Once a relay is the connected home relay again, the custom relays are
//!   probed at once, before anyone is told. An answer means the outage was
//!   this device's own: the custom relays come back, then the defaults leave,
//!   and the monitor is *custom connecting*, never having reported a
//!   fallback. No answer makes it *fallen back*.
//! - While no relay connects at all (the default relays blocked, or no
//!   network yet), *fallback connecting* probes the custom relays on its own
//!   schedule, `probe_initial` doubling up to `probe_max`, since a custom
//!   relay out of the map can come back only through a probe. A failed probe
//!   with no relay connected only reschedules: nothing is reported until a
//!   relay connects.
//! - Fallen back, it probes again after a wait that starts at
//!   `probe_initial` and doubles after every failed scheduled probe up to
//!   `probe_max`; an answer brings the custom relays back as above. Recovery
//!   comes from probes alone.
//! - Losing the default home relay while fallen back keeps the fallback, its
//!   last home relay and its schedule. A relay that connects again after
//!   such a loss is followed by one probe at once, which does not change the
//!   wait.
//! - A return to a custom relay does not reset the wait; only a custom relay
//!   that stayed connected for `stable_reset` does, so a flapping relay falls
//!   back ever less often.
//! - Only the relays that are in one set and not the other are ever added or
//!   removed, and the map always keeps one set: the incoming relays are
//!   added before the outgoing ones leave.
//!
//! The driver ends when the endpoint closes, its home relay watcher
//! disconnects, or the task is shut down; a probe result that belongs to a
//! probe the machine no longer waits for is dropped.

use std::{collections::BTreeSet, pin::Pin, time::Duration};

use iroh::{Endpoint, RelayMap, RelayUrl, Watcher};
use tokio::{
    sync::oneshot,
    task::{JoinError, JoinHandle},
    time::Instant,
};

use super::{
    CustomRelays, RelayChoice, RelayFallbackTimings, RelayRouteStatus, RelayStatusPublisher,
    RelayTls, probe_any,
};

/// Follows `endpoint`, bound with the `custom` relays, and falls back to the
/// `defaults` while they are down (see the module doc), publishing every
/// phase to `status`. Must be called within a Tokio runtime; the returned
/// task is aborted when dropped.
pub fn spawn_relay_fallback(
    endpoint: Endpoint,
    choice: RelayChoice,
    defaults: RelayMap,
    timings: RelayFallbackTimings,
    status: RelayStatusPublisher,
) -> Option<RelayFallbackTask> {
    spawn_with_tls(
        endpoint,
        choice,
        defaults,
        timings,
        status,
        RelayTls::PLATFORM,
    )
}

fn spawn_with_tls(
    endpoint: Endpoint,
    choice: RelayChoice,
    defaults: RelayMap,
    timings: RelayFallbackTimings,
    status: RelayStatusPublisher,
    tls: RelayTls,
) -> Option<RelayFallbackTask> {
    let driver = Driver::new(endpoint, choice, defaults, timings, status, tls)?;
    let (stop, stopped) = oneshot::channel();
    Some(RelayFallbackTask {
        stop: Some(stop),
        task: Some(tokio::spawn(driver.run(stopped))),
    })
}

/// Keeps the endpoint `local` off the custom relays `dropped` from now on
/// (`super::unreachable`), as the fallback does once it drops them, except for any that is
/// also a default relay. An endpoint bound again while they are down calls this before
/// anything dials.
pub fn avoid_dead_custom_relays(
    local: iroh::EndpointId,
    dropped: &[RelayUrl],
    defaults: &RelayMap,
) {
    super::unreachable::set_unreachable(
        local,
        super::unreachable::DeadBy::Fallback,
        dropped
            .iter()
            .filter(|url| !defaults.contains(url))
            .cloned(),
    );
}

/// The running fallback monitor, owned by whoever owns its endpoint.
#[derive(Debug)]
pub struct RelayFallbackTask {
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl RelayFallbackTask {
    /// Stops the monitor and waits until it has; an error means it panicked.
    pub async fn shutdown(mut self) -> Result<(), JoinError> {
        drop(self.stop.take());
        match self.task.take() {
            Some(task) => task.await,
            None => Ok(()),
        }
    }

    /// Waits until the monitor ends by itself.
    #[cfg(test)]
    async fn finished(mut self) -> Result<(), JoinError> {
        let _stop = self.stop.take();
        match self.task.take() {
            Some(task) => task.await,
            None => Ok(()),
        }
    }
}

impl Drop for RelayFallbackTask {
    fn drop(&mut self) {
        if let Some(task) = self.task.as_ref() {
            task.abort();
        }
    }
}

/// Everything the monitor task holds.
struct Driver {
    endpoint: Endpoint,
    custom: CustomRelays,
    space: Vec<RelayUrl>,
    dropped: BTreeSet<RelayUrl>,
    /// The custom relays' configs, as the endpoint was bound with them.
    custom_map: RelayMap,
    /// The choice every status is published with.
    choice: RelayChoice,
    defaults: RelayMap,
    timings: RelayFallbackTimings,
    status: RelayStatusPublisher,
    tls: RelayTls,
}

/// A probe of the custom relays the driver runs for the machine.
struct RunningProbe {
    id: ProbeId,
    answered: Pin<Box<dyn Future<Output = Option<PreferredTier>> + Send>>,
}

impl Driver {
    fn new(
        endpoint: Endpoint,
        choice: RelayChoice,
        defaults: RelayMap,
        timings: RelayFallbackTimings,
        status: RelayStatusPublisher,
        tls: RelayTls,
    ) -> Option<Self> {
        let custom = choice.primary()?;
        let preferred = choice.preferred_urls();
        let mut dropped =
            super::unreachable::known_dead(endpoint.id(), super::unreachable::DeadBy::Fallback);
        dropped.retain(|url| preferred.contains(url));
        avoid_dead_custom_relays(
            endpoint.id(),
            &dropped.iter().cloned().collect::<Vec<_>>(),
            &defaults,
        );
        let space = if matches!(
            &choice,
            RelayChoice::Space {
                custom: Some(_),
                ..
            }
        ) {
            choice.space_urls().to_vec()
        } else {
            Vec::new()
        };
        Some(Self {
            endpoint,
            custom_map: preferred.into_iter().collect(),
            choice,
            custom,
            space,
            dropped,
            defaults,
            timings,
            status,
            tls,
        })
    }

    async fn run(mut self, mut stopped: oneshot::Receiver<()>) {
        let mut machine = FallbackMachine::new(
            self.custom.urls().iter().cloned().collect(),
            self.defaults.urls::<Vec<_>>(),
            self.timings,
            Instant::now(),
        );
        if !self.space.is_empty() {
            machine = FallbackMachine::with_space(
                self.custom.urls().iter().cloned().collect(),
                self.space.clone(),
                self.defaults.urls::<Vec<_>>(),
                self.timings,
                Instant::now(),
            );
        }
        let mut watcher = self.endpoint.home_relay_status();
        let closing_endpoint = self.endpoint.clone();
        let closed = closing_endpoint.closed();
        tokio::pin!(closed);
        let mut probe = None;
        let mut actions = {
            let current = watcher.get();
            machine.observe(
                Instant::now(),
                current
                    .iter()
                    .map(|status| (status.url(), status.is_connected())),
            )
        };
        loop {
            self.apply(actions, &mut probe).await;
            // A probe the machine no longer waits for is dropped, which
            // closes its endpoints.
            if probe.as_ref().map(|running: &RunningProbe| running.id) != machine.probe_in_flight()
            {
                probe = None;
            }
            let status = machine.status();
            if matches!(status, RelayRouteStatus::Custom { .. }) && !self.dropped.is_empty() {
                self.dropped.clear();
                avoid_dead_custom_relays(self.endpoint.id(), &[], &self.defaults);
            }
            let status = match (&self.choice, status) {
                (RelayChoice::Space { custom: None, .. }, RelayRouteStatus::CustomConnecting) => {
                    RelayRouteStatus::SpaceConnecting
                }
                (RelayChoice::Space { custom: None, .. }, RelayRouteStatus::Custom { home }) => {
                    RelayRouteStatus::Space { home }
                }
                (_, status) => status,
            };
            self.status.publish(&self.choice, status);
            let deadline = machine.deadline();
            // Every arm either ends the loop or changes what it waits for:
            // the stop signal and the endpoint's close resolve once, a
            // watcher that disconnected ends the loop, the deadline moves on
            // with every tick, and a finished probe is taken.
            actions = tokio::select! {
                biased;
                _ = &mut stopped => break,
                () = &mut closed => break,
                update = watcher.updated() => match update {
                    Ok(statuses) => machine.observe(
                        Instant::now(),
                        statuses
                            .iter()
                            .map(|status| (status.url(), status.is_connected())),
                    ),
                    Err(_) => break,
                },
                () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)),
                    if deadline.is_some() =>
                {
                    machine.tick(Instant::now())
                }
                answered = answer(&mut probe), if probe.is_some() => {
                    let id = probe
                        .take()
                        .map(|running| running.id)
                        .expect("the probe arm runs only while a probe runs");
                    machine.preferred_probe_finished(Instant::now(), id, answered)
                }
            };
        }
    }

    async fn apply(&mut self, actions: Vec<FallbackAction>, probe: &mut Option<RunningProbe>) {
        for action in actions {
            match action {
                FallbackAction::InsertRelays(urls) => {
                    if urls.iter().any(|url| self.custom.contains(url)) {
                        self.dropped.clear();
                    } else {
                        for url in &urls {
                            self.dropped.remove(url);
                        }
                    }
                    avoid_dead_custom_relays(
                        self.endpoint.id(),
                        &self.dropped.iter().cloned().collect::<Vec<_>>(),
                        &self.defaults,
                    );
                    for url in urls {
                        let config = self
                            .defaults
                            .get(&url)
                            .or_else(|| self.custom_map.get(&url));
                        // Test-only: the swarm's direct path mode adds no relay.
                        #[cfg(feature = "swarm-hooks")]
                        let config = config.filter(|_| crate::swarm_hooks::relays_allowed());
                        if let Some(config) = config {
                            self.endpoint.insert_relay(url, config).await;
                        }
                    }
                }
                FallbackAction::RemoveRelays(urls) => {
                    self.dropped
                        .extend(urls.iter().filter(|url| self.custom.contains(url)).cloned());
                    avoid_dead_custom_relays(
                        self.endpoint.id(),
                        &self.dropped.iter().cloned().collect::<Vec<_>>(),
                        &self.defaults,
                    );
                    for url in urls {
                        self.endpoint.remove_relay(&url).await;
                    }
                }
                FallbackAction::MarkDeadRelays(urls) => {
                    self.dropped.extend(urls);
                    avoid_dead_custom_relays(
                        self.endpoint.id(),
                        &self.dropped.iter().cloned().collect::<Vec<_>>(),
                        &self.defaults,
                    );
                }
                FallbackAction::StartProbe(id) => {
                    let primary = self.custom.urls().to_vec();
                    let space = self.space.clone();
                    let timeout = self.timings.probe_timeout;
                    let tls = self.tls;
                    *probe = Some(RunningProbe {
                        id,
                        answered: Box::pin(async move {
                            if probe_any(primary, timeout, tls).await {
                                Some(PreferredTier::Primary)
                            } else if !space.is_empty() && probe_any(space, timeout, tls).await {
                                Some(PreferredTier::Space)
                            } else {
                                None
                            }
                        }),
                    });
                }
            }
        }
    }
}

async fn answer(probe: &mut Option<RunningProbe>) -> Option<PreferredTier> {
    match probe {
        Some(running) => running.answered.as_mut().await,
        None => std::future::pending().await,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreferredTier {
    Primary,
    Space,
}

struct SpaceFallback {
    urls: Vec<RelayUrl>,
    terminal: Vec<RelayUrl>,
    active: bool,
    grace_ends: Option<Instant>,
}

/// Names one probe of the custom relays, so a result that arrives after the
/// machine stopped waiting for it is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProbeId(u64);

/// What the machine asks its driver to do.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FallbackAction {
    /// Add these relays, default or custom, to the endpoint's relay map.
    InsertRelays(Vec<RelayUrl>),
    /// Remove these relays from it.
    RemoveRelays(Vec<RelayUrl>),
    /// A lower preferred tier failed, rather than merely yielding to a better tier.
    MarkDeadRelays(Vec<RelayUrl>),
    /// Probe every custom relay at once and report the result as this probe.
    StartProbe(ProbeId),
}

/// The endpoint's home relay as the machine sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum HomeRelay {
    Unconnected,
    /// A connected custom relay.
    Custom(RelayUrl),
    /// A connected relay that is not a custom one.
    Default(RelayUrl),
}

impl HomeRelay {
    /// The connected home relay, whichever set it is in.
    const fn connected(&self) -> Option<&RelayUrl> {
        match self {
            Self::Unconnected => None,
            Self::Custom(url) | Self::Default(url) => Some(url),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    CustomConnecting {
        grace_ends: Instant,
    },
    Custom {
        home: RelayUrl,
        since: Instant,
    },
    /// The default relays replace the custom ones; no relay is connected yet,
    /// or the first probe runs. `next_probe` is the next probe of the custom
    /// relays while no relay connects, `None` while a scheduled one runs.
    FallbackConnecting {
        next_probe: Option<Instant>,
    },
    /// `next_probe` is `None` while a scheduled probe runs; `home_lost` while
    /// no relay is connected, `home` being the last one that was.
    FallenBack {
        home: RelayUrl,
        next_probe: Option<Instant>,
        home_lost: bool,
    },
}

/// The fallback rules of the module doc, with no I/O and no clock of its own:
/// every input carries the time it happened at.
struct FallbackMachine {
    space: Option<SpaceFallback>,
    custom: BTreeSet<RelayUrl>,
    /// The default relays that are not also custom ones.
    defaults: Vec<RelayUrl>,
    /// The custom relays that are not also default ones.
    custom_only: Vec<RelayUrl>,
    /// Whether any default relay exists; without one the custom relays
    /// never leave the map.
    has_defaults: bool,
    timings: RelayFallbackTimings,
    phase: Phase,
    home: HomeRelay,
    probe: Option<ProbeId>,
    next_probe_id: u64,
    /// The wait before the next scheduled probe once fallen back.
    wait: Duration,
    /// The wait before the next probe while no relay connects.
    connect_wait: Duration,
}

impl FallbackMachine {
    fn new(
        custom: BTreeSet<RelayUrl>,
        defaults: impl IntoIterator<Item = RelayUrl>,
        timings: RelayFallbackTimings,
        now: Instant,
    ) -> Self {
        let defaults = defaults.into_iter().collect::<Vec<_>>();
        let has_defaults = !defaults.is_empty();
        let custom_only = custom
            .iter()
            .filter(|url| !defaults.contains(url))
            .cloned()
            .collect();
        let defaults = defaults
            .into_iter()
            .filter(|url| !custom.contains(url))
            .collect();
        Self {
            space: None,
            custom,
            defaults,
            custom_only,
            has_defaults,
            timings,
            phase: Phase::CustomConnecting {
                grace_ends: now + timings.grace,
            },
            home: HomeRelay::Unconnected,
            probe: None,
            next_probe_id: 0,
            wait: timings.probe_initial,
            connect_wait: timings.probe_initial,
        }
    }

    fn with_space(
        custom: BTreeSet<RelayUrl>,
        space: Vec<RelayUrl>,
        defaults: Vec<RelayUrl>,
        timings: RelayFallbackTimings,
        now: Instant,
    ) -> Self {
        let mut machine = Self::new(custom, space, timings, now);
        let terminal = defaults
            .into_iter()
            .filter(|url| !machine.custom.contains(url) && !machine.defaults.contains(url))
            .collect();
        machine.space = Some(SpaceFallback {
            urls: machine.defaults.clone(),
            terminal,
            active: true,
            grace_ends: None,
        });
        machine
    }

    fn status(&self) -> RelayRouteStatus {
        match &self.phase {
            Phase::CustomConnecting { .. } => RelayRouteStatus::CustomConnecting,
            Phase::Custom { home, .. } => RelayRouteStatus::Custom { home: home.clone() },
            Phase::FallbackConnecting { .. }
                if self.space.as_ref().is_some_and(|space| space.active) =>
            {
                RelayRouteStatus::SpaceConnecting
            }
            Phase::FallenBack { home, .. }
                if self
                    .space
                    .as_ref()
                    .is_some_and(|space| space.active && space.urls.contains(home)) =>
            {
                RelayRouteStatus::Space { home: home.clone() }
            }
            Phase::FallbackConnecting { .. } => RelayRouteStatus::FallbackConnecting,
            Phase::FallenBack { home, .. } => RelayRouteStatus::FallenBack { home: home.clone() },
        }
    }

    /// When [`Self::tick`] next has something to do.
    fn deadline(&self) -> Option<Instant> {
        let existing = match self.phase {
            Phase::CustomConnecting { grace_ends } => Some(grace_ends),
            Phase::FallbackConnecting { next_probe } | Phase::FallenBack { next_probe, .. }
                if self.probe.is_none() =>
            {
                next_probe
            }
            Phase::Custom { .. } | Phase::FallbackConnecting { .. } | Phase::FallenBack { .. } => {
                None
            }
        };
        existing
            .into_iter()
            .chain(self.space.as_ref().and_then(|space| space.grace_ends))
            .min()
    }

    /// The probe the machine waits for.
    const fn probe_in_flight(&self) -> Option<ProbeId> {
        self.probe
    }

    /// The endpoint's home relays changed: each entry is a relay URL and
    /// whether it is connected.
    fn observe<'a>(
        &mut self,
        now: Instant,
        home_relays: impl IntoIterator<Item = (&'a RelayUrl, bool)>,
    ) -> Vec<FallbackAction> {
        self.home = self.classify(home_relays);
        let mut actions = Vec::new();
        self.settle(now, &mut actions);
        actions
    }

    /// The deadline passed.
    fn tick(&mut self, now: Instant) -> Vec<FallbackAction> {
        if self
            .space
            .as_ref()
            .is_some_and(|space| space.grace_ends.is_some_and(|due| now >= due))
        {
            return self.switch_fallback(false, now);
        }
        let mut actions = Vec::new();
        let idle = self.probe.is_none();
        match &mut self.phase {
            Phase::CustomConnecting { grace_ends } if now >= *grace_ends => {
                self.swap_relays(true, now, &mut actions);
                self.connect_wait = self.timings.probe_initial;
                let wait = self.next_connect_wait();
                self.phase = Phase::FallbackConnecting {
                    next_probe: Some(now + wait),
                };
                self.settle(now, &mut actions);
            }
            Phase::FallbackConnecting { next_probe } | Phase::FallenBack { next_probe, .. }
                if idle && next_probe.is_some_and(|due| now >= due) =>
            {
                *next_probe = None;
                actions.push(self.start_probe());
            }
            _ => {}
        }
        actions
    }

    fn preferred_probe_finished(
        &mut self,
        now: Instant,
        probe: ProbeId,
        answer: Option<PreferredTier>,
    ) -> Vec<FallbackAction> {
        if self.probe != Some(probe) {
            return Vec::new();
        }
        if answer == Some(PreferredTier::Space)
            && self.space.as_ref().is_some_and(|space| !space.active)
        {
            return self.switch_fallback(true, now);
        }
        self.probe_finished(now, probe, answer == Some(PreferredTier::Primary))
    }

    fn switch_fallback(&mut self, to_space: bool, now: Instant) -> Vec<FallbackAction> {
        let Some(space) = self.space.as_mut() else {
            return Vec::new();
        };
        let incoming = if to_space {
            &space.urls
        } else {
            &space.terminal
        };
        if space.active == to_space || incoming.is_empty() {
            space.grace_ends = None;
            return Vec::new();
        }
        let outgoing = std::mem::replace(&mut self.defaults, incoming.clone());
        space.active = to_space;
        space.grace_ends =
            (to_space && !space.terminal.is_empty()).then_some(now + self.timings.grace);
        self.home = HomeRelay::Unconnected;
        self.probe = None;
        let wait = self.next_connect_wait();
        self.phase = Phase::FallbackConnecting {
            next_probe: Some(now + wait),
        };
        let mut actions = vec![FallbackAction::InsertRelays(self.defaults.clone())];
        if !to_space {
            actions.push(FallbackAction::MarkDeadRelays(outgoing.clone()));
        }
        actions.push(FallbackAction::RemoveRelays(outgoing));
        actions
    }

    /// `probe` finished; `answered` when a custom relay answered it.
    fn probe_finished(
        &mut self,
        now: Instant,
        probe: ProbeId,
        answered: bool,
    ) -> Vec<FallbackAction> {
        let mut actions = Vec::new();
        if self.probe != Some(probe) {
            return actions;
        }
        self.probe = None;
        if answered {
            self.swap_relays(false, now, &mut actions);
            self.phase = Phase::CustomConnecting {
                grace_ends: now + self.timings.grace,
            };
            self.settle(now, &mut actions);
            return actions;
        }
        match &self.phase {
            Phase::FallbackConnecting { next_probe } => {
                if let Some(home) = self.home.connected().cloned() {
                    let wait = self.next_wait();
                    self.phase = Phase::FallenBack {
                        home,
                        next_probe: Some(now + wait),
                        home_lost: false,
                    };
                } else if next_probe.is_none() {
                    // Still no relay: nothing to report, only the next
                    // probe to schedule. The next relay that connects gets
                    // a probe at once.
                    let wait = self.next_connect_wait();
                    self.phase = Phase::FallbackConnecting {
                        next_probe: Some(now + wait),
                    };
                }
            }
            // A scheduled probe moves the schedule on; a probe after a lost
            // home relay came back leaves it.
            Phase::FallenBack {
                next_probe: None, ..
            } => {
                let wait = self.next_wait();
                if let Phase::FallenBack { next_probe, .. } = &mut self.phase {
                    *next_probe = Some(now + wait);
                }
            }
            Phase::CustomConnecting { .. } | Phase::Custom { .. } | Phase::FallenBack { .. } => {}
        }
        actions
    }

    fn classify<'a>(
        &self,
        home_relays: impl IntoIterator<Item = (&'a RelayUrl, bool)>,
    ) -> HomeRelay {
        let mut default = None;
        for (url, connected) in home_relays {
            if !connected {
                continue;
            }
            if self.custom.contains(url) {
                return HomeRelay::Custom(url.clone());
            }
            default.get_or_insert_with(|| url.clone());
        }
        default.map_or(HomeRelay::Unconnected, HomeRelay::Default)
    }

    /// Applies the current home relay to the current phase.
    fn settle(&mut self, now: Instant, actions: &mut Vec<FallbackAction>) {
        match &mut self.phase {
            Phase::CustomConnecting { .. } => {
                if let HomeRelay::Custom(url) = &self.home {
                    self.phase = Phase::Custom {
                        home: url.clone(),
                        since: now,
                    };
                }
            }
            Phase::Custom { home, since } => match &self.home {
                HomeRelay::Custom(url) => *home = url.clone(),
                HomeRelay::Default(_) | HomeRelay::Unconnected => {
                    if now.saturating_duration_since(*since) >= self.timings.stable_reset {
                        self.wait = self.timings.probe_initial;
                    }
                    self.phase = Phase::CustomConnecting {
                        grace_ends: now + self.timings.grace,
                    };
                }
            },
            Phase::FallbackConnecting { .. } => {
                if self.home.connected().is_some() && self.probe.is_none() {
                    let probe = self.start_probe();
                    actions.push(probe);
                }
            }
            Phase::FallenBack {
                home, home_lost, ..
            } => match self.home.connected() {
                Some(url) => {
                    *home = url.clone();
                    let reconnected = std::mem::take(home_lost);
                    if reconnected && self.probe.is_none() {
                        let probe = self.start_probe();
                        actions.push(probe);
                    }
                }
                None => *home_lost = true,
            },
        }
        if let Some(space) = &mut self.space {
            if !space.active
                || space.terminal.is_empty()
                || !matches!(
                    self.phase,
                    Phase::FallbackConnecting { .. } | Phase::FallenBack { .. }
                )
                || self
                    .home
                    .connected()
                    .is_some_and(|url| space.urls.contains(url))
            {
                space.grace_ends = None;
            } else {
                space.grace_ends.get_or_insert(now + self.timings.grace);
            }
        }
    }

    /// Puts the default relays in the custom ones' place (`to_defaults`), or
    /// the custom relays back in the defaults' place: the incoming relays are
    /// added before the outgoing ones leave, so the map never runs empty.
    fn swap_relays(&mut self, to_defaults: bool, now: Instant, actions: &mut Vec<FallbackAction>) {
        // Without default relays the custom ones never leave: the map never
        // runs empty.
        if !self.has_defaults {
            return;
        }
        let (incoming, outgoing) = if to_defaults {
            (&self.defaults, &self.custom_only)
        } else {
            (&self.custom_only, &self.defaults)
        };
        if !incoming.is_empty() {
            actions.push(FallbackAction::InsertRelays(incoming.clone()));
        }
        if !outgoing.is_empty() {
            actions.push(FallbackAction::RemoveRelays(outgoing.clone()));
        }
        if let Some(space) = &mut self.space {
            if to_defaults {
                space.grace_ends = (!space.terminal.is_empty()).then_some(now + self.timings.grace);
            } else {
                self.defaults = space.urls.clone();
                space.active = true;
                space.grace_ends = None;
            }
        }
    }

    fn start_probe(&mut self) -> FallbackAction {
        let probe = ProbeId(self.next_probe_id);
        self.next_probe_id = self.next_probe_id.wrapping_add(1);
        self.probe = Some(probe);
        FallbackAction::StartProbe(probe)
    }

    /// The wait before the next probe once fallen back, doubling the one
    /// after it.
    fn next_wait(&mut self) -> Duration {
        let wait = self.wait.min(self.timings.probe_max);
        self.wait = wait.saturating_mul(2).min(self.timings.probe_max);
        wait
    }

    /// The wait before the next probe while no relay connects, doubling the
    /// one after it.
    fn next_connect_wait(&mut self) -> Duration {
        let wait = self.connect_wait.min(self.timings.probe_max);
        self.connect_wait = wait.saturating_mul(2).min(self.timings.probe_max);
        wait
    }
}

#[cfg(test)]
#[path = "fallback_tests.rs"]
mod tests;
