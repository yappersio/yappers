//! W1a: a checkpoint's roots are set roots over its entries (note 25,
//! section 1.2), so entry order and page shape cannot move them. W1b: the stub
//! list is the delta since `previous`, not the cumulative set.

use super::*;
use hub_core::governance_checkpoint::{CheckpointList, checkpoint_set_root};

fn role_defined(name: &str) -> RoomScopedControlAction {
    role_defined_with(name, RoomPermissions::PIN_MESSAGES)
}

fn role_defined_with(name: &str, permissions: RoomPermissions) -> RoomScopedControlAction {
    RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
        version: WireVersion::new(),
        name: RoomChannelName::new(name.into()).unwrap(),
        permissions,
        color: None,
        badge: None,
        hoist: false,
        ext: Default::default(),
    })
    .unwrap()
}

fn role_updated(role: RoomOperationId, name: &str) -> RoomScopedControlAction {
    RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
        version: WireVersion::new(),
        role_id: role,
        name: RoomChannelName::new(name.into()).unwrap(),
        permissions: RoomPermissions::PIN_MESSAGES,
        color: None,
        badge: None,
        hoist: false,
        ext: Default::default(),
    })
    .unwrap()
}

fn invite_at(
    story: &mut SignedPermissionStory<'_>,
    author: usize,
    last: RoomOperationId,
    index: u32,
) -> RoomOperationId {
    let mut target = [0xb1; 32];
    target[..4].copy_from_slice(&index.to_be_bytes());
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: AccountId::from_bytes(target),
        invite_nonce: story.story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    story.parents = Some(vec![last]);
    story.control(
        author,
        None,
        RoomScopedControlAction::target_invite_created(&action).unwrap(),
    )
}

#[test]
fn a_second_checkpoint_commits_only_the_stubs_since_its_previous() {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 231, member_bits());
    let role = story.control(0, None, role_defined("delta role"));
    story.control(0, None, role_updated(role, "first"));
    let mut last = story.control(0, None, role_updated(role, "second"));
    for index in 0..255 {
        last = invite_at(&mut story, 0, last, index);
    }
    let first = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    assert_eq!(first.stub_count, 1, "the superseded role update");
    let checkpoint = story.control(0, None, checkpoint_control(&first, None));
    let mut last = checkpoint;
    for index in 255..511 {
        last = invite_at(&mut story, 0, last, index);
    }
    let second = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    assert_eq!(
        second.stub_count, 0,
        "the previous checkpoint already committed the stub"
    );
    let later = story.control(0, None, checkpoint_control(&second, Some(checkpoint)));
    let evaluator = evaluate(&story.inputs());
    for id in [checkpoint, later] {
        assert_eq!(verdict(&evaluator, id), GovernanceVerdict::Effective);
    }
    assert_eq!(
        evaluator.checkpoint_stub_entries(later),
        evaluator.checkpoint_stub_entries(checkpoint),
        "the chain's cumulative list holds the first checkpoint's stub once"
    );
}

#[test]
fn the_union_of_stub_deltas_along_the_previous_chain_is_the_cumulative_list() {
    let (inputs, checkpoints) = checkpoint_life_with_role_updates(3);
    let evaluator = evaluate(&inputs);
    let mut committed: BTreeSet<Vec<u8>> = BTreeSet::new();
    for (round, id) in checkpoints.iter().enumerate() {
        let cumulative: BTreeSet<Vec<u8>> = evaluator
            .checkpoint_stub_entries(*id)
            .expect("a stored checkpoint")
            .into_iter()
            .collect();
        let expected: Vec<Vec<u8>> = cumulative.difference(&committed).cloned().collect();
        let digest = evaluator.checkpoint_digest(*id).expect("its digest");
        assert_eq!(
            (digest.stub_count, digest.stub_root),
            checkpoint_set_root(CheckpointList::Stubs, expected.iter().map(Vec::as_slice)),
            "round {round}"
        );
        if round == 0 {
            assert_eq!(digest.stub_count, 0, "nothing is superseded yet");
        } else {
            assert!(digest.stub_count > 0, "round {round}");
        }
        committed.extend(expected);
    }
    assert_eq!(
        committed,
        evaluator
            .checkpoint_stub_entries(*checkpoints.last().unwrap())
            .expect("the last checkpoint")
            .into_iter()
            .collect(),
        "the deltas' union is the old cumulative list"
    );
}

