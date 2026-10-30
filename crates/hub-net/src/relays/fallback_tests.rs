use iroh::{
    RelayMode,
    endpoint::{PortmapperConfig, presets},
    test_utils::run_relay_server,
    tls::CaTlsConfig,
};
use tokio::sync::watch;

use super::*;
use crate::relays::RelayStatusUpdate;

const GRACE: Duration = Duration::from_secs(20);

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn url(text: &str) -> RelayUrl {
    text.parse().unwrap()
}

fn custom() -> RelayUrl {
    url("https://custom.example.org")
}

fn second_custom() -> RelayUrl {
    url("https://custom-2.example.org")
}

fn default_a() -> RelayUrl {
    url("https://default-a.example.org")
}

fn default_b() -> RelayUrl {
    url("https://default-b.example.org")
}

fn defaults() -> Vec<RelayUrl> {
    vec![default_a(), default_b()]
}

/// Both custom relays, in the order the machine lists them.
fn customs() -> Vec<RelayUrl> {
    BTreeSet::from([custom(), second_custom()])
        .into_iter()
        .collect()
}

/// The defaults take the custom relays' place: added first, then the custom
/// relays leave.
fn to_defaults() -> Vec<FallbackAction> {
    vec![
        FallbackAction::InsertRelays(defaults()),
        FallbackAction::RemoveRelays(customs()),
    ]
}

/// The custom relays come back first, then the defaults leave.
fn to_customs() -> Vec<FallbackAction> {
    vec![
        FallbackAction::InsertRelays(customs()),
        FallbackAction::RemoveRelays(defaults()),
    ]
}

fn start() -> Instant {
    Instant::from_std(std::time::Instant::now())
}

fn machine(now: Instant) -> FallbackMachine {
    FallbackMachine::new(
        [custom(), second_custom()].into(),
        defaults(),
        RelayFallbackTimings::default(),
        now,
    )
}

fn started_probe(actions: &[FallbackAction]) -> ProbeId {
    match actions {
        [FallbackAction::StartProbe(probe)] => *probe,
        other => panic!("expected one probe to start, got {other:?}"),
    }
}

fn custom_status() -> RelayRouteStatus {
    RelayRouteStatus::Custom { home: custom() }
}

#[test]
fn space_is_tried_before_ours_and_recovery_keeps_tier_priority() {
    let now = start();
    let space = url("https://space.example.org");
    let mut machine = FallbackMachine::with_space(
        customs().into_iter().collect(),
        vec![space.clone()],
        defaults(),
        RelayFallbackTimings::default(),
        now,
    );
    assert_eq!(
        machine.tick(now + GRACE),
        vec![
            FallbackAction::InsertRelays(vec![space.clone()]),
            FallbackAction::RemoveRelays(customs()),
        ]
    );
    assert_eq!(machine.status(), RelayRouteStatus::SpaceConnecting);
    let later = now + 2 * GRACE;
    assert_eq!(
        machine.tick(later),
        vec![
            FallbackAction::InsertRelays(defaults()),
            FallbackAction::MarkDeadRelays(vec![space.clone()]),
            FallbackAction::RemoveRelays(vec![space.clone()]),
        ]
    );
    let probe = started_probe(&machine.observe(later, [(&default_a(), true)]));
    assert_eq!(
        machine.preferred_probe_finished(later, probe, Some(PreferredTier::Space)),
        vec![
            FallbackAction::InsertRelays(vec![space.clone()]),
            FallbackAction::RemoveRelays(defaults())
        ]
    );
    assert!(
        machine
            .preferred_probe_finished(later, probe, Some(PreferredTier::Primary))
            .is_empty()
    );
    let probe = started_probe(&machine.observe(later, [(&space, true)]));
    assert!(
        machine
            .preferred_probe_finished(later, probe, None)
            .is_empty()
    );
    assert_eq!(
        machine.status(),
        RelayRouteStatus::Space {
            home: space.clone()
        }
    );
    let due = machine.deadline().unwrap();
    let probe = started_probe(&machine.tick(due));
    assert_eq!(
        machine.preferred_probe_finished(due, probe, Some(PreferredTier::Primary)),
        vec![
            FallbackAction::InsertRelays(customs()),
            FallbackAction::RemoveRelays(vec![space.clone()])
        ]
    );
    machine.observe(due, [(&custom(), true)]);
    assert_eq!(machine.status(), custom_status());
    // Losing a recovered primary starts again with Space, not the terminal tier.
    machine.observe(due, [(&custom(), false)]);
    assert_eq!(
        machine.tick(due + GRACE)[0],
        FallbackAction::InsertRelays(vec![space])
    );
}

