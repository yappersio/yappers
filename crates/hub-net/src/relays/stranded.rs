//! A relay of ours that attracts the endpoint and cannot carry it: its address discovery still
//! answers over UDP, so iroh keeps electing it as the nearest, while its relay service is
//! down or overloaded. The endpoint then has no home relay although another of ours works.
//!
//! [`super::liveness`] needs a connected home relay, and [`super::last_resort`] stops at the
//! first of ours that answers, so neither sees this. Here every relay of ours is probed once
//! none has been home for [`StrandedTimings::grace`]. One that stays silent twice while
//! another answers is *set aside*: it leaves the endpoint's map, so iroh elects among the
//! rest. It comes back once a probe reaches it again; with no home relay the ones set aside
//! are asked with every search, since the one they left the place to may be down now.
//!
//! Silence of all of them sets nothing aside: that is this device's own trouble, or the last
//! resort's. The search then runs ever less often until a relay answers or is home.

use std::{
    collections::{BTreeMap, BTreeSet},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use iroh::{Endpoint, RelayConfig, RelayUrl, Watcher};
use n0_future::{FuturesUnordered, StreamExt};
use tokio::time::Instant;

use super::{
    RelayTls,
    last_resort::connected,
    probe_relay_with,
    unreachable::{self, DeadBy},
};

/// The waits of this monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StrandedTimings {
    /// How long no relay may be home before ours are probed.
    pub(super) grace: Duration,
    /// Between the first silent probe of a relay and the one that confirms it.
    pub(super) confirm_after: Duration,
    /// How long one probe waits for an answer.
    pub(super) probe_timeout: Duration,
    /// The first wait before a relay set aside is probed again, doubling up to `retry_max`.
    pub(super) retry_initial: Duration,
    pub(super) retry_max: Duration,
    /// The longest wait between searches while no relay answers at all. Short: once the network
    /// is back, nothing else looks again before it ends.
    pub(super) search_max: Duration,
}