#[test]
fn two_concurrent_checkpoints_after_one_previous_both_take_effect() {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 233, member_bits());
    let membership = story.join(2);
    let admin = story.control(
        0,
        None,
        role_defined_with("branch admin", RoomPermissions::MANAGE_ROLES),
    );
    story.control(
        0,
        None,
        RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id: admin,
            subject_account_id: MEMBER,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let role = story.control(0, None, role_defined("branch role"));
    story.control(0, None, role_updated(role, "first"));
    let mut last = story.control(0, None, role_updated(role, "second"));
    for index in 0..255 {
        last = invite_at(&mut story, 0, last, index);
    }
    let first = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    let previous = story.control(0, None, checkpoint_control(&first, None));
    // Both branches draft their role update from the same snapshot, so neither
    // names the other's update as a head: each supersedes "second" alone.
    let drafting = evaluate(&story.inputs());
    // Two branches above `previous`, one per author chain: 255 invites and one
    // role update each, so both checkpoints are due and both newly supersede
    // the same role update.
    for index in 255..510 {
        let _ = invite_at(&mut story, 0, previous, index);
    }
    let (_, update_a) = sign_drafted_checkpoint(
        &mut story.story,
        &drafting,
        0,
        &role_updated(role, "branch a"),
        vec![previous],
    );
    for index in 510..765_u32 {
        let _ = invite_at(&mut story, 2, previous, index);
    }
    let (_, update_b) = sign_drafted_checkpoint(
        &mut story.story,
        &drafting,
        2,
        &role_updated(role, "branch b"),
        vec![previous],
    );
    let branching = evaluate(&story.inputs());
    let digest_a = branching
        .checkpoint_digest_at(story.story.space(), &[update_a])
        .unwrap();
    let digest_b = branching
        .checkpoint_digest_at(story.story.space(), &[update_b])
        .unwrap();
    assert_eq!(digest_a.stub_count, 1);
    assert_eq!(digest_b.stub_count, 1);
    assert_eq!(digest_a.stub_root, digest_b.stub_root, "the same new stub");
    let (_, checkpoint_a) = sign_drafted_checkpoint(
        &mut story.story,
        &drafting,
        0,
        &checkpoint_control(&digest_a, Some(previous)),
        vec![update_a],
    );
    let (_, checkpoint_b) = sign_drafted_checkpoint(
        &mut story.story,
        &drafting,
        2,
        &checkpoint_control(&digest_b, Some(previous)),
        vec![update_b],
    );
    let inputs = story.inputs();
    for reverse in [false, true] {
        let mut arrival = inputs.clone();
        if reverse {
            arrival.reverse();
        }
        let mut evaluator = GovernanceEvaluator::new(story.story.room(), NOW_MS);
        evaluator.insert(arrival);
        for id in [checkpoint_a, checkpoint_b] {
            assert_eq!(
                verdict(&evaluator, id),
                GovernanceVerdict::Effective,
                "{id:?} reverse={reverse}"
            );
        }
    }
}

#[test]
fn a_checkpoint_committing_the_cumulative_stub_list_is_a_mismatch() {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 235, member_bits());
    let role = story.control(0, None, role_defined("cumulative role"));
    story.control(0, None, role_updated(role, "first"));
    let mut last = story.control(0, None, role_updated(role, "second"));
    for index in 0..255 {
        last = invite_at(&mut story, 0, last, index);
    }
    let first = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    let previous = story.control(0, None, checkpoint_control(&first, None));
    let mut last = previous;
    for index in 255..511 {
        last = invite_at(&mut story, 0, last, index);
    }
    let mut second = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    assert_eq!(second.stub_count, 0);
    let cumulative = story
        .evaluator
        .checkpoint_stub_entries(previous)
        .expect("the previous checkpoint");
    (second.stub_count, second.stub_root) =
        checkpoint_set_root(CheckpointList::Stubs, cumulative.iter().map(Vec::as_slice));
    let checkpoint = story.control(0, None, checkpoint_control(&second, Some(previous)));
    let evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::NoEffect(ScopedRejectReason::CheckpointMismatch)
    );
}

#[test]
fn a_checkpoint_state_root_is_the_set_root_of_its_rows() {
    let cast = cast();
    let mut story = Story::new(&cast, 223, member_bits());
    let mut last = story.genesis;
    for index in 1..=8_u8 {
        last = story.invite(0, AccountId::from_bytes([index; 32]), vec![last]);
    }
    let evaluator = evaluate(&story.inputs());
    let digest = evaluator
        .checkpoint_digest_at(story.space(), &[last])
        .expect("the story's records are held");
    let state = evaluator.state();
    let rows = state.canonical_checkpoint_state_entries(None);
    assert_eq!(
        (digest.state_rows, digest.state_root),
        checkpoint_set_root(CheckpointList::State, rows.iter().map(Vec::as_slice))
    );
    let mut reordered = rows;
    reordered.reverse();
    assert_eq!(
        checkpoint_set_root(CheckpointList::State, reordered.iter().map(Vec::as_slice)),
        (digest.state_rows, digest.state_root)
    );
}