#[tokio::test]
async fn space_recovery_does_not_release_dead_custom_routes_or_block_healthy_standby_routes() {
    let custom = CustomRelays::parse(&["http://127.0.0.1:1"]).unwrap();
    let space = url("http://127.0.0.1:2");
    let choice = RelayChoice::Custom(custom.clone()).with_space_relays([space.clone()]);
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::custom(custom.urls().iter().cloned()))
        .clear_ip_transports()
        .portmapper_config(PortmapperConfig::Disabled)
        .bind()
        .await
        .unwrap();
    // Bound outside `EndpointConfig`, so its relay policy is set here: every relay.
    let _bind = crate::relays::trusted::install(endpoint.id(), None, &choice);
    avoid_dead_custom_relays(endpoint.id(), custom.urls(), &RelayMap::empty());
    let mut driver = Driver::new(
        endpoint.clone(),
        choice,
        [url("http://127.0.0.1:3")].into_iter().collect(),
        RelayFallbackTimings::default(),
        RelayStatusPublisher::default(),
        RelayTls::PLATFORM,
    )
    .unwrap();
    let mut probe = None;
    driver
        .apply(
            vec![
                FallbackAction::MarkDeadRelays(vec![space.clone()]),
                FallbackAction::RemoveRelays(vec![space.clone()]),
            ],
            &mut probe,
        )
        .await;
    driver
        .apply(
            vec![FallbackAction::InsertRelays(vec![space.clone()])],
            &mut probe,
        )
        .await;
    let dead = |url| crate::relays::unreachable::is_unreachable(endpoint.id(), url);
    assert!(dead(&custom.urls()[0]));
    assert!(!dead(&space));
    driver
        .apply(
            vec![
                FallbackAction::InsertRelays(custom.urls().to_vec()),
                FallbackAction::RemoveRelays(vec![space.clone()]),
            ],
            &mut probe,
        )
        .await;
    assert!(!dead(&custom.urls()[0]));
    assert!(!dead(&space));
    endpoint.close().await;
    crate::relays::unreachable::forget_endpoint(endpoint.id());
}

fn fallen_back_status() -> RelayRouteStatus {
    RelayRouteStatus::FallenBack { home: default_a() }
}

/// From *custom*, the custom relay drops at `now` and stays down: the
/// defaults replace the custom relays once the grace ends, a default relay
/// connects, and the immediate probe fails. Answers when that probe failed
/// and the wait before the next one.
fn fall_back(machine: &mut FallbackMachine, now: Instant) -> (Instant, Duration) {
    assert!(machine.observe(now, [(&custom(), false)]).is_empty());
    assert_eq!(machine.status(), RelayRouteStatus::CustomConnecting);
    assert_eq!(machine.tick(now + GRACE), to_defaults());
    let probe = started_probe(&machine.observe(now + GRACE + secs(2), [(&default_a(), true)]));
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
    let failed = now + GRACE + secs(12);
    assert!(machine.probe_finished(failed, probe, false).is_empty());
    assert_eq!(machine.status(), fallen_back_status());
    let wait = machine
        .deadline()
        .expect("a fallen-back machine schedules a probe")
        - failed;
    (failed, wait)
}

/// From *fallen back*, the scheduled probe finds the custom relay again and
/// it becomes the connected home relay. Answers when it did.
fn recover(machine: &mut FallbackMachine) -> Instant {
    let due = machine.deadline().expect("a scheduled probe");
    let probe = started_probe(&machine.tick(due));
    assert_eq!(machine.deadline(), None);
    assert_eq!(
        machine.probe_finished(due + secs(1), probe, true),
        to_customs()
    );
    assert_eq!(machine.status(), RelayRouteStatus::CustomConnecting);
    let connected = due + secs(2);
    assert!(machine.observe(connected, [(&custom(), true)]).is_empty());
    assert_eq!(machine.status(), custom_status());
    connected
}

