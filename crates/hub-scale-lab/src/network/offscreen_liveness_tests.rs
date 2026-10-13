//! A degree-two component must not become a permanent routing island.
//! The transport initially permits exactly two disjoint four-device rings;
//! healing restores every link without restarting a runtime or its store.
use super::*;

#[tokio::test(start_paused = true)]
async fn offscreen_two_link_components_deliver_after_links_heal() {
    components_deliver_after_links_heal(&[4, 4]).await;
}

#[tokio::test(start_paused = true)]
async fn twelve_offscreen_devices_deliver_across_eight_and_four_components() {
    components_deliver_after_links_heal(&[8, 4]).await;
}

async fn components_deliver_after_links_heal(rings: &[usize]) {
    let clock = LabClock::following_wall();
    let spec = NetworkSpec {
        online: rings.iter().sum(),
        members: rings.iter().sum(),
        spaces: 2,
        channels: 1,
        messages_per_channel: 1,
        link_delay: Duration::from_millis(50),
    };
    let nodes = build_nodes(&format!("offscreen-two-rings-{}", spec.online), spec.online).unwrap();
    let space = build_space(&clock, &nodes, spec, 0).unwrap();
    let endpoints: Vec<_> = nodes
        .iter()
        .map(|node| node.identity.iroh_endpoint_id())
        .collect();
    let neighbors = |index: usize| {
        let mut first = 0;
        for &count in rings {
            if index < first + count {
                let offset = index - first;
                return [
                    first + (offset + count - 1) % count,
                    first + (offset + 1) % count,
                ];
            }
            first += count;
        }
        unreachable!("node outside the configured rings")
    };
    let network = MemoryNetwork::new().with_link_delay(spec.link_delay);
    let mut cut_links = Vec::new();
    for left in 0..nodes.len() {
        for right in left + 1..nodes.len() {
            if !neighbors(left).contains(&right) {
                network.partition(endpoints[left], endpoints[right]);
                cut_links.push((left, right));
            }
        }
    }
    let mut runtimes = Vec::new();
    for node in &nodes {
        // Explicitly told, with no Space on screen: native offscreen budgeting,
        // not the headless compatibility fallback's unbounded inbound graph.
        node.app()
            .unwrap()
            .scoped_rooms()
            .set_on_screen(None, None)
            .unwrap();
        let endpoint = node.identity.iroh_endpoint_id();
        runtimes.push(LabSessionRuntime::spawn(
            Arc::clone(node.app().unwrap()),
            node.identity,
            Arc::clone(node.device.signing()),
            network.dialer(endpoint) as Arc<dyn ScopedDialer>,
            network.listen(endpoint, ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        ));
    }
    tokio::time::timeout(SETTLE_BOUND, async {
        loop {
            let mut ready = true;
            for (index, runtime) in runtimes.iter().enumerate() {
                let expected: BTreeSet<_> = neighbors(index)
                    .into_iter()
                    .map(|peer| nodes[peer].account_id())
                    .collect();
                let peers: BTreeSet<_> = runtime
                    .connected_peers(space.room_id)
                    .await
                    .into_iter()
                    .collect();
                let budget = runtime.session_budget_snapshot().await;
                ready &= peers == expected
                    && budget.budget_enforced
                    && budget.fallback == "none"
                    && budget.off_screen_live == 2
                    && budget.in_flight == 0;
            }
            if ready {
                break;
            }
            tokio::time::sleep(DELIVERY_POLL).await;
        }
    })
    .await
    .expect("each real runtime must establish exactly its two ring neighbors");

    // Let ordinary startup/service transients expire before restoring links.
    // This is setup, not part of the measured message's ten-second bound.
    tokio::time::sleep(Duration::from_secs(35)).await;
    for (index, runtime) in runtimes.iter().enumerate() {
        let peers: BTreeSet<_> = runtime
            .connected_peers(space.room_id)
            .await
            .into_iter()
            .collect();
        let expected: BTreeSet<_> = neighbors(index)
            .into_iter()
            .map(|peer| nodes[peer].account_id())
            .collect();
        assert_eq!(peers, expected, "setup must retain both closed rings");
        let budget = runtime.session_budget_snapshot().await;
        assert_eq!(budget.off_screen_live, 2, "persistent degree stays two");
        assert_eq!(budget.in_flight, 0, "no unresolved setup dial");
        assert_eq!(budget.planned_persistent_slots, 2, "allocation stays two");
        assert!(budget.requested_off_screen_limit <= 24);
    }
    for (left, right) in cut_links {
        network.heal(endpoints[left], endpoints[right]);
    }
    // Expire the existing ordinary failed-dial cooldown before the measured
    // send, so a refusal from the setup partition is not its missing premise.
    // Each partitioned pair's redial backoff doubles up to the runtime's
    // 60 s cap (full jitter), and maintenance rounds skip a member in it: a
    // shorter wait left every candidate of the source blocked, its rounds
    // ending without a dial every 10 s.
    tokio::time::sleep(Duration::from_secs(65)).await;
    let wire = WireCount::default();
    let spaces = [space];
    let run = Run {
        link_delay: spec.link_delay,
        clock: &clock,
        nodes: &nodes,
        spaces: &spaces,
        runtimes: &runtimes,
        wire: &wire,
    };
    let completed_before = runtimes[0].session_budget_snapshot().await.completed_visits;
    let (scope, operation, first_sent_at) =
        run.send(&spaces[0], 0, "after the rings heal").unwrap();
    let receivers: Vec<_> = (1..nodes.len()).collect();
    // Observe the sender's completion concurrently with first-message delivery.
    // Waiting for every peer to become idle can outlast the sender's floor;
    // this phase proves prompt fresh delivery after sender-round completion,
    // with other peers' temporary sessions allowed, not global idle cooldown.
    let after_source_completion = async {
        let completed = tokio::time::timeout(DELIVERY_BOUND, async {
            loop {
                let budget = runtimes[0].session_budget_snapshot().await;
                if budget.completed_visits > completed_before {
                    break;
                }
                tokio::time::sleep(DELIVERY_POLL).await;
            }
        })
        .await;
        if completed.is_err() {
            for (index, runtime) in runtimes.iter().enumerate() {
                eprintln!(
                    "source round missing: node={index}, budget={:?}",
                    runtime.session_budget_snapshot().await
                );
            }
        }
        completed.expect("a current authenticated source opening round must actually complete");
        if spec.online != 12 {
            return None;
        }
        let completed_at = runtimes[0]
            .room_visit_completion_at(spaces[0].room_id)
            .await
            .expect("the real source room has successful visit accounting");
        assert!(
            completed_at >= first_sent_at,
            "completion evidence must follow the first actual signed operation"
        );
        // Author synchronously after reading the actual timestamp. No global
        // settlement or diagnostic await separates completion and this send.
        let (scope, operation, sent_at) = run
            .send(&spaces[0], 0, "fresh after source completed opening")
            .unwrap();
        let completion_age = sent_at.duration_since(completed_at);
        assert!(
            completion_age < Duration::from_secs(10),
            "the second actual send must meet the source's unexpired completion floor; actual age={completion_age:?}"
        );
        eprintln!(
            "second source-round phase: operation={operation:?}, actual source completion age={completion_age:?}; other peers may still hold temporary sessions"
        );
        let deliveries = run
            .arrivals(&receivers, scope, operation, sent_at, ANY_SPACE_GATE)
            .await
            .unwrap();
        Some((operation, deliveries))
    };
    let (deliveries, second) = tokio::join!(
        run.arrivals(&receivers, scope, operation, first_sent_at, ANY_SPACE_GATE),
        after_source_completion,
    );
    let deliveries = deliveries.unwrap();
    let missing: Vec<_> = (1..nodes.len())
        .zip(&deliveries)
        .filter_map(|(index, delivery)| delivery.is_none().then_some(index))
        .collect();
    for (index, runtime) in runtimes.iter().enumerate() {
        eprintln!(
            "healed offscreen graph: node={index}, peers={:?}, budget={:?}",
            runtime.connected_peers(spaces[0].room_id).await,
            runtime.session_budget_snapshot().await,
        );
    }
    // The Space settles once the operations are delivered: every temporary
    // visit closes, each runtime returns to its persistent degree of two, and
    // no runtime owes maintenance -- uncovered activity, a round, or a failed
    // round's retry backoff. A runtime with no visit live can still owe a
    // round (its last one failed, or the floor paces the next), so idle is
    // measured from here, not from the first instant without a live visit.
    let settle_started = Instant::now();
    let converged = tokio::time::timeout(SETTLE_BOUND, async {
        loop {
            let mut settled = true;
            for runtime in &runtimes {
                let budget = runtime.session_budget_snapshot().await;
                settled &= budget.visits_live == 0
                    && budget.in_flight == 0
                    && budget.off_screen_live == 2
                    && budget.maintenance_dirty_rooms == 0
                    && budget.maintenance_rounds == 0
                    && budget.visit_retries_pending == 0;
            }
            if settled {
                break;
            }
            tokio::time::sleep(DELIVERY_POLL).await;
        }
    })
    .await;
    eprintln!("settled after {:?}", settle_started.elapsed());
    // And it stays idle: three more floors without traffic start no visit.
    let mut idle_visits = Vec::new();
    if converged.is_ok() {
        let mut before = Vec::new();
        for runtime in &runtimes {
            let budget = runtime.session_budget_snapshot().await;
            before.push(budget.completed_visits + budget.failed_visits);
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
        for (index, runtime) in runtimes.iter().enumerate() {
            let budget = runtime.session_budget_snapshot().await;
            let ended = budget.completed_visits + budget.failed_visits - before[index];
            if ended > 0 || budget.visits_live > 0 || budget.maintenance_dirty_rooms > 0 {
                idle_visits.push((
                    index,
                    ended,
                    budget.visits_live,
                    budget.maintenance_dirty_rooms,
                ));
            }
        }
    }
    for (index, runtime) in runtimes.iter().enumerate() {
        eprintln!(
            "idle offscreen graph: node={index}, peers={:?}, budget={:?}",
            runtime.connected_peers(spaces[0].room_id).await,
            runtime.session_budget_snapshot().await,
        );
    }
    // Shutdown is outside the immutable measurement, including the red case.
    for runtime in runtimes {
        assert!(runtime.shutdown().await);
    }
    assert!(
        deliveries
            .iter()
            .all(|delivery| delivery.is_some_and(|latency| latency <= ANY_SPACE_GATE)),
        "authenticated operation {operation:?} must reach every member within \
         the unchanged {ANY_SPACE_GATE:?} bound after healing; missing={missing:?}"
    );
    if let Some((operation, deliveries)) = second {
        let missing: Vec<_> = (1..nodes.len())
            .zip(&deliveries)
            .filter_map(|(index, delivery)| delivery.is_none().then_some(index))
            .collect();
        assert!(
            deliveries
                .iter()
                .all(|delivery| delivery.is_some_and(|latency| latency <= ANY_SPACE_GATE)),
            "fresh authenticated operation {operation:?} must reach every member within \
             the unchanged {ANY_SPACE_GATE:?} bound after being authored within the source's old completion floor; missing={missing:?}"
        );
    }
    assert!(
        converged.is_ok(),
        "temporary sessions must close, every runtime return to its persistent degree and \
         finish its maintenance within {SETTLE_BOUND:?} once the operations are delivered"
    );
    assert!(
        idle_visits.is_empty(),
        "a settled Space must start no visit and admit no uncovered activity \
         (node, visits ended, visits live, dirty rooms): {idle_visits:?}"
    );
}
