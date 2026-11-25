//! P1 (r11 review): a Space's life of joins and leaves, where every leave is
//! a loss with a subject. Its reduced frontier must not walk the whole past,
//! and the settle split must show where the time goes.
use std::time::Instant;

use super::*;

/// One member's leave of `acceptance`, a self-denial.
fn leaves_leave(
    story: &mut SignedPermissionStory<'_>,
    author: usize,
    acceptance: RoomOperationId,
) -> RoomOperationId {
    let body = &story
        .story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == acceptance)
        .expect("the acceptance")
        .unsigned
        .id_body;
    let cutoff = RoomScopedChainCutoff {
        writer_membership_operation_id: None,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
        author_seq: body.author_seq,
        last_operation_id: acceptance,
    };
    let action = RoomScopedControlAction::denial(&RoomScopedDenialAction {
        version: WireVersion::new(),
        kind: RoomScopedDenialKind::MEMBER_LEFT,
        subject_account_id: story.story.builder.cast[author].account,
        grant_operation_id: Some(acceptance),
        cutoffs: BoundedVec::new(vec![cutoff]).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
    .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0xA5; 32]));
    story.control(author, None, action)
}

/// A Space's life in `checkpoints` rounds of 256 records: eight members join
/// and leave, eight role updates (whole losses, the bases) and 224 invites,
/// then a checkpoint at every head. Each round's losses name the previous
/// checkpoint, as a live client's do.
fn checkpoint_life_with_leaves(checkpoints: usize) -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let mut cast = cast();
    let base = cast.len();
    for index in 0..8 {
        let mut account = [0xeb; 32];
        account[..4].copy_from_slice(&(index as u32).to_be_bytes());
        let mut manifest = [0xec; 32];
        manifest[..4].copy_from_slice(&(index as u32).to_be_bytes());
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy((index + 1) as u8)).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: ManifestId::from_bytes(manifest),
        });
    }
    let mut story = SignedPermissionStory::new(&cast, 8821, member_bits());
    let roles: Vec<RoomOperationId> = (0..8_usize)
        .map(|index| {
            story.control(
                0,
                None,
                RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
                    version: WireVersion::new(),
                    name: RoomChannelName::new(format!("leaves role {index}")).unwrap(),
                    permissions: RoomPermissions::NONE,
                    color: None,
                    badge: None,
                    hoist: false,
                    ext: Default::default(),
                })
                .unwrap(),
            )
        })
        .collect();
    let mut previous = None;
    let mut anchor = story.story.genesis;
    let mut ids = Vec::with_capacity(checkpoints);
    for round in 0..checkpoints {
        let mut acceptances = Vec::with_capacity(8);
        for index in 0..8 {
            let author = base + index;
            acceptances.push((author, story.join(author)));
        }
        for (author, acceptance) in acceptances {
            story.parents = Some(vec![anchor]);
            let _ = leaves_leave(&mut story, author, acceptance);
        }
        for (index, role) in roles.iter().enumerate() {
            story.parents = Some(vec![anchor]);
            let _ = story.control(
                index % 2,
                None,
                RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                    version: WireVersion::new(),
                    role_id: *role,
                    name: RoomChannelName::new(format!("leaves role {index} r{round}")).unwrap(),
                    permissions: RoomPermissions::NONE,
                    color: None,
                    badge: None,
                    hoist: false,
                    ext: Default::default(),
                })
                .unwrap(),
            );
        }
        for index in 0..224_u32 {
            // A real account id is a hash, spread over the state's parts
            // (round 11: a counter in the leading bytes put every invited
            // account in one part, so each write copied all of them).
            let target = *blake3::hash(&(round as u32 * 224 + index).to_be_bytes()).as_bytes();
            let _ = story.control(
                0,
                None,
                RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
                    version: WireVersion::new(),
                    target_account_id: AccountId::from_bytes(target),
                    invite_nonce: story.story.builder.nonce(),
                    expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock())
                        .unwrap(),
                    ext: Default::default(),
                })
                .unwrap(),
            );
        }
        let scope_id = derive_room_scope_id(&story.story.space()).unwrap();
        let mut checkpoint_heads: Vec<RoomOperationId> = story
            .story
            .builder
            .chains
            .iter()
            .filter(|((scope, _), _)| *scope == scope_id)
            .map(|(_, (_, id))| *id)
            .collect();
        checkpoint_heads.extend(previous);
        // As the room writer does before it signs (B6): the live state is
        // refreshed first, so the digest does not replay the history.
        let _ = story.evaluator.current_state();
        let digest = story
            .evaluator
            .checkpoint_digest_at(story.story.space(), &checkpoint_heads)
            .unwrap();
        story.parents = Some(checkpoint_heads);
        let checkpoint = story.control(0, None, checkpoint_control(&digest, previous));
        previous = Some(checkpoint);
        anchor = checkpoint;
        ids.push(checkpoint);
    }
    (story.inputs(), ids)
}