#[test]
fn a_custom_relay_connecting_within_the_grace_is_used() {
    let now = start();
    let mut machine = machine(now);
    assert_eq!(machine.status(), RelayRouteStatus::CustomConnecting);
    assert_eq!(machine.deadline(), Some(now + GRACE));
    assert!(
        machine
            .observe(now + secs(1), [(&custom(), false)])
            .is_empty()
    );
    assert_eq!(machine.status(), RelayRouteStatus::CustomConnecting);
    assert!(
        machine
            .observe(now + secs(2), [(&custom(), true)])
            .is_empty()
    );
    assert_eq!(machine.status(), custom_status());
    assert_eq!(machine.deadline(), None);
    assert!(machine.tick(now + secs(60)).is_empty());
    // Moving between custom relays stays on them.
    assert!(
        machine
            .observe(now + secs(70), [(&second_custom(), true)])
            .is_empty()
    );
    assert_eq!(
        machine.status(),
        RelayRouteStatus::Custom {
            home: second_custom()
        }
    );
}

#[test]
fn a_custom_relay_that_never_connects_is_replaced_after_the_grace() {
    let now = start();
    let mut machine = machine(now);
    assert!(machine.tick(now + GRACE - secs(1)).is_empty());
    assert_eq!(machine.status(), RelayRouteStatus::CustomConnecting);
    assert_eq!(machine.tick(now + GRACE), to_defaults());
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
    // The custom relays are out of the map: only a probe brings them back.
    assert_eq!(machine.deadline(), Some(now + GRACE + secs(30)));
    // A relay that is not connected brings no probe.
    assert!(
        machine
            .observe(now + GRACE + secs(1), [(&default_a(), false)])
            .is_empty()
    );
    let probe = started_probe(&machine.observe(now + GRACE + secs(2), [(&default_a(), true)]));
    assert_eq!(machine.probe_in_flight(), Some(probe));
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
    let failed = now + GRACE + secs(12);
    assert!(machine.probe_finished(failed, probe, false).is_empty());
    assert_eq!(machine.status(), fallen_back_status());
    assert_eq!(machine.deadline(), Some(failed + secs(30)));
}

/// The default relays are blocked (or there is no network yet): no relay
/// ever connects, and with the custom relays out of the map only the
/// phase's own probes can find them again. A failed probe only reschedules,
/// nothing is reported, and an answer swaps the custom relays back.
#[test]
fn fallback_connecting_probes_by_itself_while_no_relay_connects() {
    let now = start();
    let mut machine = machine(now);
    let entered = now + GRACE;
    assert_eq!(machine.tick(entered), to_defaults());
    let due = machine.deadline().expect("a probe is scheduled");
    assert_eq!(due, entered + secs(30));
    assert!(machine.tick(due - secs(1)).is_empty());
    let probe = started_probe(&machine.tick(due));
    assert_eq!(machine.deadline(), None);
    assert!(
        machine
            .probe_finished(due + secs(10), probe, false)
            .is_empty()
    );
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
    let due = machine.deadline().expect("the next probe is scheduled");
    assert_eq!(due, entered + secs(30) + secs(10) + secs(60));
    let probe = started_probe(&machine.tick(due));
    assert_eq!(
        machine.probe_finished(due + secs(1), probe, true),
        to_customs()
    );
    assert_eq!(machine.status(), RelayRouteStatus::CustomConnecting);
    assert!(
        machine
            .observe(due + secs(2), [(&custom(), true)])
            .is_empty()
    );
    assert_eq!(machine.status(), custom_status());

    // The fallen-back schedule is untouched by those probes: a later outage
    // starts it at `probe_initial`.
    let (_, wait) = fall_back(&mut machine, due + secs(60));
    assert_eq!(wait, secs(30));
}

