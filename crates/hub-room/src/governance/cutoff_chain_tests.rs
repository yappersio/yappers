//! review hunt D2: many forked leaves of one member evaluate with near-linear
//! work.
use super::*;

/// OWN-7: many self-losses of one subject and incarnation, each from its own
/// forked device chain, share one cut key. They must not make the cut graph
/// recompute their component per record, nor the state ask every leave of
/// every other one whether it ended the incarnation first (round 10).
#[test]
fn a_thousand_forked_leaves_stay_near_linear() {
    struct LeafEntropy(u64);
    impl hub_crypto::EntropySource for LeafEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            destination.fill(0);
            let bytes = self.0.to_le_bytes();
            let len = destination.len().min(bytes.len());
            destination[..len].copy_from_slice(&bytes[..len]);
            Ok(())
        }
    }
    let mut timings = Vec::new();
    let mut costs = Vec::new();
    for leaves in [500_usize, 1_000] {
        let mut cast = cast();
        for seed in 0..leaves {
            cast.push(Author {
                key: DeviceKeyBundle::generate(1, &mut LeafEntropy(seed as u64 + 1)).unwrap(),
                account: MEMBER,
                manifest: super::super::MEMBER_MANIFEST,
            });
        }
        let mut story = Story::new(&cast, 9_800, member_bits());
        let (member, _) = join_both(&mut story);
        let mut made = Vec::with_capacity(leaves);
        for leaf in 0..leaves {
            made.push(story.deny(
                5 + leaf,
                RoomScopedDenialKind::MEMBER_LEFT,
                MEMBER,
                Some(member),
                vec![member],
            ));
        }
        let inputs = story.inputs();
        // Timed with the whole-past oracles off (round 10: the enders oracle
        // asks the recursive rule of every leave, quadratic by design); the
        // smaller history is also judged with every oracle on and must agree.
        let checked = (leaves == 500).then(|| verdicts(&evaluate(&inputs)));
        let (evaluator, elapsed) = {
            let _no_oracles = super::without_oracles();
            let started = std::time::Instant::now();
            let evaluator = evaluate(&inputs);
            (evaluator, started.elapsed())
        };
        if let Some(checked) = checked {
            assert_eq!(
                verdicts(&evaluator),
                checked,
                "the oracles judged otherwise"
            );
        }
        timings.push(elapsed);
        costs.push(Cost::of(&evaluator));
        eprintln!(
            "OWN-7 {leaves}: {elapsed:?}, judgments {} cut checks {} causal tests {}",
            evaluator.judgments(),
            evaluator.cut_checks(),
            evaluator.causal_tests()
        );
        for leaf in &made {
            assert_eq!(
                verdict(&evaluator, *leaf),
                GovernanceVerdict::Effective,
                "every concurrent self-leave stands"
            );
        }
        assert!(!evaluator.state().is_member(MEMBER));
    }
    eprintln!("OWN-7 forked leaves, 500 and 1000: {timings:?}, costs {costs:?}");
    // Counted work, not wall time: the timing ratio of a loaded machine passed 3x on a linear
    // history while every count stayed linear. A quadratic history quadruples them.
    assert!(
        costs[1].judgments * 2 <= costs[0].judgments * 5,
        "self-loss judgments grew faster than 2.5x: {costs:?}"
    );
    costs[0].assert_near_linear(&costs[1], "self-loss evaluation");
}

/// Work an evaluator counted on this path: its judgments, the state's settle checks, the
/// records its loss frontiers visited and the newest-loss merges. Deterministic for one history,
/// unlike the time they took; a leave meeting every earlier one would quadruple them.
#[derive(Clone, Copy, Debug)]
struct Cost {
    judgments: u64,
    settle_checks: u64,
    loss_frontier_visits: u64,
    newest_loss_merges: u64,
}

impl Cost {
    fn of(evaluator: &GovernanceEvaluator) -> Self {
        let measured = evaluator.measurements();
        Self {
            judgments: evaluator.judgments(),
            settle_checks: measured.settle_checks,
            loss_frontier_visits: measured.loss_frontier_visits,
            newest_loss_merges: measured.newest_loss_merges,
        }
    }

    fn since(self, before: Self) -> Self {
        Self {
            judgments: self.judgments - before.judgments,
            settle_checks: self.settle_checks - before.settle_checks,
            loss_frontier_visits: self.loss_frontier_visits - before.loss_frontier_visits,
            newest_loss_merges: self.newest_loss_merges - before.newest_loss_merges,
        }
    }

