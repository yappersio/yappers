//! Round 9 (OWN-7, P1): a change judges no reader again whose every read of
//! the changed record's bucket ignores it ([`super::super::rules::Unseen`]).
//! Round 10: the kept enders of an incarnation and a join's denial index.
//! Rounds 11 to 13: the live-incarnation index, the reader index, the role
//! extension and the cut index.
//! Each must keep every verdict, for both peers and in every arrival order:
//! the runs "with the skip" use all of them, the runs without use none.
//! Linked as a child of governance/tests.rs.
use super::growth_tests::pruned_first;
use super::*;

/// A fresh evaluator over `stubs` (empty for the keeping peer) given
/// `inputs` in one batch, or one record per batch when `one_at_a_time`.
fn judged(
    room: RoomId,
    stubs: &BTreeMap<RoomOperationId, crate::GovernanceStub>,
    inputs: &[GovernanceInput],
    one_at_a_time: bool,
) -> GovernanceEvaluator {
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    if !stubs.is_empty() {
        evaluator.seed_stubs(stubs.clone());
    }
    // The kept state is built first, so every batch brings it up to date
    // one change at a time (round 11: the denial rows and the Space row
    // set), and it must equal a full build at the end.
    let _ = evaluator.current_state();
    let batches: Vec<Vec<GovernanceInput>> = if one_at_a_time {
        inputs.iter().map(|input| vec![input.clone()]).collect()
    } else {
        vec![inputs.to_vec()]
    };
    for batch in batches {
        let report = evaluator.insert(batch);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    }
    let kept = evaluator.current_state();
    let full = evaluator.state();
    assert_eq!(kept.first_difference(&full), None, "the kept state differs");
    evaluator
}

/// A record's self-leave and self-denial lists as sets: a list is in
/// arrival order, which the reversed runs change.
fn sorted_lists(
    lists: Option<(Vec<RoomOperationId>, Vec<RoomOperationId>)>,
) -> Option<(Vec<RoomOperationId>, Vec<RoomOperationId>)> {
    lists.map(|(mut leaves, mut denials)| {
        leaves.sort_unstable();
        denials.sort_unstable();
        (leaves, denials)
    })
}

// Over all five families (200 seeds), the keeping peer and a peer that
// pruned the first half of the history to stubs each judge it in one batch,
// one record at a time in order, and one record at a time in reverse, with
// the skip on and off. Every verdict and self-denial set of the twelve runs
// must agree with the keeping peer's batch without the skip, and the skip
// must have fired. The oracle that judges every skipped reader again at the
// end of each batch stays on throughout.
#[test]
fn skipping_readers_that_ignore_a_change_keeps_every_verdict() {
    let cast = cast();
    let (mut seeds, mut compared, mut skips) = (0_usize, 0_usize, 0_u64);
    for (family, family_seeds, denials, roles, devices, transfers) in families() {
        for seed in 1..=family_seeds {
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let state = reduce_scoped_space(room, &history).unwrap();
            let inputs = derive(&history, &state).inputs;
            let reference = {
                let _whole = crate::governance::without_unseen_reads();
                let _walk = crate::governance::without_enders_memo();
                let _scan = crate::governance::without_join_denial_index();
                let _live = crate::governance::without_live_incarnation_index();
                let _readers = crate::governance::without_reader_index();
                let _roles = crate::governance::without_role_extension();
                let _cut_index = crate::governance::without_cut_index();
                judged(room, &BTreeMap::new(), &inputs, false)
            };
            let stubs = pruned_first(&reference, &inputs, inputs.len() / 2);
            let kept: Vec<GovernanceInput> = inputs
                .iter()
                .filter(|input| !stubs.contains_key(&input.operation.unsigned.operation_id))
                .cloned()
                .collect();
            let reversed: Vec<GovernanceInput> = kept.iter().rev().cloned().collect();
            let all_reversed: Vec<GovernanceInput> = inputs.iter().rev().cloned().collect();
            seeds += 1;
            for skip in [true, false] {
                let _whole = (!skip).then(crate::governance::without_unseen_reads);
                let _walk = (!skip).then(crate::governance::without_enders_memo);
                let _scan = (!skip).then(crate::governance::without_join_denial_index);
                let _live = (!skip).then(crate::governance::without_live_incarnation_index);
                let _readers = (!skip).then(crate::governance::without_reader_index);
                let _roles = (!skip).then(crate::governance::without_role_extension);
                let _cut_index = (!skip).then(crate::governance::without_cut_index);
                let runs = [
                    ("keep batch", judged(room, &BTreeMap::new(), &inputs, false)),
                    (
                        "keep one by one",
                        judged(room, &BTreeMap::new(), &inputs, true),
                    ),
                    (
                        "keep reversed",
                        judged(room, &BTreeMap::new(), &all_reversed, true),
                    ),
                    ("prune batch", judged(room, &stubs, &kept, false)),
                    ("prune one by one", judged(room, &stubs, &kept, true)),
                    ("prune reversed", judged(room, &stubs, &reversed, true)),
                ];
                for (name, run) in &runs {
                    if skip {
                        skips += run.unseen_skips();
                    } else {
                        assert_eq!(run.unseen_skips(), 0, "{family} seed {seed} {name}");
                    }
                    for input in &inputs {
                        let id = input.operation.unsigned.operation_id;
                        if run.verdict(id).is_none() {
                            continue;
                        }
                        compared += 1;
                        assert_eq!(
                            run.verdict(id),
                            reference.verdict(id),
                            "{family} seed {seed} {name} skip {skip}: {id:?} verdict differs"
                        );
                        assert_eq!(
                            sorted_lists(run.self_denials_of(id)),
                            sorted_lists(reference.self_denials_of(id)),
                            "{family} seed {seed} {name} skip {skip}: {id:?} self-denials differ"
                        );
                    }
                }
            }
        }
    }
    assert_eq!(seeds, 200, "seeds");
    assert!(skips > 0, "the skip never fired");
    eprintln!("unseen skip: {seeds} seeds, {compared} verdicts compared, {skips} skips");
}