/// A relay that connects while the phase waits for its next probe gets one
/// at once, as always.
#[test]
fn a_relay_connecting_during_fallback_connecting_is_probed_at_once() {
    let now = start();
    let mut machine = machine(now);
    machine.tick(now + GRACE);
    let due = machine.deadline().expect("a probe is scheduled");
    let probe = started_probe(&machine.observe(now + GRACE + secs(5), [(&default_a(), true)]));
    assert_eq!(machine.deadline(), None);
    // The relay goes again before the probe fails: the schedule stands.
    assert!(
        machine
            .observe(now + GRACE + secs(6), [(&default_a(), false)])
            .is_empty()
    );
    assert!(
        machine
            .probe_finished(now + GRACE + secs(15), probe, false)
            .is_empty()
    );
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
    assert_eq!(machine.deadline(), Some(due));
}

/// Without any default relay the custom relays never leave the map, so it
/// is never empty; the probes still run.
#[test]
fn without_default_relays_the_custom_relays_stay() {
    let now = start();
    let mut machine = FallbackMachine::new(
        [custom(), second_custom()].into(),
        Vec::new(),
        RelayFallbackTimings::default(),
        now,
    );
    assert!(machine.tick(now + GRACE).is_empty());
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
    let due = machine.deadline().expect("a probe is scheduled");
    let probe = started_probe(&machine.tick(due));
    assert!(
        machine
            .probe_finished(due + secs(1), probe, true)
            .is_empty()
    );
    assert_eq!(machine.status(), RelayRouteStatus::CustomConnecting);
}

/// iroh elects the home relay by probe latency alone. A custom relay that
/// answers those probes but refuses relay connections stays the home relay
/// without ever connecting; the grace still ends, and the custom relays leave
/// the map so iroh can only elect a default one.
#[test]
fn a_custom_relay_home_but_disconnected_cannot_hold_the_fallback() {
    let now = start();
    let mut machine = machine(now);
    for second in [1, 5, 10, 19] {
        assert!(
            machine
                .observe(now + secs(second), [(&custom(), false)])
                .is_empty()
        );
    }
    assert_eq!(machine.tick(now + GRACE), to_defaults());
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
    assert!(
        machine
            .observe(now + GRACE + secs(1), [(&custom(), false)])
            .is_empty()
    );
    let probe = started_probe(&machine.observe(now + GRACE + secs(3), [(&default_b(), true)]));
    assert!(
        machine
            .probe_finished(now + GRACE + secs(13), probe, false)
            .is_empty()
    );
    assert_eq!(
        machine.status(),
        RelayRouteStatus::FallenBack { home: default_b() }
    );
}

#[test]
fn an_answer_to_the_first_probe_means_this_device_was_offline() {
    let now = start();
    let mut machine = machine(now);
    let mut statuses = vec![machine.status()];
    assert_eq!(machine.tick(now + GRACE), to_defaults());
    statuses.push(machine.status());
    let probe = started_probe(&machine.observe(now + GRACE + secs(1), [(&default_b(), true)]));
    statuses.push(machine.status());
    let answered = now + GRACE + secs(2);
    assert_eq!(machine.probe_finished(answered, probe, true), to_customs());
    statuses.push(machine.status());
    assert_eq!(machine.deadline(), Some(answered + GRACE));
    assert!(
        machine
            .observe(answered + secs(1), [(&custom(), true)])
            .is_empty()
    );
    statuses.push(machine.status());
    assert_eq!(
        statuses,
        vec![
            RelayRouteStatus::CustomConnecting,
            RelayRouteStatus::FallbackConnecting,
            RelayRouteStatus::FallbackConnecting,
            RelayRouteStatus::CustomConnecting,
            custom_status(),
        ]
    );
}

