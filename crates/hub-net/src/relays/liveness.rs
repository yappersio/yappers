//! One of our bundled relays going down while another is the connected home relay
//! (NM-05): probe every relay that is not home, and name the ones that stop answering in
//! [`super::unreachable`] as [`DeadBy::Liveness`], so the hint and stored routes leave them
//! out. The last resort still owns the case where none of ours connects.
//!
//! [`LivenessMachine`] is pure; a thin driver feeds it the endpoint's home relay and runs
//! its probes.
//!
//! ## Rules
//!
//! - With no relay of ours as the connected home relay, nothing is probed and nothing is
//!   dead: [`super::stranded`], which runs beside this, finds a relay of ours that keeps the
//!   endpoint from the others, and the last resort owns the case where none answers.
//! - The home relay is never probed and never dead. When another relay becomes home, it
//!   leaves the dead set and its failures start over; the relay it replaced is probed after
//!   [`RelayLivenessTimings::confirm_after`].
//! - A relay that answers is probed again every `check_every` and leaves the dead set. One
//!   silent probe is not enough: the next probe follows after `confirm_after`, and only a
//!   second failure marks the relay dead. A dead relay is then probed ever less often, from
//!   `retry_initial`, doubling up to `retry_max`; an answer brings it back.

use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    time::Duration,
};

use iroh::{Endpoint, RelayUrl, Watcher};
use n0_future::{FuturesUnordered, StreamExt};
use tokio::{
    sync::oneshot,
    task::{JoinError, JoinHandle},
    time::Instant,
};

use super::{
    RelayTls,
    last_resort::connected,
    probe_relay_with,
    stranded::{Stranded, StrandedTimings},
    unreachable::{self, DeadBy},
};

/// The liveness probes' waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayLivenessTimings {
    /// After the task starts, how long before the first check of a relay that is not home.
    pub first_check: Duration,
    /// Between probes of a relay that answers.
    pub check_every: Duration,
    /// The second probe after a first failure, and the probe of a relay that just stopped
    /// being home.
    pub confirm_after: Duration,
    /// How long one probe waits for an answer.
    pub probe_timeout: Duration,
    /// The first wait while a relay is dead.
    pub retry_initial: Duration,
    /// The longest wait while a relay is dead.
    pub retry_max: Duration,
}

impl Default for RelayLivenessTimings {
    fn default() -> Self {
        Self {
            first_check: Duration::from_secs(30),
            check_every: Duration::from_secs(10 * 60),
            confirm_after: Duration::from_secs(10),
            probe_timeout: Duration::from_secs(10),
            retry_initial: Duration::from_secs(60),
            retry_max: Duration::from_secs(10 * 60),
        }
    }
}

/// Follows `endpoint`'s home relay and probes the relays in `ours` that are not it (see the
/// module doc). Must be called within a Tokio runtime; the returned task is aborted when
/// dropped.
pub fn spawn_relay_liveness(
    endpoint: Endpoint,
    ours: Vec<RelayUrl>,
    timings: RelayLivenessTimings,
) -> RelayLivenessTask {
    let (stop, mut stopped) = oneshot::channel::<()>();
    let (stop_driver, driver_stopped) = oneshot::channel();
    let mut stranded = Stranded::new(
        endpoint.clone(),
        ours.iter().cloned().collect(),
        StrandedTimings::default(),
        RelayTls::PLATFORM,
    );
    let driver = Driver {
        endpoint,
        ours,
        timings,
        tls: RelayTls::PLATFORM,
    };
    RelayLivenessTask {
        stop: Some(stop),
        task: Some(tokio::spawn(async move {
            tokio::join!(driver.run(driver_stopped), async move {
                tokio::select! {
                    biased;
                    _ = &mut stopped => {}
                    () = stranded.run() => {}
                }
                stranded.restore().await;
                drop::<oneshot::Sender<()>>(stop_driver);
            });
        })),
    }
}

