//! P3 (r11 review): once more than `KEPT_CHECKPOINT_FRONTIERS` scopes pin a
//! kept checkpoint frontier, the count cannot fall to the limit again, so a
//! batch that derives nothing must not weigh those pinned frontiers once
//! more.
use super::*;

fn p3_rename(
    story: &mut SignedPermissionStory<'_>,
    channel: RoomChannelId,
    last: RoomOperationId,
    index: usize,
) -> RoomOperationId {
    story.parents = Some(vec![last]);
    story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomChannelName::new(format!("p3 rename {index}")).unwrap()),
            topic: None,
            icon: None,
            ext: Default::default(),
        })
        .unwrap(),
    )
}

fn p3_invite(
    story: &mut SignedPermissionStory<'_>,
    last: RoomOperationId,
    index: u32,
) -> RoomOperationId {
    let mut target = [0xe8; 32];
    target[..4].copy_from_slice(&index.to_be_bytes());
    story.parents = Some(vec![last]);
    story.control(
        0,
        None,
        RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: AccountId::from_bytes(target),
            invite_nonce: story.story.builder.nonce(),
            expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock()).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    )
}

/// Four channel checkpoints and one Space checkpoint, so five scopes keep a
/// measured coverage and pin their checkpoint frontiers, plus one Space
/// invite after them that derives no frontier.
fn p3_five_scope_fixture() -> (Vec<GovernanceInput>, GovernanceInput) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 8811, member_bits());
    let room = story.story.room();
    for channel_index in 0..4 {
        let channel = story.channel();
        let mut last = story
            .story
            .history()
            .iter()
            .rev()
            .find(|operation| operation.unsigned.id_body.scope.channel_id == Some(channel))
            .map(|operation| operation.unsigned.operation_id)
            .expect("the channel grant");
        for index in 0..256 {
            last = p3_rename(&mut story, channel, last, channel_index * 256 + index);
        }
        let scope = super::super::channel_scope(room, channel);
        let digest = story
            .evaluator
            .checkpoint_digest_at(scope, &[last])
            .unwrap();
        story.parents = Some(vec![last]);
        let _ = story.control(0, Some(channel), checkpoint_control(&digest, None));
    }
    let mut last = story.story.genesis;
    for index in 0..256_u32 {
        last = p3_invite(&mut story, last, index);
    }
    let digest = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    story.parents = Some(vec![last]);
    let checkpoint = story.control(0, None, checkpoint_control(&digest, None));
    let after = p3_invite(&mut story, checkpoint, 256);
    let mut inputs = story.inputs();
    let at = inputs
        .iter()
        .position(|input| input.operation.unsigned.operation_id == after)
        .expect("the record after the checkpoint");
    let after = inputs.remove(at);
    (inputs, after)
}

#[test]
fn the_trim_does_not_rescan_when_only_pinned_frontiers_exceed_the_limit() {
    let (inputs, after) = p3_five_scope_fixture();
    let mut evaluator = evaluate(&inputs);
    assert_eq!(
        evaluator.kept_coverage_scopes(),
        5,
        "five scopes must keep a checkpoint coverage"
    );
    let scans = evaluator.measurements().trim_visited;
    let report = evaluator.insert(vec![after]);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    assert_eq!(
        evaluator.measurements().trim_visited,
        scans,
        "a batch deriving no frontier weighed the pinned frontiers again"
    );
    assert_eq!(evaluator.kept_coverage_scopes(), 5);
}