impl Default for StrandedTimings {
    fn default() -> Self {
        Self {
            // Before the last resort's own grace of 45 s ends in a probe.
            grace: Duration::from_secs(25),
            confirm_after: Duration::from_secs(5),
            probe_timeout: Duration::from_secs(10),
            retry_initial: Duration::from_secs(60),
            retry_max: Duration::from_secs(10 * 60),
            search_max: Duration::from_secs(2 * 60),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    /// Probe these relays and report with [`Machine::probed`].
    Probe(BTreeSet<RelayUrl>),
    SetAside(BTreeSet<RelayUrl>),
    Restore(BTreeSet<RelayUrl>),
}

/// The rules of the module doc, with no I/O and no clock of its own.
struct Machine {
    ours: BTreeSet<RelayUrl>,
    timings: StrandedTimings,
    /// When to look for a relay that strands us; `None` while one is home.
    search_at: Option<Instant>,
    /// The wait before the next search, doubled after one nobody answered.
    search_wait: Duration,
    /// Silent in the last probe of this search, while another answered.
    silent: BTreeSet<RelayUrl>,
    aside: BTreeSet<RelayUrl>,
    retry_at: Option<Instant>,
    retry: Duration,
    probing: bool,
}

impl Machine {
    fn new(ours: BTreeSet<RelayUrl>, timings: StrandedTimings, now: Instant) -> Self {
        Self {
            ours,
            timings,
            search_at: Some(now + timings.grace),
            search_wait: timings.grace,
            silent: BTreeSet::new(),
            aside: BTreeSet::new(),
            retry_at: None,
            retry: timings.retry_initial,
            probing: false,
        }
    }

    /// Whether any relay is the connected home relay now.
    fn observe(&mut self, now: Instant, home: bool) {
        if home {
            self.search_at = None;
            self.search_wait = self.timings.grace;
            self.silent.clear();
        } else if self.search_at.is_none() {
            self.search_at = Some(now + self.timings.grace);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        if self.probing {
            return None;
        }
        self.search_at.into_iter().chain(self.retry_at).min()
    }

    fn tick(&mut self, now: Instant) -> Option<Action> {
        if self.probing {
            return None;
        }
        let due = |at: Option<Instant>| at.is_some_and(|at| now >= at);
        let mut relays = BTreeSet::new();
        if due(self.search_at) {
            relays.extend(self.ours.iter().cloned());
        }
        if due(self.retry_at) {
            relays.extend(self.aside.iter().cloned());
        }
        if relays.is_empty() {
            return None;
        }
        self.probing = true;
        Some(Action::Probe(relays))
    }

    /// The probe of `asked` ended; `answered` are the relays it reached.
    fn probed(
        &mut self,
        now: Instant,
        asked: &BTreeSet<RelayUrl>,
        answered: &BTreeSet<RelayUrl>,
    ) -> Vec<Action> {
        self.probing = false;
        let mut actions = Vec::new();
        if asked.iter().any(|relay| self.aside.contains(relay)) {
            let back: BTreeSet<_> = self.aside.intersection(answered).cloned().collect();
            if back.is_empty() {
                self.retry = self.retry.saturating_mul(2).min(self.timings.retry_max);
            } else {
                self.aside.retain(|relay| !back.contains(relay));
                self.retry = self.timings.retry_initial;
                actions.push(Action::Restore(back));
            }
            self.retry_at = (!self.aside.is_empty()).then(|| now + self.retry);
        }
        // Another relay became home while the probe ran: nobody is stranded.
        if self.search_at.is_none_or(|at| now < at) {
            return actions;
        }
        let silent: BTreeSet<_> = asked
            .difference(answered)
            .filter(|relay| !self.aside.contains(*relay))
            .cloned()
            .collect();
        self.search_wait = if answered.is_empty() {
            self.search_wait
                .saturating_mul(2)
                .min(self.timings.search_max)
        } else {
            self.timings.grace
        };
        let confirmed: BTreeSet<_> = self.silent.intersection(&silent).cloned().collect();
        if answered.is_empty() || silent.is_empty() {
            self.silent.clear();
            self.search_at = Some(now + self.search_wait);
        } else if confirmed.is_empty() {
            self.silent = silent;
            self.search_at = Some(now + self.timings.confirm_after);
        } else {
            self.silent.clear();
            self.search_at = Some(now + self.timings.grace);
            self.aside.extend(confirmed.iter().cloned());
            self.retry = self.timings.retry_initial;
            self.retry_at = Some(now + self.retry);
            actions.push(Action::SetAside(confirmed));
        }
        actions
    }
}

type Probe = Pin<Box<dyn Future<Output = (BTreeSet<RelayUrl>, BTreeSet<RelayUrl>)> + Send>>;

/// Runs the monitor on one endpoint until it closes; [`Self::restore`] undoes what it did.
pub(super) struct Stranded {
    endpoint: Endpoint,
    ours: BTreeSet<RelayUrl>,
    timings: StrandedTimings,
    tls: RelayTls,
    aside: BTreeMap<RelayUrl, Arc<RelayConfig>>,
}

impl Stranded {
    pub(super) fn new(
        endpoint: Endpoint,
        ours: BTreeSet<RelayUrl>,
        timings: StrandedTimings,
        tls: RelayTls,
    ) -> Self {
        Self {
            endpoint,
            ours,
            timings,
            tls,
            aside: BTreeMap::new(),
        }
    }

    pub(super) async fn run(&mut self) {
        let mut machine = Machine::new(self.ours.clone(), self.timings, Instant::now());
        let mut watcher = self.endpoint.home_relay_status();
        let endpoint = self.endpoint.clone();
        let closed = endpoint.closed();
        tokio::pin!(closed);
        let mut probe: Option<Probe> = None;
        machine.observe(Instant::now(), connected(&watcher.get()).is_some());
        loop {
            let deadline = machine.deadline();
            tokio::select! {
                biased;
                () = &mut closed => return,
                update = watcher.updated() => match update {
                    Ok(statuses) => {
                        machine.observe(Instant::now(), connected(&statuses).is_some());
                    }
                    Err(_) => return,
                },
                () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)),
                    if deadline.is_some() =>
                {
                    if let Some(Action::Probe(relays)) = machine.tick(Instant::now()) {
                        probe = Some(Box::pin(probe_each(
                            relays,
                            self.timings.probe_timeout,
                            self.tls,
                        )));
                    }
                },
                (asked, answered) = async { probe.as_mut().expect("a probe runs").as_mut().await },
                    if probe.is_some() =>
                {
                    probe = None;
                    for action in machine.probed(Instant::now(), &asked, &answered) {
                        tracing::info!(?action, "stranded by a relay");
                        match action {
                            Action::SetAside(relays) => self.set_aside(relays).await,
                            Action::Restore(relays) => self.put_back(relays).await,
                            Action::Probe(_) => {}
                        }
                    }
                }
            }
        }
    }

    async fn set_aside(&mut self, relays: BTreeSet<RelayUrl>) {
        for url in relays {
            if let Some(config) = self.endpoint.remove_relay(&url).await {
                self.aside.insert(url, config);
            }
        }
        self.publish();
    }

    async fn put_back(&mut self, relays: BTreeSet<RelayUrl>) {
        for url in relays {
            if let Some(config) = self.aside.remove(&url) {
                self.endpoint.insert_relay(url, config).await;
            }
        }
        self.publish();
    }

    /// Puts every relay set aside back, for a monitor that stops while its endpoint lives on.
    pub(super) async fn restore(&mut self) {
        self.put_back(self.aside.keys().cloned().collect()).await;
    }

    fn publish(&self) {
        unreachable::set_unreachable(
            self.endpoint.id(),
            DeadBy::Stranded,
            self.aside.keys().cloned(),
        );
    }
}

async fn probe_each(
    relays: BTreeSet<RelayUrl>,
    timeout: Duration,
    tls: RelayTls,
) -> (BTreeSet<RelayUrl>, BTreeSet<RelayUrl>) {
    let answered = relays
        .iter()
        .cloned()
        .map(|url| async move {
            let answer = probe_relay_with(url.clone(), timeout, tls).await;
            answer.is_ok().then_some(url)
        })
        .collect::<FuturesUnordered<_>>()
        .filter_map(|answered| answered)
        .collect()
        .await;
    (relays, answered)
}

#[cfg(test)]
mod tests {
    use iroh::test_utils::run_relay_server;

