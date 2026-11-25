//! G0: the growth fixtures and measurements of the governance audit
//! (2026-11-17), plus the r12 regressions they cover: B6 and B7's live-state
//! digest, A3's self-denial index, and A4/A5's frontier cache (readiness
//! lane), and R1/R2's rules-lane subject-memo and shared-loss measurements.
//! Linked as a child of governance/tests.rs.
use std::time::{Duration, Instant};

use hub_core::{
    room_join_link::RoomJoinLinkCreatedAction,
    room_permissions::RoomPermissions,
    room_scoped_control::{
        RoomChannelAccessGrantedAction, RoomChannelAccessRevokedAction, RoomRoleDefinedAction,
        RoomRoleUpdatedAction,
    },
    wire::Ed25519PublicKey,
};

use super::*;
use crate::governance::replaceable;

/// The G0 measurement's scale factors: `1`, `2`, `4` (512, 1,024, 2,048
/// records), or one of them from `HUB_GROWTH_SCALE` so a run measures a size
/// in a fresh process instead of on the heap the previous size left.
fn measurement_scales() -> Vec<usize> {
    std::env::var("HUB_GROWTH_SCALE")
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or_else(|| vec![1, 2, 4], |scale| vec![scale])
}

/// Live checkpoints on a history of `checkpoints` rounds of 256 records: the
/// insert time of each checkpoint, in order, and how many digests came from
/// the live state and from a fresh replay.
fn live_checkpoint_times(checkpoints: usize) -> (Vec<Duration>, u64, u64) {
    let (inputs, ids) = checkpoint_life_fixture(checkpoints);
    live_checkpoint_times_on(inputs, ids)
}

/// [`live_checkpoint_times`] on an already built history.
fn live_checkpoint_times_on(
    inputs: Vec<GovernanceInput>,
    ids: Vec<RoomOperationId>,
) -> (Vec<Duration>, u64, u64) {
    let checkpoints = ids.len();
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    // As the app's room state does: the live state is kept from here on.
    let _ = evaluator.current_state();
    let checkpoint_ids: BTreeSet<RoomOperationId> = ids.iter().copied().collect();
    let mut times = Vec::with_capacity(checkpoints);
    let mut pending = Vec::new();
    let mut now = NOW_MS;
    for input in inputs {
        let operation_id = input.operation.unsigned.operation_id;
        if !checkpoint_ids.contains(&operation_id) {
            pending.push(input);
            continue;
        }
        if !pending.is_empty() {
            let report = evaluator.insert(std::mem::take(&mut pending));
            assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        }
        let started = Instant::now();
        let report = evaluator.insert(vec![input]);
        times.push(started.elapsed());
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        // Hold the just-written checkpoint's frontier for the next coverage
        // step: the trim keeps a pin for it, and a test that measured a
        // trimmed one would otherwise re-derive it under the kept-coverage
        // lock.
        let _ = evaluator.derive_checkpoint_frontier(operation_id);
        // Live use: the next checkpoint is minutes later, so the kept nested
        // evaluator is released; B7 must not depend on it.
        now += 61_000;
        evaluator.set_now(now);
        evaluator.release_digest_scratch(now);
        assert!(
            !evaluator.has_kept_digest(),
            "the kept digest evaluator must be gone after 61 s idle"
        );
    }
    for id in &ids {
        assert_eq!(
            verdict(&evaluator, *id),
            GovernanceVerdict::Effective,
            "a live checkpoint lost its effect"
        );
    }
    let measured = evaluator.measurements();
    (
        times,
        measured.live_digest_uses,
        measured.digest_fresh_builds,
    )
}

/// A linear owner-authored history of `records` records with a checkpoint at
/// every 256th, and `role_updates` updates of one role mixed in. Every record
/// names the one before it, so a checkpoint at its heads covers every present
/// record: B6's live case.
fn linear_history(
    records: usize,
    role_updates: usize,
) -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 7001, member_bits());
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("growth role".into()).unwrap(),
            permissions: RoomPermissions::PIN_MESSAGES,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let mut last = role;
    let mut previous = None;
    let mut checkpoints = Vec::new();
    let mut updates = 0_usize;
    while story.story.history().len() < records {
        story.parents = Some(vec![last]);
        last = if story.story.history().len().is_multiple_of(256) {
            let mut heads = vec![last];
            heads.extend(previous);
            let _ = story.evaluator.current_state();
            let digest = story
                .evaluator
                .checkpoint_digest_at(story.story.space(), &heads)
                .unwrap();
            story.parents = Some(heads);
            let checkpoint = story.control(0, None, checkpoint_control(&digest, previous));
            previous = Some(checkpoint);
            checkpoints.push(checkpoint);
            checkpoint
        } else if updates < role_updates {
            updates += 1;
            if updates.is_multiple_of(4) {
                story.everyone(if updates.is_multiple_of(8) {
                    member_bits()
                } else {
                    member_bits().union(RoomPermissions::PIN_MESSAGES)
                })
            } else {
                story.control(
                    0,
                    None,
                    RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                        version: WireVersion::new(),
                        role_id: role,
                        name: RoomChannelName::new(format!("growth role {updates}")).unwrap(),
                        permissions: RoomPermissions::PIN_MESSAGES,
                        color: None,
                        badge: None,
                        hoist: false,
                        ext: Default::default(),
                    })
                    .unwrap(),
                )
            }
        } else if story.story.history().len().is_multiple_of(64) {
            let action = RoomJoinLinkCreatedAction {
                version: WireVersion::new(),
                link_key: Ed25519PublicKey::from_bytes(story.story.builder.nonce()),
                expires_at_ms: None,
                max_uses: Some(7),
                requires_approval: false,
                ext: Default::default(),
            };
            story.control(
                0,
                None,
                RoomScopedControlAction::join_link_created(&action).unwrap(),
            )
        } else {
            let mut target = [0xf3; 32];
            target[..4].copy_from_slice(&(story.story.history().len() as u32).to_be_bytes());
            story.control(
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
            )
        };
    }
    (story.inputs(), checkpoints)
}

/// A linear owner-authored history of `rounds` rounds of 256 records, and
/// each round's last record with the input length at that point.
fn linear_records(rounds: usize) -> (Vec<GovernanceInput>, Vec<(usize, RoomOperationId)>) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 7002, member_bits());
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("authoring role".into()).unwrap(),
            permissions: RoomPermissions::PIN_MESSAGES,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let mut last = role;
    let mut boundaries = Vec::with_capacity(rounds);
    for round in 0..rounds {
        for index in 0..256_u32 {
            story.parents = Some(vec![last]);
            if index % 16 == 0 {
                last = story.control(
                    0,
                    None,
                    RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                        version: WireVersion::new(),
                        role_id: role,
                        name: RoomChannelName::new(format!("authoring {round} {index}")).unwrap(),
                        permissions: RoomPermissions::PIN_MESSAGES,
                        color: None,
                        badge: None,
                        hoist: false,
                        ext: Default::default(),
                    })
                    .unwrap(),
                );
            } else {
                let mut target = [0xf4; 32];
                target[..4].copy_from_slice(&(round as u32 * 256 + index).to_be_bytes());
                last = story.control(
                    0,
                    None,
                    RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
                        version: WireVersion::new(),
                        target_account_id: AccountId::from_bytes(target),
                        invite_nonce: story.story.builder.nonce(),
                        expires_at_ms: default_room_target_invite_expiry(
                            story.story.builder.clock(),
                        )
                        .unwrap(),
                        ext: Default::default(),
                    })
                    .unwrap(),
                );
            }
        }
        boundaries.push((story.story.history().len(), last));
    }
    (story.inputs(), boundaries)
}