/// The incarnation rows one more join and leave of a member computes, after
/// `cycles` joins and leaves, with the kept state brought up to date after
/// each record; the kept state must equal a full build.
fn rows_for_one_more_cycle(cycles: usize) -> u64 {
    let mut cast = cast();
    let author = cast.len();
    cast.push(Author {
        key: DeviceKeyBundle::generate(1, &mut Entropy(0x5a)).unwrap(),
        account: AccountId::from_bytes([0x5b; 32]),
        manifest: ManifestId::from_bytes([0x5c; 32]),
    });
    let mut story = SignedPermissionStory::new(&cast, 1101, member_bits());
    let _ = story.evaluator.current_state();
    let cycle = |story: &mut SignedPermissionStory<'_>| {
        let acceptance = story.join(author);
        let _ = story.evaluator.current_state();
        let _ = leaves_leave(story, author, acceptance);
        let _ = story.evaluator.current_state();
    };
    for _ in 0..cycles {
        cycle(&mut story);
    }
    let (before, checks) = (
        story.evaluator.incarnation_rows_computed(),
        story.evaluator.cut_checks(),
    );
    cycle(&mut story);
    let rows = story.evaluator.incarnation_rows_computed() - before;
    CYCLE_CUT_CHECKS.with(|last| last.set(story.evaluator.cut_checks() - checks));
    let kept = story.evaluator.current_state();
    assert_eq!(kept.first_difference(&story.evaluator.state()), None);
    rows
}

thread_local! {
    /// The cut pairs the last [`rows_for_one_more_cycle`]'s cycle checked.
    static CYCLE_CUT_CHECKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The cut pairs one more join and leave of a member checks after `cycles`
/// of them.
fn cut_checks_for_one_more_cycle(cycles: usize) -> u64 {
    let _ = rows_for_one_more_cycle(cycles);
    CYCLE_CUT_CHECKS.with(std::cell::Cell::get)
}

// Round 13: a member's next leave is checked for cuts against the losses the
// cut index leaves -- none of its earlier leaves, which its frontier holds
// and its incarnation had seen -- not against every earlier leave, as the
// round-12 path did.
#[test]
fn a_leave_checks_only_the_cuts_it_can_make() {
    let _no_oracles = without_oracles();
    let few = cut_checks_for_one_more_cycle(4);
    let many = cut_checks_for_one_more_cycle(16);
    assert_eq!(
        few, many,
        "the cut pairs a leave checks grew with the history"
    );
    let walked = {
        let _cut_index = crate::governance::without_cut_index();
        cut_checks_for_one_more_cycle(16)
    };
    assert!(
        walked >= many + 16,
        "the round-12 path checked {walked}, round 13 {many}"
    );
}

// Round 11: an account's part keeps one row per incarnation, so a join and a
// leave compute the rows of the incarnations they reach -- the new one -- and
// not the account's every earlier incarnation, which the round-10 path did.
#[test]
fn a_join_and_leave_compute_only_the_rows_they_reach() {
    let few = rows_for_one_more_cycle(4);
    let many = rows_for_one_more_cycle(16);
    assert_eq!(few, many, "rows computed per cycle grew with the history");
    assert!(many <= 4, "a cycle computed {many} rows");
    let every = {
        let _rows = crate::governance::without_incarnation_parts();
        rows_for_one_more_cycle(16)
    };
    assert!(every > 16, "the round-10 path computed {every} rows");
}

/// One role's update by the owner, named `name`, with no bits; the kept
/// state, which reads the role's snapshot, is brought up to date after it.
fn role_update(story: &mut SignedPermissionStory<'_>, role: RoomOperationId, name: String) {
    let _ = story.control(
        0,
        None,
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new(name).unwrap(),
            permissions: RoomPermissions::NONE,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let _ = story.evaluator.current_state();
}

/// The readers visited and the role snapshots folded whole for one more
/// update of a role after `updates` of them, with the oracles off.
fn one_more_role_update(updates: usize) -> (u64, u64) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 1203, member_bits());
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("visited role".to_owned()).unwrap(),
            permissions: RoomPermissions::NONE,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for update in 0..updates {
        role_update(&mut story, role, format!("visited role {update}"));
    }
    let (visits, folds) = (
        crate::governance::reader_visits(),
        crate::governance::role_folds(),
    );
    role_update(&mut story, role, "visited role last".to_owned());
    (
        crate::governance::reader_visits() - visits,
        crate::governance::role_folds() - folds,
    )
}