/// The running liveness monitor, owned by whoever owns its endpoint.
#[derive(Debug)]
pub struct RelayLivenessTask {
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl RelayLivenessTask {
    /// Stops the monitor and waits until it has; an error means it panicked.
    pub async fn shutdown(mut self) -> Result<(), JoinError> {
        drop(self.stop.take());
        match self.task.take() {
            Some(task) => task.await,
            None => Ok(()),
        }
    }
}

impl Drop for RelayLivenessTask {
    fn drop(&mut self) {
        if let Some(task) = self.task.as_ref() {
            task.abort();
        }
    }
}

struct Driver {
    endpoint: Endpoint,
    ours: Vec<RelayUrl>,
    timings: RelayLivenessTimings,
    tls: RelayTls,
}

/// One running probe, answering its relay and whether it answered.
type Probe = Pin<Box<dyn Future<Output = (RelayUrl, bool)> + Send>>;

impl Driver {
    async fn run(self, mut stopped: oneshot::Receiver<()>) {
        let ours: BTreeSet<_> = self.ours.iter().cloned().collect();
        let mut machine = LivenessMachine::new(ours.clone(), self.timings, Instant::now());
        let mut watcher = self.endpoint.home_relay_status();
        let closed = self.endpoint.closed();
        tokio::pin!(closed);
        let mut probes: FuturesUnordered<Probe> = FuturesUnordered::new();
        let mut actions =
            machine.observe(Instant::now(), our_home(&ours, connected(&watcher.get())));
        loop {
            for action in std::mem::take(&mut actions) {
                match action {
                    Action::Probe(url) => {
                        let timeout = self.timings.probe_timeout;
                        let tls = self.tls;
                        probes.push(Box::pin(async move {
                            let answered =
                                probe_relay_with(url.clone(), timeout, tls).await.is_ok();
                            (url, answered)
                        }));
                    }
                    Action::SetDead(set) => {
                        unreachable::set_unreachable(self.endpoint.id(), DeadBy::Liveness, set);
                    }
                }
            }
            let deadline = machine.deadline();
            actions = tokio::select! {
                biased;
                _ = &mut stopped => break,
                () = &mut closed => break,
                update = watcher.updated() => match update {
                    Ok(statuses) => machine.observe(
                        Instant::now(),
                        our_home(&ours, connected(&statuses)),
                    ),
                    Err(_) => break,
                },
                () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)),
                    if deadline.is_some() => machine.tick(Instant::now()),
                Some((url, answered)) = probes.next() =>
                    machine.probe_finished(Instant::now(), url, answered),
            };
        }
        unreachable::clear_unreachable(self.endpoint.id(), DeadBy::Liveness);
    }
}

/// The connected home relay when it is one of ours; a last-resort n0 relay is
/// not ours and never feeds the machine.
fn our_home(ours: &BTreeSet<RelayUrl>, home: Option<RelayUrl>) -> Option<RelayUrl> {
    home.filter(|url| ours.contains(url))
}

/// What the machine asks its driver to do.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Probe(RelayUrl),
    SetDead(BTreeSet<RelayUrl>),
}

/// One relay's schedule.
struct RelayState {
    next_probe: Option<Instant>,
    failures: u32,
    probing: bool,
    retry: Duration,
}

/// The rules of the module doc, with no I/O and no clock of its own.
struct LivenessMachine {
    timings: RelayLivenessTimings,
    relays: BTreeMap<RelayUrl, RelayState>,
    home: Option<RelayUrl>,
    /// The last relay observed as home, kept across an absent home.
    last_home: Option<RelayUrl>,
    /// A home was connected and then none was: the next home makes the old
    /// one and every dead relay due at once.
    home_absent: bool,
    dead: BTreeSet<RelayUrl>,
}

impl LivenessMachine {
    /// `ours` are never probed before `first_check` and none is home yet.
    fn new(ours: BTreeSet<RelayUrl>, timings: RelayLivenessTimings, now: Instant) -> Self {
        let relays = ours
            .into_iter()
            .map(|url| {
                (
                    url,
                    RelayState {
                        next_probe: Some(now + timings.first_check),
                        failures: 0,
                        probing: false,
                        retry: timings.retry_initial,
                    },
                )
            })
            .collect();
        Self {
            timings,
            relays,
            home: None,
            last_home: None,
            home_absent: false,
            dead: BTreeSet::new(),
        }
    }