    use super::*;

    fn url(text: &str) -> RelayUrl {
        text.parse().unwrap()
    }

    fn eu() -> RelayUrl {
        url("https://eu-1.example.org")
    }

    fn us() -> RelayUrl {
        url("https://us-1.example.org")
    }

    fn both() -> BTreeSet<RelayUrl> {
        [eu(), us()].into()
    }

    /// Lets the next probe run at its deadline and end with `answered`.
    fn round(
        machine: &mut Machine,
        asked: &BTreeSet<RelayUrl>,
        answered: &[RelayUrl],
    ) -> (Instant, Vec<Action>) {
        let at = machine.deadline().unwrap();
        assert_eq!(machine.tick(at), Some(Action::Probe(asked.clone())));
        assert_eq!(machine.deadline(), None, "one probe at a time");
        let answered = answered.iter().cloned().collect();
        (at, machine.probed(at, asked, &answered))
    }

    #[test]
    fn a_relay_silent_twice_while_another_answers_is_set_aside_and_comes_back() {
        let start = Instant::now();
        let timings = StrandedTimings::default();
        let mut machine = Machine::new(both(), timings, start);
        let (first, actions) = round(&mut machine, &both(), &[us()]);
        assert_eq!(first, start + timings.grace);
        assert!(actions.is_empty(), "one silent probe is not enough");
        let (second, actions) = round(&mut machine, &both(), &[us()]);
        assert_eq!(second, first + timings.confirm_after);
        assert_eq!(actions, vec![Action::SetAside([eu()].into())]);

        // The other becomes home; the one set aside is probed ever less often.
        machine.observe(second, true);
        let (third, actions) = round(&mut machine, &[eu()].into(), &[]);
        assert_eq!(third, second + timings.retry_initial);
        assert!(actions.is_empty());
        let (fourth, actions) = round(&mut machine, &[eu()].into(), &[eu()]);
        assert_eq!(fourth, third + timings.retry_initial * 2);
        assert_eq!(actions, vec![Action::Restore([eu()].into())]);
        assert_eq!(machine.deadline(), None);
    }

    /// the relay set aside is back and healthy, and the one that was home goes down. The
    /// endpoint must get the healthy one back about when the search for a relay runs, not when
    /// the retry of the relay set aside is due, up to ten minutes later.
    #[test]
    fn a_relay_set_aside_is_asked_again_once_no_relay_is_home() {
        let timings = StrandedTimings::default();
        let mut machine = Machine::new(both(), timings, Instant::now());
        round(&mut machine, &both(), &[us()]);
        let (mut at, actions) = round(&mut machine, &both(), &[us()]);
        assert_eq!(actions, vec![Action::SetAside([eu()].into())]);
        machine.observe(at, true);
        while machine.retry < timings.retry_max {
            (at, _) = round(&mut machine, &[eu()].into(), &[]);
        }

        let lost = at + Duration::from_secs(1);
        machine.observe(lost, false);
        let healthy = BTreeSet::from([eu()]);
        let limit = lost + timings.grace + timings.confirm_after + timings.probe_timeout * 2;
        let mut restored = false;
        while let Some(due) = machine.deadline().filter(|due| *due <= limit) {
            let Some(Action::Probe(asked)) = machine.tick(due) else {
                break;
            };
            let answered = asked.intersection(&healthy).cloned().collect();
            restored |= machine
                .probed(due, &asked, &answered)
                .contains(&Action::Restore(healthy.clone()));
            if restored {
                break;
            }
        }
        assert!(
            restored,
            "no relay is home for {:?} and the healthy relay is still out of the map",
            limit - lost
        );
    }

