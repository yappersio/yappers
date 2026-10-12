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
    tokio::time::sleep(Duration::from_secs(35)).await;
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
    let first_started = Instant::now();
    let mut second = None;
    let (operation, deliveries) = run
        .deliver(&spaces[0], 0, "after the rings heal", ANY_SPACE_GATE)
        .await
        .unwrap();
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
    if missing.is_empty() {
        tokio::time::timeout(DELIVERY_BOUND, async {
            loop {
                let budget = runtimes[0].session_budget_snapshot().await;
                if budget.completed_visits > completed_before {
                    break;
                }
                tokio::time::sleep(DELIVERY_POLL).await;
            }
        })
        .await
        .expect("a current authenticated opening round must actually complete");
    }
    if spec.online == 12 && missing.is_empty() {
        tokio::time::timeout(DELIVERY_BOUND, async {
            loop {
                let mut closed = true;
                for runtime in &runtimes {
                    let budget = runtime.session_budget_snapshot().await;
                    closed &= budget.visits_live == 0
                        && budget.in_flight == 0
                        && budget.off_screen_live == 2;
                }
                if closed {
                    break;
                }
                tokio::time::sleep(DELIVERY_POLL).await;
            }
        })
        .await
        .expect("all bounded visits must close before the second send");
        // The first send's baseline was read before first_started, and the
        // source's completed counter increased after it. Its last completion
        // therefore occurred at or after first_started. This elapsed value is
        // a strict upper bound on completion age: the real ten-second floor
        // is still unexpired, without a new snapshot mutation/test setter.
        let completion_age_upper_bound = first_started.elapsed();
        assert!(
            completion_age_upper_bound < Duration::from_secs(10),
            "second phase must positively meet an unexpired completion floor; age upper bound={completion_age_upper_bound:?}"
        );
        eprintln!(
            "second phase: first={operation:?}, source completion age <= {completion_age_upper_bound:?}, all visits closed"
        );
        for (index, runtime) in runtimes.iter().enumerate() {
            eprintln!(
                "second pre-send graph: node={index}, peers={:?}, budget={:?}",
                runtime.connected_peers(spaces[0].room_id).await,
                runtime.session_budget_snapshot().await
            );
        }
        // Existing ordinary/same-head floor is deliberately unchanged for
        // this failing-first phase. This is a new actual signed operation.
        second = Some(
            run.deliver(
                &spaces[0],
                0,
                "fresh after completed opening",
                ANY_SPACE_GATE,
            )
            .await
            .unwrap(),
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
             the unchanged {ANY_SPACE_GATE:?} bound while the old completion floor is unexpired; missing={missing:?}"
        );
    }
}