    /// The connected home relay is now `home`.
    fn observe(&mut self, now: Instant, home: Option<RelayUrl>) -> Vec<Action> {
        let Some(home) = home else {
            self.home = None;
            self.home_absent = true;
            // The dead set stays: a relay found dead is not exonerated by no
            // home, and the next home must probe it at once.
            return Vec::new();
        };
        let previous = self.last_home.replace(home.clone());
        let was_absent = self.home_absent;
        self.home = Some(home.clone());
        self.home_absent = false;
        if previous.as_ref() != Some(&home)
            && let Some(previous) = previous.as_ref()
            && let Some(state) = self.relays.get_mut(previous)
        {
            state.next_probe = Some(if was_absent {
                // It was home, then no home was: already evidence it died.
                now
            } else {
                now + self.timings.confirm_after
            });
        }
        if was_absent {
            // A stale dead entry is re-probed at once when a home returns.
            for (url, state) in &mut self.relays {
                if url != &home && self.dead.contains(url) {
                    state.next_probe = Some(now);
                }
            }
        }
        if let Some(state) = self.relays.get_mut(&home) {
            state.failures = 0;
        }
        if self.dead.remove(&home) {
            return vec![Action::SetDead(self.dead.clone())];
        }
        Vec::new()
    }

    /// The next moment [`Self::tick`] has something to do.
    fn deadline(&self) -> Option<Instant> {
        let home = self.home.as_ref()?;
        self.relays
            .iter()
            .filter(|(url, state)| *url != home && !state.probing)
            .filter_map(|(_, state)| state.next_probe)
            .min()
    }

    /// The deadline passed: probe every relay that is due and not home.
    fn tick(&mut self, now: Instant) -> Vec<Action> {
        let Some(home) = self.home.clone() else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        for (url, state) in &mut self.relays {
            if *url == home || state.probing {
                continue;
            }
            if state.next_probe.is_some_and(|due| now >= due) {
                state.probing = true;
                actions.push(Action::Probe(url.clone()));
            }
        }
        actions
    }