#[test]
fn a_real_outage_falls_back_and_recovers() {
    let now = start();
    let mut machine = machine(now);
    assert!(
        machine
            .observe(now + secs(1), [(&custom(), true)])
            .is_empty()
    );
    let (failed, wait) = fall_back(&mut machine, now + secs(100));
    assert_eq!(wait, secs(30));
    // A default relay swap keeps the fallback, naming the new home relay.
    assert!(
        machine
            .observe(failed + secs(1), [(&default_b(), true)])
            .is_empty()
    );
    assert_eq!(
        machine.status(),
        RelayRouteStatus::FallenBack { home: default_b() }
    );
    let due = failed + wait;
    let probe = started_probe(&machine.tick(due));
    assert_eq!(machine.deadline(), None);
    assert!(
        machine
            .probe_finished(due + secs(10), probe, false)
            .is_empty()
    );
    assert_eq!(machine.deadline(), Some(due + secs(10) + secs(60)));
    recover(&mut machine);
}

/// Recovery comes from probes alone: a connected home relay during a
/// fallback, custom or not, only brings the probe the phase calls for.
#[test]
fn recovery_during_a_fallback_comes_only_from_a_probe() {
    let now = start();
    let mut machine = machine(now);
    machine.tick(now + GRACE);
    let probe = started_probe(&machine.observe(now + GRACE, [(&custom(), true)]));
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
    assert!(
        machine
            .observe(now + GRACE + secs(1), [(&second_custom(), true)])
            .is_empty()
    );
    assert!(
        machine
            .probe_finished(now + GRACE + secs(5), probe, false)
            .is_empty()
    );
    assert_eq!(
        machine.status(),
        RelayRouteStatus::FallenBack {
            home: second_custom()
        }
    );
    assert!(
        machine
            .observe(now + GRACE + secs(6), [(&custom(), true)])
            .is_empty()
    );
    assert_eq!(
        machine.status(),
        RelayRouteStatus::FallenBack { home: custom() }
    );
}

#[test]
fn a_probe_result_the_machine_no_longer_waits_for_is_dropped() {
    let now = start();
    let mut machine = machine(now);
    machine.tick(now + GRACE);
    let probe = started_probe(&machine.observe(now + GRACE, [(&default_a(), true)]));
    assert!(
        machine
            .probe_finished(now + GRACE, ProbeId(probe.0 + 1), true)
            .is_empty()
    );
    assert_eq!(machine.probe_in_flight(), Some(probe));
    assert_eq!(machine.status(), RelayRouteStatus::FallbackConnecting);
}

#[test]
fn losing_the_default_relay_keeps_the_fallback_and_its_schedule() {
    let now = start();
    let mut machine = machine(now);
    let (failed, wait) = fall_back(&mut machine, now);
    let due = failed + wait;
    assert!(
        machine
            .observe(failed + secs(1), [(&default_a(), false)])
            .is_empty()
    );
    assert_eq!(machine.status(), fallen_back_status());
    assert_eq!(machine.deadline(), Some(due));
    assert!(
        machine
            .observe(failed + secs(2), [(&default_b(), false)])
            .is_empty()
    );
    assert_eq!(machine.status(), fallen_back_status());

    // The relay that connects again gets one probe at once...
    let probe = started_probe(&machine.observe(failed + secs(3), [(&default_b(), true)]));
    assert_eq!(
        machine.status(),
        RelayRouteStatus::FallenBack { home: default_b() }
    );
    assert_eq!(machine.deadline(), None);
    // ...and no second one while it runs, nor for a mere swap.
    assert!(
        machine
            .observe(failed + secs(4), [(&default_a(), true)])
            .is_empty()
    );
    assert!(
        machine
            .probe_finished(failed + secs(13), probe, false)
            .is_empty()
    );
    // That probe does not move the schedule on.
    assert_eq!(machine.deadline(), Some(due));
    let scheduled = started_probe(&machine.tick(due));
    assert!(
        machine
            .probe_finished(due + secs(10), scheduled, false)
            .is_empty()
    );
    assert_eq!(machine.deadline(), Some(due + secs(10) + secs(60)));
}

