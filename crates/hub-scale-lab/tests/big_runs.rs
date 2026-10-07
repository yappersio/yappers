//! The opt-in big runs (`docs/design/proposals/P-SCALE-LAB.md`, "How to
//! run it"): the member-scaling scenarios at 5,000 and 20,000 members, or
//! at the sizes `SCALE_LAB_SIZES` names, one Space per size. Each scenario's
//! table goes to `target/scale-lab/<scenario>-big.md`; a size today's code
//! cannot build or apply is a row of its own, with the error.
//!
//! ```text
//! cargo test --release -p hub-scale-lab --test big_runs -- --ignored --nocapture
//! SCALE_LAB_SIZES=2000,5000 cargo test --release -p hub-scale-lab --test big_runs -- --ignored --nocapture
//! ```

use hub_scale_lab::{
    big_sizes,
    report::Report,
    scenarios::{self, Scenario},
};

#[test]
#[ignore = "opt-in big run: 5,000 and 20,000 members unless SCALE_LAB_SIZES says otherwise; \
            run it alone, see P-SCALE-LAB.md"]
fn member_scaling_at_big_sizes() {
    let scenarios: [Scenario; 5] = [
        scenarios::MESSAGE_APPLIED,
        scenarios::ROLE_CHANGE,
        scenarios::JOIN,
        scenarios::MESSAGE_SENT,
        scenarios::KICK,
    ];
    let mut reports: Vec<(Scenario, Report)> = scenarios
        .into_iter()
        .map(|scenario| (scenario, scenario.report("-big")))
        .collect();
    for members in big_sizes() {
        for (scenario, result) in scenarios::big_run(members) {
            if members == hub_core::limits::MAX_SPACE_MEMBERS
                && scenario.name == scenarios::JOIN.name
            {
                let cost = result
                    .as_ref()
                    .expect("the real full-size public join must be measured as a typed refusal");
                assert!(cost.label.starts_with("join refused (full)"));
                assert!(cost.events > 0);
                assert_eq!(cost.rows_per_event, 0.0);
                assert_eq!(cost.stored_bytes_per_event, 0.0);
                assert!(cost.tables.is_empty());
            }
            if let Some((_, report)) = reports
                .iter_mut()
                .find(|(known, _)| known.name == scenario.name)
            {
                report.record(result);
            }
        }
    }
    for (scenario, report) in &mut reports {
        if scenario.name == scenarios::JOIN.name {
            report.note("At the full member bound the row is 'join refused (full)': duration measures the owner's public invite returning typed SpaceFull before signing/admission. Exact signed history and heads are checked outside the measurement batch; stored-row/byte delta is zero. Signing-call counts are not a public metric.");
        }
        report.note(
            "Each size is one Space: the scenarios run on it in the order above, so each \
             measures the Space with the earlier runs' events in it.",
        );
        report.write().unwrap_or_else(|error| panic!("{error}"));
    }
}