/// The authoring digest time at each round's live heads: the live state is
/// refreshed first, as the room writer does before it signs (B6).
fn authoring_times(rounds: usize) -> (Vec<Duration>, u64, u64) {
    let (inputs, boundaries) = linear_records(rounds);
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let scope = inputs[0].operation.unsigned.id_body.scope;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let _ = evaluator.current_state();
    let mut offset = 0;
    let mut times = Vec::with_capacity(rounds);
    for (end, last) in boundaries {
        let report = evaluator.insert(inputs[offset..end].to_vec());
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        offset = end;
        let _ = evaluator.current_state();
        let started = Instant::now();
        let digest = evaluator.checkpoint_digest_at(scope, &[last]).unwrap();
        times.push(started.elapsed());
        let _ = digest;
    }
    let measured = evaluator.measurements();
    (
        times,
        measured.live_digest_uses,
        measured.authoring_fresh_builds,
    )
}

/// `author`'s leave of `acceptance`, the self-denial A3's lists carry.
fn leave(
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

/// A history with `leaves` members who each join and leave, followed by
/// owner records: the A3 fixture. Returns the inputs and the last owner
/// record, whose self-denial list the old derivation filled with every
/// leave.
fn leave_history(records: usize, leaves: usize) -> (Vec<GovernanceInput>, RoomOperationId) {
    let mut cast = cast();
    for index in 0..leaves {
        let mut account = [0xe3; 32];
        account[..4].copy_from_slice(&(index as u32).to_be_bytes());
        let mut manifest = [0xe4; 32];
        manifest[..4].copy_from_slice(&(index as u32).to_be_bytes());
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy((index % 200 + 1) as u8)).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: ManifestId::from_bytes(manifest),
        });
    }
    let mut story = SignedPermissionStory::new(&cast, 7003, member_bits());
    let mut acceptances = Vec::with_capacity(leaves);
    for author in 2..2 + leaves {
        acceptances.push((author, story.join(author)));
    }
    let holders: Vec<(AccountId, RoomOperationId)> = acceptances
        .iter()
        .map(|(author, acceptance)| (story.story.builder.cast[*author].account, *acceptance))
        .collect();
    let _role = story.role_for(RoomPermissions::PIN_MESSAGES, &holders);
    let mut denials = Vec::with_capacity(leaves);
    for (author, acceptance) in acceptances {
        denials.push(leave(&mut story, author, acceptance));
    }
    // Put every leave in the owner chain's causal past: each fan record names
    // seven of them and the fan before it, and the padding records chain after
    // the fans.
    let mut last = story.story.genesis;
    for chunk in denials.chunks(7) {
        let mut parents = chunk.to_vec();
        if last != story.story.genesis {
            parents.push(last);
        }
        story.parents = Some(parents);
        last = story.control(
            0,
            None,
            RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: AccountId::from_bytes([0xf6; 32]),
                invite_nonce: story.story.builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock())
                    .unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    while story.story.history().len() < records {
        story.parents = Some(vec![last]);
        let mut target = [0xf5; 32];
        target[..4].copy_from_slice(&(story.story.history().len() as u32).to_be_bytes());
        last = story.control(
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
    (story.inputs(), last)
}

/// A linear channel history: `renames` renames and a checkpoint every 256th.
/// Returns the inputs, the checkpoint ids and the channel records.
fn channel_history(
    renames: usize,
    checkpoints: usize,
) -> (
    Vec<GovernanceInput>,
    Vec<RoomOperationId>,
    Vec<RoomOperationId>,
) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 7004, member_bits());
    let channel = story.channel();
    let mut last = story
        .story
        .history()
        .iter()
        .rev()
        .find(|operation| operation.unsigned.id_body.scope.channel_id == Some(channel))
        .map(|operation| operation.unsigned.operation_id)
        .expect("the channel grant");
    // A member grant and its revocation: the audit's access-revocation case.
    story.parents = Some(vec![last]);
    let grant = story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            grantee: RoomChannelAccessGrantee::Member {
                account_id: story.story.builder.cast[0].account,
                membership_operation_id: story.story.genesis,
            },
            mode: RoomChannelAccessMode::READ_ONLY,
            history: RoomHistoryEntitlement::ALL_RETAINED,
            ext: Default::default(),
        })
        .unwrap(),
    );
    story.parents = Some(vec![grant]);
    last = story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_access_revoked(&RoomChannelAccessRevokedAction {
            version: WireVersion::new(),
            grant_operation_id: grant,
            ext: Default::default(),
        })
        .unwrap()
        .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0xA5; 32])),
    );
    let mut records = Vec::new();
    let mut checkpoint_ids = Vec::new();
    let mut previous = None;
    for index in 0..renames {
        story.parents = Some(vec![last]);
        last = story.control(
            0,
            Some(channel),
            RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomChannelName::new(format!("rename {index}")).unwrap()),
                topic: None,
                icon: None,
                ext: Default::default(),
            })
            .unwrap(),
        );
        records.push(last);
        if records.len() % 256 == 0 && checkpoint_ids.len() < checkpoints {
            let heads = vec![last];
            let digest = story
                .evaluator
                .checkpoint_digest_at(
                    super::super::channel_scope(story.story.room(), channel),
                    &heads,
                )
                .unwrap();
            story.parents = Some(heads);
            let checkpoint = story.control(0, Some(channel), checkpoint_control(&digest, previous));
            previous = Some(checkpoint);
            checkpoint_ids.push(checkpoint);
            last = checkpoint;
        }
    }
    (story.inputs(), checkpoint_ids, records)
}

// A3/P1: the leave fixture takes both fast paths -- a later leave builds its
// frontier from an earlier leave's whole past frontier, and a record whose
// parents add no new loss shares their list -- while the cross-checks keep
// both equal to the old walks on every build.
#[test]
fn the_leave_fixture_uses_the_newest_loss_and_frontier_bases() {
    let (inputs, _) = leave_history(256, 16);
    let evaluator = evaluate(&inputs);
    let measured = evaluator.measurements();
    assert!(
        measured.loss_frontier_bases >= 15,
        "the later leaves did not use the earlier whole frontiers: {} bases",
        measured.loss_frontier_bases
    );
    assert!(
        measured.newest_loss_merges >= 16,
        "the leaves did not merge their newest losses: {} merges",
        measured.newest_loss_merges
    );
    assert!(
        measured.newest_loss_shares > 0,
        "no record shared its parents' newest losses"
    );
}

// A3: the author filter, not every author's past list.
#[test]
fn a_record_does_not_carry_another_authors_self_leave() {
    let (inputs, owner_record) = leave_history(64, 4);
    let evaluator = evaluate(&inputs);
    let (leaves, denials) = evaluator
        .self_denials_of(owner_record)
        .expect("the owner record");
    assert!(
        leaves.is_empty(),
        "the owner record carries {} foreign leaves",
        leaves.len()
    );
    assert!(
        denials.is_empty(),
        "the owner record carries {} foreign denials",
        denials.len()
    );
}