#[test]
fn a_flapping_relay_backs_off_until_it_stays_connected() {
    let now = start();
    let mut machine = machine(now);
    assert!(machine.observe(now, [(&custom(), true)]).is_empty());
    let mut waits = Vec::new();
    let mut connected = now;
    for _ in 0..6 {
        // Each time the relay comes back, it drops again a minute later.
        let (_, wait) = fall_back(&mut machine, connected + secs(60));
        waits.push(wait);
        connected = recover(&mut machine);
    }
    assert_eq!(
        waits,
        vec![
            secs(30),
            secs(60),
            secs(120),
            secs(240),
            secs(300),
            secs(300)
        ]
    );
    // Almost ten minutes connected is not enough to start over.
    let (_, wait) = fall_back(&mut machine, connected + secs(599));
    assert_eq!(wait, secs(300));
    let connected = recover(&mut machine);
    // Ten minutes is.
    let (_, wait) = fall_back(&mut machine, connected + secs(600));
    assert_eq!(wait, secs(30));
}

#[test]
fn a_relay_in_both_sets_is_never_added_or_removed() {
    let now = start();
    let mut machine = FallbackMachine::new(
        [custom(), default_a()].into(),
        defaults(),
        RelayFallbackTimings::default(),
        now,
    );
    assert_eq!(
        machine.tick(now + GRACE),
        vec![
            FallbackAction::InsertRelays(vec![default_b()]),
            FallbackAction::RemoveRelays(vec![custom()]),
        ]
    );
    let probe = started_probe(&machine.observe(now + GRACE, [(&default_b(), true)]));
    assert_eq!(
        machine.probe_finished(now + GRACE + secs(1), probe, true),
        vec![
            FallbackAction::InsertRelays(vec![custom()]),
            FallbackAction::RemoveRelays(vec![default_b()]),
        ]
    );
    // That relay counts as a custom one.
    assert!(
        machine
            .observe(now + GRACE + secs(2), [(&default_a(), true)])
            .is_empty()
    );
    assert_eq!(
        machine.status(),
        RelayRouteStatus::Custom { home: default_a() }
    );
}

#[test]
fn every_tick_at_its_deadline_moves_the_deadline_on() {
    let now = start();
    let mut machine = machine(now);
    let mut probes = 0;
    while probes < 4 {
        let due = machine
            .deadline()
            .expect("the machine waits for a deadline");
        let actions = machine.tick(due);
        assert!(
            machine.deadline().is_none_or(|next| next > due),
            "{actions:?}"
        );
        if let [FallbackAction::StartProbe(probe)] = actions.as_slice() {
            probes += 1;
            assert!(machine.probe_finished(due, *probe, false).is_empty());
        } else {
            // The grace ended: a default relay answers.
            let probe = started_probe(&machine.observe(due, [(&default_a(), true)]));
            assert!(machine.probe_finished(due, probe, false).is_empty());
        }
        assert!(machine.deadline().is_some_and(|next| next > due));
    }
}

/// Short enough to keep the test quick, long enough that a loaded machine
/// still connects and probes in time.
const LIVE_TIMINGS: RelayFallbackTimings = RelayFallbackTimings {
    grace: Duration::from_secs(2),
    probe_timeout: Duration::from_secs(5),
    probe_initial: Duration::from_secs(30),
    probe_max: Duration::from_secs(60),
    stable_reset: Duration::from_secs(600),
};

/// Records every status but `Off`, once per change, until the first
/// fallback.
fn record_until_fallen_back(
    mut statuses: watch::Receiver<RelayStatusUpdate>,
) -> JoinHandle<Vec<RelayRouteStatus>> {
    tokio::spawn(async move {
        let mut seen: Vec<RelayRouteStatus> = Vec::new();
        loop {
            let status = statuses.borrow_and_update().status.clone();
            if status != RelayRouteStatus::Off && seen.last() != Some(&status) {
                seen.push(status.clone());
            }
            if matches!(status, RelayRouteStatus::FallenBack { .. })
                || statuses.changed().await.is_err()
            {
                return seen;
            }
        }
    })
}

/// `expected` appears in `seen` in order, and `seen` starts with its first
/// and ends with its last.
fn assert_in_order(seen: &[RelayRouteStatus], expected: &[RelayRouteStatus]) {
    let mut remaining = seen.iter();
    for status in expected {
        assert!(
            remaining.any(|candidate| candidate == status),
            "{status:?} is missing, in order, from {seen:?}"
        );
    }
    assert_eq!(seen.first(), expected.first(), "{seen:?}");
    assert_eq!(seen.last(), expected.last(), "{seen:?}");
}