    /// A probe of `url` finished; `answered` when the relay answered.
    fn probe_finished(&mut self, now: Instant, url: RelayUrl, answered: bool) -> Vec<Action> {
        let Some(state) = self.relays.get_mut(&url) else {
            return Vec::new();
        };
        state.probing = false;
        if self.home.is_none() || self.home.as_ref() == Some(&url) {
            return Vec::new();
        }
        if answered {
            state.failures = 0;
            state.retry = self.timings.retry_initial;
            state.next_probe = Some(now + self.timings.check_every);
            if self.dead.remove(&url) {
                return vec![Action::SetDead(self.dead.clone())];
            }
            return Vec::new();
        }
        state.failures = state.failures.saturating_add(1);
        if state.failures == 1 {
            state.next_probe = Some(now + self.timings.confirm_after);
            return Vec::new();
        }
        state.next_probe = Some(now + state.retry);
        state.retry = state.retry.saturating_mul(2).min(self.timings.retry_max);
        if self.dead.insert(url) {
            return vec![Action::SetDead(self.dead.clone())];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use iroh::test_utils::run_relay_server;

    use super::*;

    fn url(text: &str) -> RelayUrl {
        text.parse().unwrap()
    }

    fn ours() -> BTreeSet<RelayUrl> {
        [
            url("https://eu-1.example.org"),
            url("https://us-1.example.org"),
        ]
        .into_iter()
        .collect()
    }

    fn home() -> RelayUrl {
        url("https://us-1.example.org")
    }

    fn other() -> RelayUrl {
        url("https://eu-1.example.org")
    }

    fn machine(timings: RelayLivenessTimings, now: Instant) -> LivenessMachine {
        LivenessMachine::new(ours(), timings, now)
    }

    /// Probes `other` twice without an answer, at its due times, and returns the machine.
    fn fail_twice(machine: &mut LivenessMachine, start: Instant) -> Instant {
        let first = start + machine.timings.first_check;
        assert_eq!(machine.tick(first), vec![Action::Probe(other())]);
        assert!(machine.probe_finished(first, other(), false).is_empty());
        let second = first + machine.timings.confirm_after;
        assert_eq!(machine.tick(second), vec![Action::Probe(other())]);
        second
    }

    #[test]
    fn a_relay_is_dead_after_two_failed_probes_and_alive_after_an_answer() {
        let start = Instant::now();
        let timings = RelayLivenessTimings::default();
        let mut machine = machine(timings, start);
        assert!(machine.observe(start, Some(home())).is_empty());

        let second = fail_twice(&mut machine, start);
        assert_eq!(
            machine.probe_finished(second, other(), false),
            vec![Action::SetDead([other()].into())]
        );
        assert!(machine.dead.contains(&other()));

        let retry = second + timings.retry_initial;
        assert_eq!(machine.deadline(), Some(retry));
        assert_eq!(machine.tick(retry), vec![Action::Probe(other())]);
        assert_eq!(
            machine.probe_finished(retry, other(), true),
            vec![Action::SetDead(BTreeSet::new())]
        );
        assert!(!machine.dead.contains(&other()));
        assert_eq!(machine.deadline(), Some(retry + timings.check_every));
    }

    #[test]
    fn a_last_resort_home_is_not_one_of_ours() {
        let n0 = url("https://use1-1.relay.n0.iroh.link");
        assert_eq!(our_home(&ours(), Some(n0)), None);
        assert_eq!(our_home(&ours(), Some(home())), Some(home()));
    }

    #[test]
    fn nothing_is_probed_while_no_relay_is_home_and_the_dead_set_stays() {
        let start = Instant::now();
        let timings = RelayLivenessTimings::default();
        let mut machine = machine(timings, start);
        assert_eq!(machine.deadline(), None);
        assert!(machine.tick(start + Duration::from_secs(3_600)).is_empty());

        machine.observe(start, Some(home()));
        fail_twice(&mut machine, start);
        machine.probe_finished(
            start + timings.first_check + timings.confirm_after,
            other(),
            false,
        );
        assert!(machine.dead.contains(&other()));

        let gone = start + Duration::from_secs(20);
        assert!(machine.observe(gone, None).is_empty());
        assert!(machine.dead.contains(&other()));
        assert_eq!(machine.deadline(), None);
        assert!(machine.tick(gone + Duration::from_secs(3_600)).is_empty());
        assert!(
            machine
                .observe(gone + Duration::from_secs(1), None)
                .is_empty()
        );
    }

    #[test]
    fn a_stale_dead_relay_is_probed_at_once_when_a_home_returns() {
        let start = Instant::now();
        let timings = RelayLivenessTimings::default();
        let mut machine = machine(timings, start);
        machine.observe(start, Some(home()));
        let second = fail_twice(&mut machine, start);
        machine.probe_finished(second, other(), false);
        assert!(machine.dead.contains(&other()));

        let gone = second + Duration::from_secs(1);
        assert!(machine.observe(gone, None).is_empty());
        let back = gone + Duration::from_secs(1);
        assert!(machine.observe(back, Some(home())).is_empty());
        assert_eq!(machine.deadline(), Some(back));
        assert_eq!(machine.tick(back), vec![Action::Probe(other())]);
    }

    #[test]
    fn a_home_that_died_through_no_home_is_probed_at_once() {
        let start = Instant::now();
        let timings = RelayLivenessTimings::default();
        let mut machine = machine(timings, start);
        machine.observe(start, Some(other()));
        let gone = start + Duration::from_secs(5);
        assert!(machine.observe(gone, None).is_empty());
        let rehomed = gone + Duration::from_secs(1);
        assert!(machine.observe(rehomed, Some(home())).is_empty());
        assert_eq!(machine.deadline(), Some(rehomed));
        assert_eq!(machine.tick(rehomed), vec![Action::Probe(other())]);
    }

    #[test]
    fn the_home_relay_is_never_probed_and_leaves_the_dead_set_when_it_becomes_home() {
        let start = Instant::now();
        let timings = RelayLivenessTimings::default();
        let mut machine = machine(timings, start);
        machine.observe(start, Some(home()));
        let second = fail_twice(&mut machine, start);
        machine.probe_finished(second, other(), false);
        assert!(machine.dead.contains(&other()));

        let becomes_home = second + Duration::from_secs(1);
        assert_eq!(
            machine.observe(becomes_home, Some(other())),
            vec![Action::SetDead(BTreeSet::new())]
        );
        assert!(!machine.dead.contains(&other()));
        assert_eq!(
            machine.deadline(),
            Some(becomes_home + timings.confirm_after)
        );
        let probe = machine.tick(becomes_home + timings.confirm_after);
        assert_eq!(probe, vec![Action::Probe(home())]);
    }

    #[test]
    fn a_relay_that_stopped_being_home_is_probed_after_the_confirm_wait() {
        let start = Instant::now();
        let timings = RelayLivenessTimings::default();
        let mut machine = machine(timings, start);
        machine.observe(start, Some(other()));
        let changed = start + Duration::from_secs(5);
        assert!(machine.observe(changed, Some(home())).is_empty());
        assert_eq!(machine.deadline(), Some(changed + timings.confirm_after));
        assert!(
            machine
                .tick(changed + timings.confirm_after - Duration::from_millis(1))
                .is_empty()
        );
        assert_eq!(
            machine.tick(changed + timings.confirm_after),
            vec![Action::Probe(other())]
        );
    }

    #[test]
    fn a_dead_relay_is_probed_ever_less_often_up_to_the_longest_wait() {
        let start = Instant::now();
        let timings = RelayLivenessTimings::default();
        let mut machine = machine(timings, start);
        machine.observe(start, Some(home()));
        let second = fail_twice(&mut machine, start);
        assert_eq!(
            machine.probe_finished(second, other(), false),
            vec![Action::SetDead([other()].into())]
        );

        let mut waits = Vec::new();
        let mut now = second;
        for _ in 0..6 {
            let due = machine.deadline().unwrap();
            waits.push(due.saturating_duration_since(now));
            assert_eq!(machine.tick(due), vec![Action::Probe(other())]);
            assert!(machine.probe_finished(due, other(), false).is_empty());
            now = due;
        }
        assert_eq!(
            waits,
            vec![
                timings.retry_initial,
                timings.retry_initial * 2,
                timings.retry_initial * 4,
                timings.retry_initial * 8,
                timings.retry_max,
                timings.retry_max,
            ]
        );
    }

    #[test]
    fn a_late_result_for_the_home_relay_changes_nothing() {
        let start = Instant::now();
        let timings = RelayLivenessTimings::default();
        let mut machine = machine(timings, start);
        machine.observe(start, Some(home()));
        let due = start + timings.first_check;
        assert_eq!(machine.tick(due), vec![Action::Probe(other())]);

        // It became home while its probe ran: the result only clears the mark.
        machine.observe(due, Some(other()));
        assert!(machine.probe_finished(due, other(), false).is_empty());
        assert!(machine.dead.is_empty());
        assert_eq!(machine.deadline(), Some(due + timings.confirm_after));
        assert_eq!(
            machine.tick(due + timings.confirm_after),
            vec![Action::Probe(home())]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_relay_that_stops_answering_is_marked_dead_while_another_is_home() {
        let (_first_map, first, first_server) =
            run_relay_server().await.expect("start a local test relay");
        let (_second_map, second, second_server) =
            run_relay_server().await.expect("start a local test relay");
        let endpoint = crate::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0x81; 32]),
            crate::EndpointMode::Public,
        )
        .relays(crate::RelayChoice::Custom(
            crate::CustomRelays::parse(&[first.as_str(), second.as_str()]).unwrap(),
        ))
        .insecure_test_relays()
        .test_pkarr_relays(Vec::new())
        .bind()
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(20), endpoint.online())
            .await
            .expect("the endpoint reaches a home relay in time");
        let home = connected(&endpoint.home_relay_status().get()).expect("a home relay");
        let (stops, stopped) = if home == first {
            (second.clone(), second_server)
        } else {
            (first.clone(), first_server)
        };
        let task = spawn_relay_liveness(
            endpoint.clone(),
            vec![first, second],
            RelayLivenessTimings {
                first_check: Duration::from_millis(100),
                check_every: Duration::from_secs(1),
                confirm_after: Duration::from_millis(200),
                probe_timeout: Duration::from_millis(500),
                retry_initial: Duration::from_millis(200),
                retry_max: Duration::from_secs(1),
            },
        );
        stopped
            .shutdown()
            .await
            .expect("stop the non-home test relay");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !unreachable::is_unreachable(endpoint.id(), &stops) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the stopped relay is marked dead in time"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        task.shutdown().await.unwrap();
        assert!(!unreachable::is_unreachable(endpoint.id(), &stops));
        endpoint.close().await;
    }
}