// A3: only the records whose rules read the lists keep them, and skipping
// the copies on every other record changes no verdict.
#[test]
fn self_denial_lists_are_kept_only_for_their_readers() {
    let (inputs, owner_record) = leave_history(64, 4);
    let full = evaluate(&inputs);
    let restricted = {
        let _no_cross = crate::governance::without_self_denial_cross_check();
        evaluate(&inputs)
    };
    assert_eq!(verdicts(&full), verdicts(&restricted));
    assert_eq!(
        full.self_denials_of(owner_record)
            .map(|lists| lists.0.len() + lists.1.len()),
        Some(0),
        "a non-reader carries no self-denial list"
    );
    let leave = inputs
        .iter()
        .find(|input| {
            matches!(
                decode_room_scoped_control_action(&input.operation),
                Ok(Action::Denial(denial)) if denial.kind == RoomScopedDenialKind::MEMBER_LEFT
            )
        })
        .map(|input| input.operation.unsigned.operation_id)
        .expect("a self-leave");
    let (leaves, denials) = full.self_denials_of(leave).expect("the leave");
    assert!(
        leaves.contains(&leave) || denials.contains(&leave),
        "a self-leave keeps its own list"
    );
}

// B7: a live checkpoint arrives 61 s after the last one and still takes its
// digest from the live state, with no nested replay.
#[test]
fn a_live_checkpoint_after_the_idle_window_uses_the_live_state() {
    let (times, uses, fresh) = live_checkpoint_times(2);
    assert_eq!(times.len(), 2);
    assert_eq!(fresh, 0, "a live checkpoint replayed its history");
    assert_eq!(uses, 2, "a live checkpoint did not use the live state");
}

/// The judgments that inserting each checkpoint of a `checkpoints`-round
/// chained history costs, summed, with every other record inserted before it.
fn checkpoint_insert_judgments(checkpoints: usize) -> u64 {
    let (inputs, ids) = checkpoint_life_fixture(checkpoints);
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let mut pending = Vec::new();
    let mut judgments = 0;
    for input in inputs {
        if !ids.contains(&input.operation.unsigned.operation_id) {
            pending.push(input);
            continue;
        }
        let report = evaluator.insert(std::mem::take(&mut pending));
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        let before = evaluator.judgments();
        let report = evaluator.insert(vec![input]);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        judgments += evaluator.judgments() - before;
    }
    for id in &ids {
        assert_eq!(verdict(&evaluator, *id), GovernanceVerdict::Effective);
    }
    judgments
}

// opus-governance M1: a new checkpoint judges no earlier checkpoint of its
// scope again, so twice the checkpoints cost about twice the judgments.
#[test]
fn a_new_checkpoint_judges_no_earlier_one_again() {
    let few = checkpoint_insert_judgments(3);
    let many = checkpoint_insert_judgments(6);
    eprintln!("M1 checkpoint insert judgments, 3 and 6 checkpoints: {few} {many}");
    assert!(
        many * 2 <= few * 5,
        "checkpoint judgments grew faster than 2.5x: {few} -> {many}"
    );
}

// B6: authoring at the live heads gives the same commitments as the nested
// replay it replaces.
#[test]
fn authoring_at_the_live_heads_matches_a_fresh_replay() {
    let (inputs, checkpoints) = linear_history(300, 8);
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut fast = GovernanceEvaluator::new(room, NOW_MS);
    let _ = fast.current_state();
    let report = fast.insert(inputs.clone());
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    assert_eq!(checkpoints.len(), 1);
    let checkpoint = checkpoints[0];
    let digest_fast = fast.checkpoint_digest(checkpoint).cloned();
    let digest_live = {
        let _no_fast = crate::governance::without_live_digest_fast_path();
        let mut slow = GovernanceEvaluator::new(room, NOW_MS);
        let _ = slow.current_state();
        let report = slow.insert(inputs);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        slow.checkpoint_digest(checkpoint).cloned()
    };
    assert_eq!(digest_fast, digest_live, "the live digest differs");
}

// A5: a frontier this batch read recently survives the trim.
#[test]
fn a_recently_read_frontier_survives_the_trim() {
    let (inputs, checkpoints) = checkpoint_chain_fixture();
    let mut evaluator = evaluate(&inputs);
    let reads = &checkpoints[..6];
    for id in reads {
        let _ = evaluator.derive_checkpoint_frontier(*id);
    }
    evaluator.trim_checkpoint_frontiers();
    assert!(
        evaluator.checkpoint_frontier_held(reads[5]),
        "the last frontier read was evicted"
    );
}

// A4/A5: the trim's index holds exactly the derived frontiers.
#[test]
fn the_trim_index_is_the_derived_set() {
    let (inputs, checkpoints, records) = channel_history(600, 2);
    let evaluator = evaluate(&inputs);
    for id in checkpoints.iter().chain(records.iter().take(6)) {
        let _ = evaluator.derive_checkpoint_frontier(*id);
    }
    assert!(evaluator.checkpoint_frontier_index_len() >= 8);
    assert_eq!(
        evaluator.checkpoint_frontier_index_len(),
        evaluator.checkpoint_frontiers_held()
    );
}

// W2 item 3, r5: every stub keeps its write clocks, so a late record may
// name any of them. This measures what that costs on a 2,000-writer chain.
#[test]
#[ignore = "opt-in W2 measurement: 500 pruned records over 2,000 writer chains"]
fn measure_pruned_stub_clock_growth() {
    const WRITERS: usize = 2_000;
    const PRUNED: usize = 500;
    let mut cast = vec![super::wire_tests::owner_device(1)];
    for index in 0..WRITERS {
        cast.push(super::wire_tests::owner_device(20_000 + index as u64));
    }
    let mut story = Story::new(&cast, 311, member_bits());
    let genesis = story.genesis;
    let genesis_header = {
        let mut header = super::wire_tests::header(genesis);
        header.writes = BoundedVec::new(vec![super::wire_tests::write(
            SubjectKey::Space,
            Vec::new(),
        )])
        .unwrap();
        header
    };
    let mut inputs = vec![GovernanceInput {
        operation: Arc::new(story.history().first().expect("genesis").clone()),
        header: genesis_header,
    }];
    let mut previous = genesis;
    let mut ids = Vec::with_capacity(WRITERS);
    for index in 0..WRITERS {
        let id = story.space_record(
            index + 1,
            &super::wire_tests::space_name(&format!("Filled {index}")),
            vec![previous],
        );
        let operation = story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == id)
            .expect("the writer")
            .clone();
        let mut record = super::wire_tests::header(genesis);
        record.writes = BoundedVec::new(vec![super::wire_tests::write(
            SubjectKey::SpaceField(SpaceField::Name),
            if index == 0 {
                Vec::new()
            } else {
                vec![previous]
            },
        )])
        .unwrap();
        inputs.push(GovernanceInput {
            operation: Arc::new(operation),
            header: record,
        });
        ids.push(id);
        previous = id;
    }
    let full = super::evaluate(&inputs);
    let stubs: BTreeMap<RoomOperationId, crate::GovernanceStub> = ids[..PRUNED]
        .iter()
        .filter_map(|id| Some((*id, full.stub(*id)?)))
        .collect();
    let bytes: usize = stubs.values().map(|stub| stub.to_bytes().len()).sum();
    let clocks: usize = stubs.values().map(|stub| stub.writes.len()).sum();
    let clock_bytes: usize = stubs
        .values()
        .map(|stub| {
            let mut bare = stub.clone();
            let kept = stub.to_bytes().len();
            bare.writes.clear();
            kept - bare.to_bytes().len()
        })
        .sum();
    assert_eq!(stubs.len(), PRUNED);
    assert_eq!(clocks, PRUNED, "every pruned record keeps its write clock");
    assert!(clock_bytes > 0, "the fixture must store clock entries");
    eprintln!(
        "W2 stub clocks kept: {PRUNED} pruned records over {WRITERS} writers: \
         {clocks} clocks / {bytes} stub bytes, {clock_bytes} of them clock bytes"
    );
}