    /// Twice the history may cost at most three times the work in every count.
    fn assert_near_linear(&self, doubled: &Self, what: &str) {
        for (name, small, large) in [
            ("judgments", self.judgments, doubled.judgments),
            ("settle checks", self.settle_checks, doubled.settle_checks),
            (
                "loss frontier visits",
                self.loss_frontier_visits,
                doubled.loss_frontier_visits,
            ),
            (
                "newest-loss merges",
                self.newest_loss_merges,
                doubled.newest_loss_merges,
            ),
        ] {
            assert!(small > 0, "{what}: no {name} counted: {self:?}");
            assert!(
                large <= small * 3,
                "{what}: {name} grew faster than 3x: {self:?} -> {doubled:?}"
            );
        }
    }
}

/// OWN-7 (cuts.rs): forked self-leaves of one incarnation arriving one at a
/// time, after another loss is present, each meet every earlier one on the
/// shared cut key. Twice the leaves must cost about twice the work. Each
/// leave had seen MEMBER's acceptance, whose rule ignores it (round 9), so
/// the acceptance is not judged again per leave; the same build without the
/// skip gives the before numbers.
#[test]
fn forked_leaves_arriving_one_at_a_time_stay_near_linear() {
    let mut timings = Vec::new();
    let mut costs = Vec::new();
    let mut acceptance_judgments = Vec::new();
    for leaves in [300_usize, 600] {
        for skip in [false, true] {
            let _whole = (!skip).then(crate::governance::without_unseen_reads);
            let (elapsed, cost, accepted) = leaves_one_at_a_time(leaves);
            eprintln!("OWN-7 {leaves} one at a time, skip {skip}: {elapsed:?}, {cost:?}");
            if skip {
                timings.push(elapsed);
                costs.push(cost);
                acceptance_judgments.push(accepted);
            }
        }
    }
    eprintln!(
        "OWN-7 forked leaves one at a time, 300 and 600: {timings:?}, costs {costs:?}, acceptance          judgments {acceptance_judgments:?}"
    );
    assert_eq!(
        acceptance_judgments[0], acceptance_judgments[1],
        "a leave judged an acceptance it had seen again"
    );
    // Counted work, not wall time: see `a_thousand_forked_leaves_stay_near_linear`.
    costs[0].assert_near_linear(&costs[1], "one-at-a-time self-losses");
}

/// The one-at-a-time OWN-7 history with `leaves` forked leaves, run with the
/// whole-past oracles off: how long the leaves took, the work they cost, and
/// how often an acceptance was judged meanwhile.
fn leaves_one_at_a_time(leaves: usize) -> (std::time::Duration, Cost, u64) {
    struct LeafEntropy(u64);
    impl hub_crypto::EntropySource for LeafEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            destination.fill(0);
            let bytes = self.0.to_le_bytes();
            let len = destination.len().min(bytes.len());
            destination[..len].copy_from_slice(&bytes[..len]);
            Ok(())
        }
    }
    let mut cast = cast();
    for seed in 0..leaves {
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut LeafEntropy(seed as u64 + 1)).unwrap(),
            account: MEMBER,
            manifest: super::super::MEMBER_MANIFEST,
        });
    }
    let mut story = Story::new(&cast, 9_810, member_bits());
    let (member, third) = join_both(&mut story);
    story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![third],
    );
    let base = story.inputs().len();
    for leaf in 0..leaves {
        story.deny(
            5 + leaf,
            RoomScopedDenialKind::MEMBER_LEFT,
            MEMBER,
            Some(member),
            vec![member],
        );
    }
    let mut inputs = story.inputs();
    let late = inputs.split_off(base);
    let _no_oracles = super::without_oracles();
    let mut evaluator = evaluate(&inputs);
    let accepted_before = accepted_judgments(&evaluator);
    let cost_before = Cost::of(&evaluator);
    let started = std::time::Instant::now();
    for input in late {
        let report = evaluator.insert(vec![input]);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    }
    let elapsed = started.elapsed();
    assert!(!evaluator.state().is_member(MEMBER));
    let measured = evaluator.measurements();
    eprintln!(
        "OWN-7 {leaves} one at a time: judgments {}, judgment {:.1} ms, settle {:.1} ms, cut          refresh {:.1} ms, skips {}; steps {:?}; kinds {:?}",
        evaluator.judgments(),
        measured.judgment_nanos as f64 / 1e6,
        measured.settle_nanos as f64 / 1e6,
        measured.cut_refresh_nanos as f64 / 1e6,
        evaluator.unseen_skips(),
        evaluator.make_present_nanos_by_step(),
        evaluator.judgment_kinds()
    );
    (
        elapsed,
        Cost::of(&evaluator).since(cost_before),
        accepted_judgments(&evaluator) - accepted_before,
    )
}

/// How often an acceptance was judged in `evaluator`.
fn accepted_judgments(evaluator: &GovernanceEvaluator) -> u64 {
    evaluator
        .judgment_kinds()
        .get("TargetInviteAccepted")
        .map_or(0, |(count, _)| *count)
}
