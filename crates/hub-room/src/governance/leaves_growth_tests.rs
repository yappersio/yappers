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
    .unwrap();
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
            let mut target = [0xed; 32];
            target[..4].copy_from_slice(&(round as u32 * 224 + index).to_be_bytes());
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
    let _no_memo_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let mut totals = Vec::new();
    for (checkpoints, round) in [10_usize, 20, 40]
        .into_iter()
        .flat_map(|checkpoints| [(checkpoints, 8), (checkpoints, 9), (checkpoints, 10)])
    {
        // The same build as of rounds 8, 9 and 10: without round 9's skip,
        // and without round 10's kept enders and denial index.
        let _whole = (round < 9).then(crate::governance::without_unseen_reads);
        let _walk = (round < 10).then(crate::governance::without_enders_memo);
        let _scan = (round < 10).then(crate::governance::without_join_denial_index);
        let fixture_started = Instant::now();
        let (inputs, ids) = checkpoint_life_with_leaves(checkpoints);
        let fixture_elapsed = fixture_started.elapsed();
        let started = Instant::now();
        let evaluator = evaluate(&inputs);
        let elapsed = started.elapsed();
        let measured = evaluator.measurements();
        let millis = |nanos: u64| nanos as f64 / 1_000_000.0;
        if round == 10 {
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
        "P1 totals as of round 10, 10/20/40 checkpoints: {totals:?}, ratios {:.2} / {:.2}",
        totals[1].as_secs_f64() / totals[0].as_secs_f64(),
        totals[2].as_secs_f64() / totals[1].as_secs_f64()
    );
}