// W2 item 3, r5: a peer holding the stored form of the stubs -- the bytes a
// checkpoint commits and a joiner reads -- must judge exactly as one holding
// the in-memory stubs, loss-bearing ones included. The stubs cover the first
// half of each random history (losses and checkpoints excepted). Every stub
// keeps every write clock, so a round trip must preserve every verdict, both
// self-denial lists and the newest-loss lists; the newest-loss cross-check
// stays on in both peers.
#[test]
fn pruned_stubs_keep_every_verdict_self_denial_and_loss_list() {
    let cast = cast();
    let mut seeds = 0_usize;
    let mut stubs_total = 0_usize;
    let mut loss_bearing = 0_usize;
    let mut judged = 0_usize;
    for (family, family_seeds, denials, roles, devices, transfers) in families() {
        for seed in 1..=family_seeds {
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let state = reduce_scoped_space(room, &history).unwrap();
            let derivation = derive(&history, &state);
            let full = evaluate(&derivation.inputs);
            let prune_count = derivation.inputs.len() / 2;
            let stubs = stubs_for_first(&full, &derivation.inputs, prune_count);
            loss_bearing += stubs
                .values()
                .filter(|stub| !stub.newest_losses.is_empty())
                .count();
            seeds += 1;
            if stubs.is_empty() {
                continue;
            }
            stubs_total += stubs.len();
            let stored: BTreeMap<RoomOperationId, crate::GovernanceStub> = stubs
                .iter()
                .map(|(id, stub)| {
                    (
                        *id,
                        crate::GovernanceStub::from_bytes(&stub.to_bytes()).expect("a stored stub"),
                    )
                })
                .collect();
            let kept: Vec<GovernanceInput> = derivation
                .inputs
                .iter()
                .filter(|input| !stubs.contains_key(&input.operation.unsigned.operation_id))
                .cloned()
                .collect();
            let judge = |stubs: BTreeMap<RoomOperationId, crate::GovernanceStub>| {
                let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
                evaluator.seed_stubs(stubs);
                let report = evaluator.insert(kept.clone());
                assert!(
                    report.refused.is_empty(),
                    "{family} seed {seed}: refused {:?}",
                    report.refused
                );
                evaluator
            };
            let direct = judge(stubs);
            let round_tripped = judge(stored);
            for input in &derivation.inputs {
                let id = input.operation.unsigned.operation_id;
                if direct.verdict(id).is_none() && round_tripped.verdict(id).is_none() {
                    continue;
                }
                judged += 1;
                assert_eq!(
                    direct.verdict(id),
                    round_tripped.verdict(id),
                    "{family} seed {seed}: {id:?} verdict differs"
                );
                assert_eq!(
                    direct.self_denials_of(id),
                    round_tripped.self_denials_of(id),
                    "{family} seed {seed}: {id:?} self-denial lists differ"
                );
                assert_eq!(
                    direct.newest_losses(id),
                    round_tripped.newest_losses(id),
                    "{family} seed {seed}: {id:?} newest-loss lists differ"
                );
            }
        }
    }
    assert!(seeds >= 200, "only {seeds} seeds");
    assert!(
        loss_bearing > 0,
        "no loss-bearing stub over {stubs_total} stubs"
    );
    assert!(judged > 0, "no record judged");
    eprintln!(
        "W2 pruned stubs: {seeds} seeds, {stubs_total} stubs \
         ({loss_bearing} loss-bearing), {judged} judgments"
    );
}

/// The stubs a real prune below a final checkpoint leaves for the first
/// `count` records: only a replaceable record that had effect can be pruned,
/// and every other record stays whole.
pub(super) fn pruned_first(
    full: &GovernanceEvaluator,
    inputs: &[GovernanceInput],
    count: usize,
) -> BTreeMap<RoomOperationId, crate::GovernanceStub> {
    let genesis = inputs[0].operation.unsigned.operation_id;
    let mut stubs = BTreeMap::new();
    for input in inputs.iter().take(count) {
        let id = input.operation.unsigned.operation_id;
        if id == genesis || full.verdict(id) != Some(&GovernanceVerdict::Effective) {
            continue;
        }
        let Ok(action) = decode_room_scoped_control_action(&input.operation) else {
            continue;
        };
        if !replaceable(&action)
            || crate::has_frontier(&action)
            || matches!(action, Action::GovernanceCheckpoint(_))
        {
            continue;
        }
        if let Some(stub) = full.stub(id) {
            stubs.insert(id, stub);
        }
    }
    stubs
}

/// The chain reference of a stored stub: the chain its record stood on.
fn stub_chain(stub: &crate::GovernanceStub) -> Option<ChainRef> {
    derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
        version: WireVersion::new(),
        scope: stub.scope,
        account_id: stub.account,
        device_id: stub.device,
        device_generation: stub.generation,
    })
    .ok()
}

/// A fork of the deepest stubbed record below another stub of its chain: a
/// record at the same sequence as a pruned one, so the surviving stub above
/// it does not hold it by sequence alone. Falls back to a fork of any stub.
pub(super) fn fork_below_a_stub(
    inputs: &[GovernanceInput],
    stubs: &BTreeMap<RoomOperationId, crate::GovernanceStub>,
    seed: u64,
) -> (Option<GovernanceInput>, bool) {
    let genesis = inputs[0].operation.unsigned.operation_id;
    let mut by_chain: BTreeMap<ChainRef, Vec<(&RoomOperationId, &crate::GovernanceStub)>> =
        BTreeMap::new();
    for (id, stub) in stubs {
        if let Some(chain) = stub_chain(stub) {
            by_chain.entry(chain).or_default().push((id, stub));
        }
    }
    for chain_stubs in by_chain.values_mut() {
        chain_stubs.sort_unstable_by_key(|(_, stub)| stub.seq);
    }
    let mut rng = SplitMix64(seed * 7 + 3);
    let below: Vec<&GovernanceInput> = by_chain
        .values()
        .filter(|chain_stubs| chain_stubs.len() >= 2)
        .filter_map(|chain_stubs| chain_stubs.get(chain_stubs.len() - 2))
        .filter_map(|(id, _)| {
            inputs
                .iter()
                .find(|input| input.operation.unsigned.operation_id == **id)
        })
        .collect();
    if !below.is_empty() {
        return (
            Some(forked_copy(below[rng.below(below.len())], &mut rng)),
            true,
        );
    }
    let candidates: Vec<&GovernanceInput> = stubs
        .keys()
        .filter(|id| **id != genesis)
        .filter_map(|id| {
            inputs
                .iter()
                .find(|input| input.operation.unsigned.operation_id == *id)
        })
        .collect();
    if candidates.is_empty() {
        return (None, false);
    }
    (
        Some(forked_copy(
            candidates[rng.below(candidates.len())],
            &mut rng,
        )),
        false,
    )
}

