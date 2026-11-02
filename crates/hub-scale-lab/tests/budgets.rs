//! The budget tests (`docs/design/proposals/P-SCALE-LAB.md`, "The budget
//! rule"): each measures its scenario at two sizes, writes the report to
//! `target/scale-lab/<scenario>.md`, and asserts that the larger costs at
//! most 1.5 times the smaller in rows, stored bytes and warm time.
//!
//! A path known to grow today is `#[ignore]`d with its finding, so the
//! suite stays green and the debt stays visible; enable it when the
//! finding is fixed. `cargo test -p hub-scale-lab --test budgets --
//! --ignored --nocapture` runs them all and shows how far each is off.

use hub_scale_lab::{
    LabResult, NORMAL_SIZES,
    measure::{EventCost, assert_budget},
    scenarios::{self, Scenario},
};

#[path = "support/budget_lifecycle.rs"]
mod budget_lifecycle;

fn measured<T>(result: LabResult<T>) -> T {
    result.unwrap_or_else(|error| panic!("{error}"))
}

/// Reports `costs` under `scenario`, then holds `large` to `small`'s budget.
fn judge(scenario: Scenario, small: &EventCost, large: &EventCost, costs: &[&EventCost]) {
    let mut report = scenario.report("");
    for cost in costs {
        report.push((*cost).clone());
    }
    measured(report.write());
    assert_budget(scenario.name, small, large);
}

/// `measure` at both normal sizes.
fn by_members<T>(measure: fn(usize) -> LabResult<T>) -> [T; 2] {
    NORMAL_SIZES.map(|members| measured(measure(members)))
}

#[test]
fn a_message_applied_stays_flat_from_50_to_500_members() {
    let _lifecycle = budget_lifecycle::lock();
    let [small, large] = by_members(scenarios::message_applied);
    judge(
        scenarios::MESSAGE_APPLIED,
        &small,
        &large,
        &[&small, &large],
    );
}

#[test]
fn a_join_applied_stays_flat_from_50_to_500_members() {
    let _lifecycle = budget_lifecycle::lock();
    let [small, large] = by_members(scenarios::join);
    judge(scenarios::JOIN, &small, &large, &[&small, &large]);
}

#[test]
fn a_role_change_applied_stays_flat_from_50_to_500_members() {
    let _lifecycle = budget_lifecycle::lock();
    let [small, large] = by_members(scenarios::role_change);
    judge(scenarios::ROLE_CHANGE, &small, &large, &[&small, &large]);
}

#[test]
#[ignore = "R-STORE-3: opening a Space store still grows with its history (33.5 ms at 10x \
           against 15.8 ms at 1x); P1.4 removes the remaining open-time work"]
fn a_start_stays_flat_from_1x_to_10x_space_history() {
    let _lifecycle = budget_lifecycle::lock();
    let small = measured(scenarios::space_start(1));
    let large = measured(scenarios::space_start(10));
    judge(scenarios::SPACE_START, &small, &large, &[&small, &large]);
}

#[test]
fn a_message_applied_stays_flat_from_10_to_50_spaces() {
    let _lifecycle = budget_lifecycle::lock();
    let (message_10, start_10) = measured(scenarios::many_spaces(10));
    let (message_50, start_50) = measured(scenarios::many_spaces(50));
    let mut report = scenarios::MANY_SPACES.report("");
    for (kind, cost) in [
        ("message", &message_10),
        ("message", &message_50),
        ("start", &start_10),
        ("start", &start_50),
    ] {
        let mut cost = cost.clone();
        cost.label = format!("{kind}, {}", cost.label);
        report.push(cost);
    }
    measured(report.write());
    assert_budget(scenarios::MANY_SPACES.name, &message_10, &message_50);
}

#[test]
#[ignore = "A-15: every loss re-keys every channel with one sealed key per reader device, \
            and A-11: the denial reads the whole Space scope; enable when fixed"]
fn a_kick_with_rotation_stays_flat_from_50_to_500_members() {
    let _lifecycle = budget_lifecycle::lock();
    let [(owner_small, reader_small), (owner_large, reader_large)] =
        by_members(scenarios::kick_with_rotation);
    let costs = [&owner_small, &owner_large, &reader_small, &reader_large];
    judge(scenarios::KICK, &owner_small, &owner_large, &costs);
    assert_budget(scenarios::KICK.name, &reader_small, &reader_large);
}

#[test]
#[ignore = "A-2: the Space mailbox fan-out builds one entry and one sealed key slot per \
            member device; enable when fixed (this measures the author's store work, the \
            batch itself needs the probe P-SCALE-LAB names)"]
fn a_message_sent_stays_flat_from_50_to_500_members() {
    let _lifecycle = budget_lifecycle::lock();
    let [small, large] = by_members(scenarios::message_sent);
    judge(scenarios::MESSAGE_SENT, &small, &large, &[&small, &large]);
}

#[test]
fn the_channel_list_per_message_stays_flat_from_1x_to_10x_history() {
    let _lifecycle = budget_lifecycle::lock();
    let small = measured(scenarios::channel_list_per_message(1));
    let large = measured(scenarios::channel_list_per_message(10));
    judge(scenarios::CHANNEL_LIST, &small, &large, &[&small, &large]);
}

#[tokio::test]
#[ignore = "A-5: every DM appends to the never-pruned account log and rebuilds the whole \
            account view; enable when fixed"]
#[expect(
    clippy::await_holding_lock,
    reason = "Serializes process-wide allocation counters for the entire asynchronous measurement."
)]
async fn a_dm_stays_flat_from_1x_to_10x_account_history() {
    let _lifecycle = budget_lifecycle::lock();
    let small = measured(scenarios::dm(1).await);
    let large = measured(scenarios::dm(10).await);
    let mut report = scenarios::DM.report("");
    for (kind, cost) in [
        ("sent", &small.sent),
        ("sent", &large.sent),
        ("received", &small.received),
        ("received", &large.received),
        ("start", &small.start),
        ("start", &large.start),
    ] {
        let mut cost = cost.clone();
        cost.label = format!("{kind}, {}", cost.label);
        report.push(cost);
    }
    measured(report.write());
    assert_budget("a DM sent", &small.sent, &large.sent);
    assert_budget("a DM received", &small.received, &large.received);
    assert_budget("a start with DM history", &small.start, &large.start);
}