#[tokio::test]
async fn the_monitor_falls_back_when_the_custom_relay_goes_down() {
    let (custom_map, custom_url, custom_server) = run_relay_server()
        .await
        .expect("start the custom test relay");
    let (default_map, default_url, default_server) = run_relay_server()
        .await
        .expect("start the default test relay");
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Custom(custom_map))
        .portmapper_config(PortmapperConfig::Disabled)
        .ca_tls_config(CaTlsConfig::insecure_skip_verify())
        .bind()
        .await
        .expect("bind the monitored endpoint");
    // Bound outside `EndpointConfig`, so its relay policy is set here: every relay.
    let _bind = crate::relays::trusted::install(endpoint.id(), None, &RelayChoice::Default);
    // The monitor starts once the custom relay is connected, so its first
    // status is `Custom` and the grace never races the first connection.
    tokio::time::timeout(Duration::from_secs(20), endpoint.online())
        .await
        .expect("the custom relay connects before the monitor starts");
    let custom = CustomRelays::parse(&[custom_url.as_str()])
        .expect("the custom test relay's URL is a custom relay");
    let publisher = RelayStatusPublisher::default();
    let recorder = record_until_fallen_back(publisher.subscribe());
    let mut statuses = publisher.subscribe();
    let monitor = spawn_with_tls(
        endpoint.clone(),
        RelayChoice::Custom(custom),
        default_map,
        LIVE_TIMINGS,
        publisher,
        RelayTls::insecure_for_tests(),
    )
    .expect("preferred relay choice has a monitor");

    tokio::time::timeout(
        Duration::from_secs(20),
        statuses.wait_for(|update| matches!(update.status, RelayRouteStatus::Custom { .. })),
    )
    .await
    .expect("the monitor starts on the custom relay")
    .expect("the publisher lives");
    custom_server
        .shutdown()
        .await
        .expect("stop the custom test relay");
    let seen = tokio::time::timeout(Duration::from_secs(40), recorder)
        .await
        .expect("the monitor falls back in time")
        .expect("the recorder ends");
    assert_in_order(
        &seen,
        &[
            RelayRouteStatus::Custom {
                home: custom_url.clone(),
            },
            RelayRouteStatus::CustomConnecting,
            RelayRouteStatus::FallbackConnecting,
            RelayRouteStatus::FallenBack {
                home: default_url.clone(),
            },
        ],
    );
    // The dropped custom relay leaves every dial of the endpoint; the default stays.
    use crate::relays::unreachable::is_unreachable;
    assert!(is_unreachable(endpoint.id(), &custom_url));
    assert!(!is_unreachable(endpoint.id(), &default_url));

    monitor.shutdown().await.expect("the monitor stops cleanly");
    endpoint.close().await;
    default_server
        .shutdown()
        .await
        .expect("stop the default test relay");
}

#[tokio::test]
async fn the_monitor_ends_when_its_endpoint_closes() {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let custom = CustomRelays::parse(&[format!("https://127.0.0.1:{port}")]).unwrap();
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::custom(custom.urls().iter().cloned()))
        .clear_ip_transports()
        .portmapper_config(PortmapperConfig::Disabled)
        .bind()
        .await
        .expect("bind the monitored endpoint");
    let publisher = RelayStatusPublisher::default();
    let mut statuses = publisher.subscribe();
    let monitor = spawn_relay_fallback(
        endpoint.clone(),
        RelayChoice::Custom(custom),
        RelayMap::empty(),
        RelayFallbackTimings::default(),
        publisher,
    )
    .expect("preferred relay choice has a monitor");
    tokio::time::timeout(
        Duration::from_secs(10),
        statuses.wait_for(|update| update.status == RelayRouteStatus::CustomConnecting),
    )
    .await
    .expect("the monitor starts in time")
    .expect("the publisher lives");

    endpoint.close().await;
    tokio::time::timeout(Duration::from_secs(10), monitor.finished())
        .await
        .expect("the monitor ends once its endpoint closed")
        .expect("the monitor ended without a panic");
}