// W2 item 3, r6: over all five families (200 seeds), a peer that pruned the
// first half of the history to stubs must judge every record it keeps exactly
// as the peer that kept everything, even when a record forks a chain below a
// stub: a chain is not linear below a stub once it forks, so the stub carries
// its own previous operation and membership follows the branch. Both peers
// also hold the forked record; every verdict and both self-denial lists must
// agree. (The stored-stub round-trip test above compares the newest-loss
// lists of the two stub forms.)
#[test]
fn pruning_and_keeping_peers_judge_alike_with_forks_below_stubs() {
    let cast = cast();
    let mut seeds = 0_usize;
    let mut stubs_total = 0_usize;
    let mut judged = 0_usize;
    let mut forks = 0_usize;
    let mut forks_below = 0_usize;
    for (family, family_seeds, denials, roles, devices, transfers) in families() {
        for seed in 1..=family_seeds {
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let state = reduce_scoped_space(room, &history).unwrap();
            let derivation = derive(&history, &state);
            let full = evaluate(&derivation.inputs);
            let prune_count = derivation.inputs.len() / 2;
            let stubs = pruned_first(&full, &derivation.inputs, prune_count);
            seeds += 1;
            if stubs.is_empty() {
                continue;
            }
            stubs_total += stubs.len();
            let (fork, below) = fork_below_a_stub(&derivation.inputs, &stubs, seed);
            forks += usize::from(fork.is_some());
            forks_below += usize::from(below);
            let mut keeping_inputs = derivation.inputs.clone();
            if let Some(fork) = fork.clone() {
                keeping_inputs.push(fork.clone());
            }
            let keeping = evaluate(&keeping_inputs);
            let kept: Vec<GovernanceInput> = derivation
                .inputs
                .iter()
                .filter(|input| !stubs.contains_key(&input.operation.unsigned.operation_id))
                .cloned()
                .collect();
            let mut pruned = GovernanceEvaluator::new(room, NOW_MS);
            pruned.seed_stubs(stubs.clone());
            let mut pruned_inputs = kept;
            if let Some(fork) = fork {
                pruned_inputs.push(fork);
            }
            let report = pruned.insert(pruned_inputs);
            assert!(
                report.refused.is_empty(),
                "{family} seed {seed}: refused {:?}",
                report.refused
            );
            for input in &keeping_inputs {
                let id = input.operation.unsigned.operation_id;
                if pruned.verdict(id).is_none() {
                    continue;
                }
                judged += 1;
                assert_eq!(
                    pruned.verdict(id),
                    keeping.verdict(id),
                    "{family} seed {seed}: {id:?} verdict differs"
                );
                assert_eq!(
                    pruned.self_denials_of(id),
                    keeping.self_denials_of(id),
                    "{family} seed {seed}: {id:?} self-denial lists differ"
                );
            }
            assert_eq!(
                pruned.verdict(derivation.inputs[0].operation.unsigned.operation_id),
                Some(&GovernanceVerdict::Effective),
                "{family} seed {seed}: the genesis"
            );
        }
    }
    assert_eq!(seeds, 200, "seeds");
    assert!(stubs_total > 0, "no stub pruned");
    assert!(judged > 0, "no record judged");
    assert!(
        forks > seeds / 2,
        "only {forks} of {seeds} seeds hold a forked record"
    );
    assert!(
        forks_below > seeds / 4,
        "only {forks_below} forks lie below a stub"
    );
    eprintln!(
        "W2 prune versus keep: {seeds} seeds, {stubs_total} stubs, {forks} forks \
         ({forks_below} below a stub), {judged} judgments"
    );
}

// W2 item 3, r5: a record that arrives after the prune may name a non-head
// stub: a lagging author saw it as a head. Each seed renames the Space along
// one device's chain, prunes all but the last name to stubs, then appends a
// rename from the owner's other device that saw only an old name. The
// pruning peer must judge every kept record exactly as the peer that kept
// them all, and every stub must keep its write clock.
#[test]
fn late_records_naming_pruned_stubs_judge_as_the_keeping_peer() {
    let cast = cast();
    let mut seeds = 0_usize;
    let mut non_head = 0_usize;
    for seed in 1..=40_u64 {
        let mut story = Story::new(&cast, 5_000 + seed, member_bits());
        let genesis = story.genesis;
        let names = 2 + usize::try_from(seed % 5).unwrap();
        let mut chain = Vec::with_capacity(names);
        let mut parents = vec![genesis];
        for index in 0..names {
            let name = rename_space(&mut story, 0, &format!("Name {seed} {index}"), parents);
            chain.push(name);
            parents = vec![name];
        }
        let lag = usize::try_from(seed).unwrap() % (names - 1);
        let late = rename_space(&mut story, 1, &format!("Late {seed}"), vec![chain[lag]]);
        let inputs = story.inputs();
        let full = evaluate(&inputs);
        assert_eq!(verdict(&full, late), GovernanceVerdict::Effective);
        let mut stubs = BTreeMap::new();
        for id in &chain[..names - 1] {
            stubs.insert(*id, full.stub(*id).expect("a replaceable name"));
        }
        assert!(
            stubs.values().all(|stub| !stub.writes.is_empty()),
            "seed {seed}: a stub lost its name clock"
        );
        let early: Vec<GovernanceInput> = inputs
            .iter()
            .filter(|input| {
                let id = input.operation.unsigned.operation_id;
                id != late && !stubs.contains_key(&id)
            })
            .cloned()
            .collect();
        let late_input: Vec<GovernanceInput> = inputs
            .iter()
            .filter(|input| input.operation.unsigned.operation_id == late)
            .cloned()
            .collect();
        let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
        pruned.seed_stubs(stubs);
        let report = pruned.insert(early);
        assert!(
            report.refused.is_empty(),
            "seed {seed}: refused {:?}",
            report.refused
        );
        let report = pruned.insert(late_input);
        assert!(
            report.refused.is_empty(),
            "seed {seed}: late refused {:?}",
            report.refused
        );
        for input in &inputs {
            let id = input.operation.unsigned.operation_id;
            if pruned.verdict(id).is_none() {
                continue;
            }
            assert_eq!(
                pruned.verdict(id),
                full.verdict(id),
                "seed {seed}: {id:?} verdict differs"
            );
            assert_eq!(
                pruned.self_denials_of(id),
                full.self_denials_of(id),
                "seed {seed}: {id:?} self-denial lists differ"
            );
            assert_eq!(
                pruned.newest_losses(id),
                full.newest_losses(id),
                "seed {seed}: {id:?} newest-loss lists differ"
            );
        }
        assert_eq!(
            verdict(&pruned, late),
            GovernanceVerdict::Effective,
            "seed {seed}: the late record naming a non-head stub"
        );
        non_head += usize::from(lag + 1 < names - 1);
        seeds += 1;
    }
    assert_eq!(seeds, 40);
    assert!(non_head > 0, "no late record named a non-head stub");
    eprintln!("W2 late records: {seeds} seeds, {non_head} naming a non-head stub");
}