// Round 12: a role's next update visits only the readers it can affect --
// none of its earlier updates, which it had seen -- and extends the role's
// snapshot instead of folding every version again. The round-11 path walks
// every earlier reader and folds the role whole.
#[test]
fn a_role_update_visits_and_folds_only_what_it_reaches() {
    let _no_oracles = without_oracles();
    let few = one_more_role_update(8);
    let many = one_more_role_update(32);
    assert_eq!(few, many, "an update's work grew with the role's history");
    assert_eq!(many.1, 0, "the role was folded whole");
    let walked = {
        let _readers = crate::governance::without_reader_index();
        let _roles = crate::governance::without_role_extension();
        one_more_role_update(32)
    };
    assert!(
        walked.0 > many.0 + 16,
        "the round-11 path visited {walked:?}, round 12 {many:?}"
    );
    assert!(walked.1 > 0, "the round-11 path folded {walked:?}");
}

#[test]
#[ignore = "opt-in P1 measurement: signs H/2H/4H lives of joins, leaves and role updates"]
fn measure_checkpoint_life_with_leaves() {
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let _no_stub_delta = crate::governance::without_stub_delta_cross_check();
    let _no_live = crate::governance::without_live_digest_cross_check();
    let _no_self = crate::governance::without_self_denial_cross_check();
    let _no_self_index = crate::governance::without_self_denial_index();
    let _no_frontier_index = crate::governance::without_frontier_index();
    let _no_frontier_index_check = crate::governance::without_frontier_index_cross_check();
    let _no_reduced = crate::governance::without_reduced_frontier_cross_check();
    let _no_newest = crate::governance::without_newest_loss_cross_check();
    let _no_skip_check = crate::governance::without_unseen_skip_cross_check();
    let _no_rows_check = crate::governance::without_space_rows_cross_check();
    let _no_cut_check = crate::governance::without_cut_index_cross_check();
    let _no_memo_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let mut totals = Vec::new();
    for (checkpoints, round) in [10_usize, 20, 40].into_iter().flat_map(|checkpoints| {
        [
            (checkpoints, 8),
            (checkpoints, 9),
            (checkpoints, 10),
            (checkpoints, 11),
            (checkpoints, 12),
            (checkpoints, 13),
        ]
    }) {
        // The same build as of rounds 8 to 12: without round 9's skip,
        // without round 10's kept enders and denial index, without round
        // 11's incarnation parts, kept Space rows and live-incarnation index,
        // without round 12's reader index and role extension, and without
        // round 13's cut index.
        let _whole = (round < 9).then(crate::governance::without_unseen_reads);
        let _walk = (round < 10).then(crate::governance::without_enders_memo);
        let _scan = (round < 10).then(crate::governance::without_join_denial_index);
        let _rows = (round < 11).then(crate::governance::without_incarnation_parts);
        let _commit = (round < 11).then(crate::governance::without_kept_space_rows);
        let _live = (round < 11).then(crate::governance::without_live_incarnation_index);
        let _readers = (round < 12).then(crate::governance::without_reader_index);
        let _roles = (round < 12).then(crate::governance::without_role_extension);
        let _cut_index = (round < 13).then(crate::governance::without_cut_index);
        let fixture_started = Instant::now();
        let (inputs, ids) = checkpoint_life_with_leaves(checkpoints);
        let fixture_elapsed = fixture_started.elapsed();
        let (visits, finding) = (
            crate::governance::reader_visits(),
            crate::governance::dependents_nanos(),
        );
        let started = Instant::now();
        let evaluator = evaluate(&inputs);
        let elapsed = started.elapsed();
        eprintln!(
            "P1 readers {checkpoints}, round {round}: {} visited, finding them {:.1} ms; {} cut              pairs checked",
            crate::governance::reader_visits() - visits,
            (crate::governance::dependents_nanos() - finding) as f64 / 1e6,
            evaluator.cut_checks()
        );
        let measured = evaluator.measurements();
        let millis = |nanos: u64| nanos as f64 / 1_000_000.0;
        if round == 13 {
            totals.push(elapsed);
        }
        eprintln!(
            "P1 leaves {checkpoints} checkpoints, round {round}, {} records: {elapsed:?}; settle {:.1} ms \
             (check {:.1}, present {:.1}, loss frontier {:.1}, self-denial {:.1}), loss builds {} \
             visits {} bases {} full walks {}; {} checkpoints effect {:?}; fixture {:?}",
            inputs.len(),
            millis(measured.settle_nanos),
            millis(measured.settle_check_nanos),
            millis(measured.settle_present_nanos),
            millis(measured.settle_frontier_nanos),
            millis(measured.self_denial_nanos),
            measured.loss_frontier_builds,
            measured.loss_frontier_visits,
            measured.loss_frontier_bases,
            measured.loss_frontier_full_walks,
            ids.len(),
            ids.iter()
                .map(|id| verdict(&evaluator, *id))
                .collect::<Vec<_>>(),
            fixture_elapsed
        );
        eprintln!(
            "P1 profile {checkpoints}, round {round}: skips {}, judgments {}, judgment {:.1} ms \
             (checkpoint {:.1}, invite {:.1}), cut refresh {:.1} ms, digest replay {:.1} ms, digest stubs {:.1} ms, \
             coverage {:.1} ms, checkpoints seen {:.1} ms; steps {:?}; kinds {:?}",
            evaluator.unseen_skips(),
            evaluator.judgments(),
            millis(measured.judgment_nanos),
            millis(measured.checkpoint_judgment_nanos),
            millis(measured.invite_judgment_nanos),
            millis(measured.cut_refresh_nanos),
            millis(measured.digest_replay_nanos),
            millis(measured.digest_stubs_nanos),
            millis(measured.coverage_nanos),
            millis(measured.checkpoints_seen_nanos),
            evaluator.make_present_nanos_by_step(),
            evaluator.judgment_kinds()
        );
        eprintln!(
            "P1 digest {checkpoints}, round {round}: replays {}, extensions {} ({} records), fresh              {}, live {}; frontier {:.1} ms, extension insert {:.1} ms, replay insert {:.1} ms,              nested coverage {:.1} ms, current state {:.1} ms, rows {:.1} ms, state commit              {:.1} ms",
            measured.digest_replays,
            measured.digest_extensions,
            measured.digest_extended_records,
            measured.digest_fresh_builds,
            measured.live_digest_uses,
            millis(measured.digest_frontier_nanos),
            millis(measured.digest_extension_insert_nanos),
            millis(measured.digest_replay_insert_nanos),
            millis(measured.digest_nested_coverage_nanos),
            millis(measured.digest_current_state_nanos),
            millis(measured.digest_row_encode_nanos),
            millis(measured.digest_state_commit_nanos),
        );
        eprintln!(
            "P1 nested {checkpoints}, round {round}: {:?}",
            evaluator.kept_digest_profile()
        );
    }
    eprintln!(
        "P1 totals as of round 13, 10/20/40 checkpoints: {totals:?}, ratios {:.2} / {:.2}",
        totals[1].as_secs_f64() / totals[0].as_secs_f64(),
        totals[2].as_secs_f64() / totals[1].as_secs_f64()
    );
}