    /// a device with no network, or a day all our relays are down, must be probed ever
    /// less often, as the last resort and the liveness monitor do.
    #[test]
    fn probes_back_off_while_no_relay_answers() {
        let start = Instant::now();
        let mut machine = Machine::new(both(), StrandedTimings::default(), start);
        let mut last = start;
        for _ in 0..12 {
            (last, _) = round(&mut machine, &both(), &[]);
        }
        assert!(
            last - start >= Duration::from_secs(20 * 60),
            "twelve silent probes of every relay ran within {:?}",
            last - start
        );
    }

    /// A device that was without a network for hours gets it back while one of our relays
    /// is silent and still elected. The silent one must leave the map soon after, not when the
    /// wait that grew while there was no network at all ends.
    #[test]
    fn a_long_time_without_a_network_does_not_keep_the_device_stranded_after_it() {
        let start = Instant::now();
        let mut machine = Machine::new(both(), StrandedTimings::default(), start);
        let mut last = start;
        for _ in 0..12 {
            (last, _) = round(&mut machine, &both(), &[]);
        }
        // The network is back right after that probe; only one of ours answers from now on.
        let (_, actions) = round(&mut machine, &both(), &[us()]);
        assert!(actions.is_empty(), "one silent probe is not enough");
        let (at, actions) = round(&mut machine, &both(), &[us()]);
        assert_eq!(actions, vec![Action::SetAside([eu()].into())]);
        assert!(
            at - last <= Duration::from_secs(3 * 60),
            "no home relay for {:?} although one of ours answered all along",
            at - last
        );
    }

    #[test]
    fn a_device_without_a_network_sets_nothing_aside() {
        let start = Instant::now();
        let mut machine = Machine::new(both(), StrandedTimings::default(), start);
        for _ in 0..5 {
            assert!(round(&mut machine, &both(), &[]).1.is_empty());
        }
        // The network returns: one silent probe among the first answers proves nothing.
        assert!(round(&mut machine, &both(), &[us()]).1.is_empty());
        assert!(round(&mut machine, &both(), &[eu(), us()]).1.is_empty());
        assert!(machine.aside.is_empty());
    }

    #[test]
    fn a_home_relay_ends_the_search_even_while_a_probe_runs() {
        let start = Instant::now();
        let mut machine = Machine::new(both(), StrandedTimings::default(), start);
        assert!(round(&mut machine, &both(), &[us()]).1.is_empty());
        let at = machine.deadline().unwrap();
        assert!(machine.tick(at).is_some());
        machine.observe(at, true);
        assert!(machine.probed(at, &both(), &[us()].into()).is_empty());
        assert_eq!(machine.deadline(), None);
    }

    /// The endpoint knows only a relay that is down; the other one is reachable but not in the
    /// map, as an election that keeps choosing the dead one leaves it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_endpoint_drops_the_silent_relay_and_gets_it_back_at_the_end() {
        let (_map, live, _server) = run_relay_server().await.expect("start a local test relay");
        let dead = url("https://127.0.0.1:9");
        let endpoint = crate::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0x82; 32]),
            crate::EndpointMode::Public,
        )
        .relays(crate::RelayChoice::Custom(
            crate::CustomRelays::parse(&[dead.as_str()]).unwrap(),
        ))
        .insecure_test_relays()
        .test_pkarr_relays(Vec::new())
        .bind()
        .await
        .unwrap();
        let mut stranded = Stranded::new(
            endpoint.clone(),
            [dead.clone(), live].into(),
            StrandedTimings {
                grace: Duration::from_millis(100),
                confirm_after: Duration::from_millis(100),
                probe_timeout: Duration::from_secs(3),
                retry_initial: Duration::from_secs(60),
                retry_max: Duration::from_secs(60),
                search_max: Duration::from_secs(60),
            },
            RelayTls::insecure_for_tests(),
        );
        let id = endpoint.id();
        let found = async {
            while !unreachable::known_dead(id, DeadBy::Stranded).contains(&dead) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::select! {
            () = stranded.run() => panic!("the endpoint is open"),
            found = tokio::time::timeout(Duration::from_secs(20), found) => {
                found.expect("the silent relay is set aside in time");
            }
        }
        assert!(
            endpoint.remove_relay(&dead).await.is_none(),
            "out of the map"
        );
        stranded.restore().await;
        assert!(unreachable::known_dead(id, DeadBy::Stranded).is_empty());
        assert!(
            endpoint.remove_relay(&dead).await.is_some(),
            "back in the map"
        );
        endpoint.close().await;
    }
}