// W1b: the stub delta's growth on the readiness replaceable-history fixture.
#[test]
#[ignore = "opt-in W1b measurement: signs H/2H/4H replaceable histories and sums the stub delta"]
fn measure_stub_delta_growth() {
    let _no_live_cross = crate::governance::without_live_digest_cross_check();
    let _no_digest_cross = crate::governance::without_digest_cross_check();
    let _no_coverage_cross = crate::governance::without_coverage_cross_check();
    let _no_frontier_cross = crate::governance::without_frontier_cross_check();
    let _no_stub_cross = crate::governance::without_stub_cross_check();
    let _no_stub_delta = crate::governance::without_stub_delta_cross_check();
    let millis = |nanos: u64| nanos as f64 / 1_000_000.0;
    let mut previous: Option<(u32, f64, f64)> = None;
    for checkpoints in [4_usize, 8, 16] {
        let (inputs, ids) = checkpoint_life_with_setting_updates(checkpoints);
        let started = Instant::now();
        let evaluator = evaluate(&inputs);
        let elapsed = started.elapsed();
        let measured = evaluator.measurements();
        let entries: u32 = ids
            .iter()
            .filter_map(|id| evaluator.checkpoint_digest(*id))
            .map(|digest| digest.stub_count)
            .sum();
        let stub_nanos = measured.digest_stubs_nanos + measured.digest_stub_commit_nanos;
        let entries_growth = previous
            .map(|(old, _, _)| entries as f64 / f64::from(old.max(1)))
            .unwrap_or(1.0);
        let stub_growth = previous
            .map(|(_, _, old)| millis(stub_nanos) / old.max(0.001))
            .unwrap_or(1.0);
        eprintln!(
            "W1b stubs at {checkpoints} checkpoints ({} records): total {elapsed:?}, {entries} stub \
             entries ({entries_growth:.2}x), stub term {:.1} ms ({stub_growth:.2}x); {} digests, {} \
             fresh builds",
            inputs.len(),
            millis(stub_nanos),
            measured.digest_replays,
            measured.digest_fresh_builds
        );
        // Round 8: each checkpoint weighs its previous one's unpruned set and
        // what it newly covers, on the outer graph, so twice the checkpoints
        // cost about twice the stub term (it was 4.2-4.4x).
        if checkpoints == 16 {
            assert!(
                stub_growth < 3.0,
                "the stub term grew {stub_growth:.2}x for twice the checkpoints"
            );
        }
        previous = Some((entries, millis(stub_nanos), millis(stub_nanos)));
    }
}

#[test]
#[ignore = "opt-in G0 measurement: signs H/2H/4H histories for B6, B7, A3 and A4/A5"]
fn measure_growth_paths() {
    let _no_live_cross = crate::governance::without_live_digest_cross_check();
    let _no_self_cross = crate::governance::without_self_denial_cross_check();
    let _no_frontier_index_cross = crate::governance::without_frontier_index_cross_check();
    let _no_digest_cross = crate::governance::without_digest_cross_check();
    let _no_coverage_cross = crate::governance::without_coverage_cross_check();
    let _no_stub_cross = crate::governance::without_stub_cross_check();
    let _no_frontier_cross = crate::governance::without_frontier_cross_check();
    let _no_stub_delta = crate::governance::without_stub_delta_cross_check();
    let _no_reduced = crate::governance::without_reduced_frontier_cross_check();
    let _no_newest = crate::governance::without_newest_loss_cross_check();
    let millis = |times: &[Duration]| {
        times
            .iter()
            .map(|time| time.as_secs_f64() * 1_000.0)
            .sum::<f64>()
    };
    for scale in measurement_scales() {
        let checkpoints = 2 * scale;
        let records = 256 * checkpoints;

        let (live_inputs, live_ids) = checkpoint_life_fixture(checkpoints);
        let after = live_checkpoint_times_on(live_inputs.clone(), live_ids.clone());
        let before = {
            let _no_fast = crate::governance::without_live_digest_fast_path();
            live_checkpoint_times_on(live_inputs, live_ids)
        };
        eprintln!(
            "G0 B7 at {records} records ({checkpoints} live checkpoints, 61 s apart): before \
             {:.1} ms total ({:.1} ms each), {} fresh replays; after {:.1} ms total ({:.1} ms \
             each), {} live digests, {} fresh replays",
            millis(&before.0),
            millis(&before.0) / checkpoints as f64,
            before.2,
            millis(&after.0),
            millis(&after.0) / checkpoints as f64,
            after.1,
            after.2
        );

        let authored_after = authoring_times(checkpoints);
        let authored_before = {
            let _no_fast = crate::governance::without_live_digest_fast_path();
            authoring_times(checkpoints)
        };
        eprintln!(
            "G0 B6 at {records} records ({checkpoints} authored checkpoints): before {:.1} ms \
             total, {} fresh replays; after {:.1} ms total, {} live digests, {} fresh replays",
            millis(&authored_before.0),
            authored_before.2,
            millis(&authored_after.0),
            authored_after.1,
            authored_after.2
        );

        let leaves = (records / 16).max(4);
        let (inputs, owner_record) = leave_history(records, leaves);
        let after = {
            let started = Instant::now();
            let evaluator = evaluate(&inputs);
            let elapsed = started.elapsed();
            let measured = evaluator.measurements();
            (
                elapsed,
                evaluator.self_denial_entries(),
                evaluator.self_denial_bytes(),
                evaluator
                    .self_denials_of(owner_record)
                    .map_or(0, |(leaves, denials)| leaves.len() + denials.len()),
                measured.self_denial_nanos,
                evaluator.judgments(),
                measured.judgment_nanos,
                measured.cut_refresh_nanos,
                measured.settle_nanos,
                measured.settle_check_nanos,
                measured.settle_present_nanos,
                measured.settle_frontier_nanos,
                measured.settle_checks,
                evaluator.cut_checks(),
                evaluator.ancestry_walk_visits(),
                measured.causal_fallbacks,
                evaluator.judgment_kinds(),
            )
        };
        let before = {
            let _no_index = crate::governance::without_self_denial_index();
            let started = Instant::now();
            let evaluator = evaluate(&inputs);
            (
                started.elapsed(),
                evaluator.self_denial_entries(),
                evaluator.self_denial_bytes(),
                evaluator
                    .self_denials_of(owner_record)
                    .map_or(0, |(leaves, denials)| leaves.len() + denials.len()),
                evaluator.measurements().self_denial_nanos,
            )
        };
        let after_millis = |nanos: u64| nanos as f64 / 1_000_000.0;
        eprintln!(
            "G0 A3 at {records} records ({leaves} leaves): before {:?} ({} ms self-denial), {} \
             entries, {} bytes, owner record {} entries; after {:?} ({} ms self-denial), {} entries, \
             {} bytes, owner record {} entries; after cost: judgments {}, judgment_nanos {:.1} ms; \
             cut_refresh_nanos {:.1} ms, cuts.checks {}; settle_nanos {:.1} ms (check {:.1}, make \
             present {:.1}, loss frontier {:.1}, {} checks); ancestry_walk_visits {}, \
             causal_fallbacks {}",
            before.0,
            before.4 as f64 / 1_000_000.0,
            before.1,
            before.2,
            before.3,
            after.0,
            after.4 as f64 / 1_000_000.0,
            after.1,
            after.2,
            after.3,
            after.5,
            after_millis(after.6),
            after_millis(after.7),
            after.13,
            after_millis(after.8),
            after_millis(after.9),
            after_millis(after.10),
            after_millis(after.11),
            after.12,
            after.14,
            after.15
        );
        for (kind, (count, nanos)) in &after.16 {
            eprintln!(
                "G0 A3 kind at {records} records: {kind}: {count} judgments, {:.3} ms",
                after_millis(*nanos)
            );
        }

        let (inputs, checkpoints, channel_records) = channel_history(256 * scale, checkpoints);
        let after = {
            let mut evaluator = evaluate(&inputs);
            for id in checkpoints.iter().chain(channel_records.iter().take(6)) {
                let _ = evaluator.derive_checkpoint_frontier(*id);
            }
            let held = evaluator.checkpoint_frontier_index_len();
            let started = Instant::now();
            evaluator.trim_checkpoint_frontiers();
            let elapsed = started.elapsed();
            let measured = evaluator.measurements();
            (elapsed, held, measured.trim_visited)
        };
        let before = {
            let _no_index = crate::governance::without_frontier_index();
            let mut evaluator = evaluate(&inputs);
            for id in checkpoints.iter().chain(channel_records.iter().take(6)) {
                let _ = evaluator.derive_checkpoint_frontier(*id);
            }
            let started = Instant::now();
            evaluator.trim_checkpoint_frontiers();
            (started.elapsed(), 0, evaluator.measurements().trim_visited)
        };
        eprintln!(
            "G0 A4/A5 at {records} records ({} checkpoints): before {:?} visiting {} records; \
             after {:?} visiting {} records ({} held)",
            checkpoints.len(),
            before.0,
            before.2,
            after.0,
            after.2,
            after.1
        );
    }
}

