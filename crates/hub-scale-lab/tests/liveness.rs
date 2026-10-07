//! The liveness gates (ADR 0056, `docs/design/proposals/P-SCALE-LAB.md`
//! step 2): real devices running their session runtimes over one in-memory
//! network on a paused clock, each run written to
//! `target/scale-lab/<name>.md`. An open-channel message reaches the
//! devices viewing it within about 0.5 s (95th percentile), a message in
//! any Space reaches every member device within 10 s (hard), a mention
//! reaches its device within about 2 s, and every online member shows
//! online within 10 s of the session graph forming.
//!
//! The ordinary run is 12 devices; the bigger one is ignored:
//!
//! ```text
//! cargo test --release -p hub-scale-lab --test liveness -- --ignored --nocapture
//! ```

use std::time::Duration;

use hub_scale_lab::network::{LivenessRun, NetworkSpec, liveness, liveness_counter_probe};

/// One-way link delay: a 100 ms round trip, the G2 gate's normal profile.
const LINK_DELAY: Duration = Duration::from_millis(50);

/// The liveness-tail counter tests' spec: 12 devices, tiny history, so a
/// counter family's wiring shows without a big run's cost.
fn counters_spec() -> NetworkSpec {
    NetworkSpec {
        online: 12,
        members: 12,
        spaces: 2,
        channels: 1,
        messages_per_channel: 1,
        link_delay: LINK_DELAY,
    }
}

/// Enforces every 12-device gate after five consecutive F1 runs passed.
/// The optional 40-device run retains its existing report-only open-channel
/// status until the coordinator explicitly asks to enforce that larger gate.
fn judge(name: &str, run: &LivenessRun, enforce_open: bool) {
    run.write(name).unwrap_or_else(|error| panic!("{error}"));
    let mut violations = run.violations();
    if enforce_open {
        if !run
            .measured
            .open_channel
            .iter()
            .all(|delivery| delivery.is_some_and(|latency| latency <= Duration::from_secs(10)))
        {
            violations.push("open channel: a delivery missing or over the 10 s hard bound".into());
        }
    } else {
        violations.retain(|violation| {
            if violation.starts_with("open channel") {
                eprintln!("{name} (larger run, reported only): {violation}");
                false
            } else {
                true
            }
        });
    }
    assert!(
        violations.is_empty(),
        "{name} missed: {}",
        violations.join("; ")
    );
}

#[tokio::test(start_paused = true)]
async fn twelve_devices_hold_the_liveness_budget() {
    let spec = NetworkSpec {
        online: 12,
        members: 12,
        spaces: 2,
        channels: 2,
        messages_per_channel: 5,
        link_delay: LINK_DELAY,
    };
    let run = liveness("liveness-12", spec)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    judge("liveness-12", &run, true);
}

/// One isolated multi-device run verifies real non-zero counter production. The focused
/// derivation/unit tests cover individual floor, rejection and rotation edge cases.
#[tokio::test(start_paused = true)]
async fn liveness_counters_measure_a_nonzero_multi_device_window() {
    let run = liveness_counter_probe("liveness-counters-isolated", counters_spec())
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    judge("liveness-counters-isolated", &run, true);
    let counters = &run.measured.message_counters;
    assert!(counters.grafts_sent > 0, "no real graft sent: {counters:?}");
    assert!(
        counters.grafts_answered > 0,
        "no real graft answered: {counters:?}"
    );
    assert!(
        counters.graft_answered_operations > 0,
        "no real nonempty graft answer measured: {counters:?}"
    );
    assert!(
        counters.grafts_admitted + counters.grafts_dropped > 0,
        "no real graft verdict measured: {counters:?}"
    );
    assert!(
        counters.repair_asks > 0,
        "no real repair ask measured: {counters:?}"
    );
    assert!(
        counters.repair_answers.values().sum::<u64>() > 0,
        "no real repair answer measured: {counters:?}"
    );
}

#[tokio::test(start_paused = true)]
#[ignore = "bigger liveness run: 40 devices online of 500 members in 3 Spaces; \
            run it alone, see P-SCALE-LAB.md"]
async fn forty_devices_of_five_hundred_members_hold_the_liveness_budget() {
    let spec = NetworkSpec {
        online: 40,
        members: 500,
        spaces: 3,
        channels: 3,
        messages_per_channel: 10,
        link_delay: LINK_DELAY,
    };
    let run = liveness("liveness-40-of-500", spec)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    judge("liveness-40-of-500", &run, false);
}