/// The A3 growth split by caller: `make_present`'s steps and the ancestry
/// visits of each step, at 512 / 1,024 / 2,048 records.
#[test]
#[ignore = "opt-in A3 measurement: make-present time and ancestry visits by caller"]
fn measure_a3_make_present_split() {
    let _no_memo_cross = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_live_cross = crate::governance::without_live_digest_cross_check();
    let _no_self_cross = crate::governance::without_self_denial_cross_check();
    let _no_frontier_index_cross = crate::governance::without_frontier_index_cross_check();
    let _no_digest_cross = crate::governance::without_digest_cross_check();
    let _no_coverage_cross = crate::governance::without_coverage_cross_check();
    let _no_stub_cross = crate::governance::without_stub_cross_check();
    let _no_frontier_cross = crate::governance::without_frontier_cross_check();
    let _no_stub_delta = crate::governance::without_stub_delta_cross_check();
    let _no_reduced = crate::governance::without_reduced_frontier_cross_check();
    let _no_newest = crate::governance::without_newest_loss_cross_check();
    let millis = |nanos: u64| nanos as f64 / 1_000_000.0;
    for scale in measurement_scales() {
        let records = 512 * scale;
        let leaves = records / 16;
        let (inputs, _) = leave_history(records, leaves);
        let evaluator = evaluate(&inputs);
        let measured = evaluator.measurements();
        let steps = evaluator.make_present_nanos_by_step();
        let sites = evaluator.ancestry_visits_by_site();
        let kinds = evaluator.judgment_kinds();
        let accept = kinds
            .get("TargetInviteAccepted")
            .copied()
            .unwrap_or_default();
        eprintln!(
            "G0 A3 split at {records} records ({leaves} leaves): make present {:.1} ms; \
             judgment {:.1} ms; accept {} judgments {:.3} ms; ancestry visits {}; newest losses \
             shared {} merged {}; loss frontier builds {} visits {} bases {} full walks {}",
            millis(measured.settle_present_nanos),
            millis(measured.judgment_nanos),
            accept.0,
            millis(accept.1),
            measured.ancestry_walk_visits,
            measured.newest_loss_shares,
            measured.newest_loss_merges,
            measured.loss_frontier_builds,
            measured.loss_frontier_visits,
            measured.loss_frontier_bases,
            measured.loss_frontier_full_walks
        );
        for (step, nanos) in &steps {
            eprintln!(
                "G0 A3 make-present step at {records} records: {step}: {:.1} ms",
                millis(*nanos)
            );
        }
        for (site, visits) in &sites {
            eprintln!("G0 A3 ancestry at {records} records: {site}: {visits} visits");
        }
    }
}

/// A cast of `members` accounts beside the owner, each with one device.
fn growth_cast(members: usize) -> Vec<Author> {
    let mut cast = vec![cast().remove(0)];
    for index in 1..=members {
        let mut account = [0x5c; 32];
        account[..8].copy_from_slice(&(index as u64).to_be_bytes());
        let mut manifest = [0x6d; 32];
        manifest[..8].copy_from_slice(&(index as u64).to_be_bytes());
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy((index % 251) as u8 + 1)).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: ManifestId::from_bytes(manifest),
        });
    }
    cast
}

/// One timed step at each history size: the next record's insert and the
/// state it changes, in microseconds, with the doubling ratio.
fn report_scaling(name: &str, sizes: &[usize], timings: &[Duration]) {
    for (index, (size, timing)) in sizes.iter().zip(timings).enumerate() {
        let ratio = if index == 0 {
            1.0
        } else {
            timing.as_secs_f64() / timings[index - 1].as_secs_f64()
        };
        eprintln!(
            "GROWTH {name}: H={size} next={:?} ({:.1} us) ratio={ratio:.2}",
            timing,
            timing.as_secs_f64() * 1_000_000.0
        );
    }
}

/// Times the write at index `size` of `inputs`: a fresh evaluator holds the
/// first `size` records, its state is warmed, then the next record is
/// inserted and the state it changes is built.
fn time_next(inputs: &[GovernanceInput], size: usize) -> Duration {
    let mut evaluator = evaluate(&inputs[..size]);
    let _ = evaluator.current_state();
    let started = Instant::now();
    let report = evaluator.insert(vec![inputs[size].clone()]);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let _ = evaluator.current_state();
    started.elapsed()
}

/// The inputs of `story`, for replaying its prefixes.
fn growth_inputs(story: &SignedPermissionStory<'_>) -> Vec<GovernanceInput> {
    story.inputs()
}

/// R1: one role's updates, with a fixed set of holders. Each update's
/// readers are the earlier updates and the holders' assignments; after the
/// fix each reader reads a memo, not every version pairwise.
#[test]
#[ignore = "opt-in growth measurement: role updates per subject"]
fn measure_role_updates_per_subject() {
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 8;
    let sizes = [50_usize, 100, 200];
    let updates = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7101, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("growth readers".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for author in cast.iter().skip(1).take(members) {
        let account = author.account;
        let membership = story
            .evaluator
            .current_state()
            .membership(account)
            .expect("member joined");
        story.control(
            0,
            None,
            RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
                version: WireVersion::new(),
                role_id: role,
                subject_account_id: account,
                subject_membership_operation_id: membership,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    for round in 0..updates {
        let permissions = if round % 2 == 0 {
            RoomPermissions::VIEW_CHANNEL
        } else {
            RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE)
        };
        story.control(
            0,
            None,
            RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                version: WireVersion::new(),
                role_id: role,
                name: RoomChannelName::new(format!("growth readers {round}")).unwrap(),
                permissions,
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let inputs = growth_inputs(&story);
    // The update records are the last `updates` inputs.
    let first_update = inputs.len() - updates - 1;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_update + size))
        .collect();
    report_scaling("role updates per subject", &sizes, &timings);
}

/// R1: everyone-mask updates. Every Space record reads the Everyone subject,
/// so before the fix each update re-judges every earlier record over every
/// version.
#[test]
#[ignore = "opt-in growth measurement: everyone-mask updates"]
fn measure_everyone_mask_updates() {
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 40;
    let sizes = [50_usize, 100, 200];
    let updates = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7102, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let base = member_bits();
    for round in 0..updates {
        let mask = if round % 2 == 0 {
            base.union(RoomPermissions::ADD_REACTIONS)
        } else {
            base
        };
        story.everyone(mask);
    }
    let inputs = growth_inputs(&story);
    let first_update = inputs.len() - updates - 2;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_update + size))
        .collect();
    report_scaling("everyone-mask updates", &sizes, &timings);
}

/// D1: member churn with access revocations. Each revocation reaches every
/// member the grant covered, so before the fix every revocation recomputes
/// every member's part.
#[test]
#[ignore = "opt-in growth measurement: member access revocations"]
fn measure_access_revocations() {
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 110;
    let sizes = [25_usize, 50, 100];
    let revocations = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7103, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let channel = story.channel();
    let mut grants = Vec::with_capacity(revocations);
    for author in cast.iter().skip(1).take(revocations) {
        let account = author.account;
        let membership = story
            .evaluator
            .current_state()
            .membership(account)
            .expect("member joined");
        grants.push(
            story.control(
                0,
                Some(channel),
                RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
                    version: WireVersion::new(),
                    grantee: RoomChannelAccessGrantee::Member {
                        account_id: account,
                        membership_operation_id: membership,
                    },
                    mode: RoomChannelAccessMode::READ_WRITE,
                    history: hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
        );
    }
    for grant in &grants {
        story.control(
            0,
            Some(channel),
            RoomScopedControlAction::channel_access_revoked(&RoomChannelAccessRevokedAction {
                version: WireVersion::new(),
                grant_operation_id: *grant,
                ext: Default::default(),
            })
            .unwrap()
            .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0xA5; 32])),
        );
    }
    let inputs = growth_inputs(&story);
    let first_revocation = inputs.len() - revocations - 1;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_revocation + size))
        .collect();
    report_scaling("member access revocations", &sizes, &timings);
}

/// R2/D2: role edits with many holders. Each edit queues every holder's
/// account part; before the fix each part recomputes the role's reductions
/// pairwise and keeps one take per reduction.
#[test]
#[ignore = "opt-in growth measurement: role edits with many holders"]
fn measure_role_edits_with_many_holders() {
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 80;
    let sizes = [25_usize, 50, 100];
    let updates = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7104, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("growth holders".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::ADD_REACTIONS),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for author in cast.iter().skip(1).take(members) {
        let account = author.account;
        let membership = story
            .evaluator
            .current_state()
            .membership(account)
            .expect("member joined");
        story.control(
            0,
            None,
            RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
                version: WireVersion::new(),
                role_id: role,
                subject_account_id: account,
                subject_membership_operation_id: membership,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    for round in 0..updates {
        let permissions = if round % 2 == 0 {
            RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE)
        } else {
            RoomPermissions::VIEW_CHANNEL
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::ADD_REACTIONS)
        };
        story.control(
            0,
            None,
            RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                version: WireVersion::new(),
                role_id: role,
                name: RoomChannelName::new(format!("growth holders {round}")).unwrap(),
                permissions,
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let inputs = growth_inputs(&story);
    let first_update = inputs.len() - updates - 1;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_update + size))
        .collect();
    report_scaling("role edits with many holders", &sizes, &timings);
}

/// R2 item 15: one channel's override versions. Every override reader folds
/// the subject's versions, so the next override's cost is what the per-subject
/// memo and its chain fast path must keep linear.
#[test]
#[ignore = "opt-in growth measurement: channel overrides"]
fn measure_channel_overrides() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let _no_memo_cross_check = crate::GovernanceState::without_rule_memo_cross_check_for_test();
    let _no_digest = crate::governance::without_digest_cross_check();
    let _no_stub = crate::governance::without_stub_cross_check();
    let _no_coverage = crate::governance::without_coverage_cross_check();
    let _no_frontier = crate::governance::without_frontier_cross_check();
    let members = 40;
    let sizes = [50_usize, 100, 200];
    let updates = *sizes.last().expect("sizes") + 1;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7106, member_bits());
    for index in 1..=members {
        story.join(index);
    }
    let channel = story.channel();
    for round in 0..updates {
        let allow = if round % 2 == 0 {
            RoomPermissions::ATTACH_FILES
        } else {
            RoomPermissions::NONE
        };
        story.override_(0, channel, Target::Everyone, allow, RoomPermissions::NONE);
    }
    let inputs = growth_inputs(&story);
    let first_update = inputs.len() - updates - 1;
    let timings: Vec<Duration> = sizes
        .iter()
        .map(|size| time_next(&inputs, first_update + size))
        .collect();
    report_scaling("channel overrides", &sizes, &timings);
}

/// R2: a role reduction and an access revocation keep one shared descriptor
/// each, take no per-member row, and still answer every holder's incarnation.
#[test]
fn shared_loss_descriptors_take_no_per_member_rows() {
    let members = 12;
    let cast = growth_cast(members);
    let mut story = SignedPermissionStory::new(&cast, 7105, member_bits());
    let channel = story.channel();
    story.join(1);
    let first_membership = story
        .evaluator
        .current_state()
        .membership(cast[1].account)
        .expect("first member joined");
    let grant = story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            grantee: RoomChannelAccessGrantee::Member {
                account_id: cast[1].account,
                membership_operation_id: first_membership,
            },
            mode: RoomChannelAccessMode::READ_WRITE,
            history: hub_core::room_permissions::RoomHistoryEntitlement::ALL_RETAINED,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for index in 2..=members {
        story.join(index);
    }
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("descriptor holders".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::ATTACH_FILES),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let mut holders = Vec::new();
    for author in cast.iter().skip(1).take(10) {
        let membership = story
            .evaluator
            .current_state()
            .membership(author.account)
            .expect("member joined");
        story.control(
            0,
            None,
            RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
                version: WireVersion::new(),
                role_id: role,
                subject_account_id: author.account,
                subject_membership_operation_id: membership,
                ext: Default::default(),
            })
            .unwrap(),
        );
        holders.push((author.account, membership));
    }
    let before = story.evaluator.current_state();
    let (_, _, takes_before) = before.shared_loss_counts();
    let reduction = story.control(
        0,
        None,
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new("descriptor holders".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE),
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap()
        .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0xA5; 32])),
    );
    let revocation = story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_access_revoked(&RoomChannelAccessRevokedAction {
            version: WireVersion::new(),
            grant_operation_id: grant,
            ext: Default::default(),
        })
        .unwrap()
        .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0xA5; 32])),
    );
    assert_eq!(
        story.evaluator.verdict(grant),
        Some(&GovernanceVerdict::Effective),
        "grant"
    );
    assert_eq!(
        story.evaluator.verdict(revocation),
        Some(&GovernanceVerdict::Effective),
        "revocation"
    );
    let state = story.evaluator.current_state();
    let (revocations, role_losses, takes_after) = state.shared_loss_counts();
    assert_eq!(revocations, 1, "one access-revocation descriptor");
    assert_eq!(role_losses, 1, "one role-reduction descriptor");
    assert_eq!(
        takes_after, takes_before,
        "neither loss adds a per-member take"
    );
    for (account, membership) in &holders {
        assert!(
            state.loss_subjects(reduction).contains(account),
            "the role reduction reaches {account:?}"
        );
        assert!(
            state
                .loss_incarnations(reduction, *account)
                .contains(membership),
            "the role reduction takes {membership:?}"
        );
    }
    assert_eq!(
        state.loss_incarnations(revocation, holders[0].0),
        BTreeSet::from([holders[0].1]),
        "the revocation takes the member's current incarnation"
    );
    assert!(
        !state
            .channel_permissions(holders[0].0, channel)
            .expect("member")
            .contains(RoomPermissions::ATTACH_FILES),
        "the reduction still takes the dropped bit"
    );
}
