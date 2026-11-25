//! P2 (r11 review): a named fixture pinning the incremental loss-frontier
//! path when it answers with a whole base beyond a fork and a reduced loss.
//! Before this, only the always-on cross-check covered whatever the suites
//! happened to build.
use super::*;

/// A role update: a loss with no subject, so its frontier is whole and can
/// serve as a base.
fn p2_role_update(
    story: &mut SignedPermissionStory<'_>,
    author: usize,
    role: RoomOperationId,
    name: &str,
) -> RoomOperationId {
    story.control(
        author,
        None,
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new(name.to_string()).unwrap(),
            permissions: RoomPermissions::PIN_MESSAGES,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    )
}

/// A kick: a loss with a subject, so its stored frontier is reduced and
/// cannot serve as a base.
fn p2_kick(story: &mut SignedPermissionStory<'_>, acceptance: RoomOperationId) -> RoomOperationId {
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
    story.control(
        0,
        None,
        RoomScopedControlAction::denial(&RoomScopedDenialAction {
            version: WireVersion::new(),
            kind: RoomScopedDenialKind::GRANT_REVOKED,
            subject_account_id: MEMBER,
            grant_operation_id: Some(acceptance),
            cutoffs: BoundedVec::new(vec![cutoff]).unwrap(),
            ext: Default::default(),
        })
        .unwrap()
        .automatically_cut(hub_core::wire::SparseMerkleRoot::from_bytes([0xA5; 32])),
    )
}

/// A role definition for the base fixture.
fn p2_role(story: &mut SignedPermissionStory<'_>, name: &str) -> RoomOperationId {
    story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new(name.to_string()).unwrap(),
            permissions: RoomPermissions::NONE,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    )
}

/// Two whole role-update losses on separate branches, a fork of the second
/// branch, a reduced kick between them, and a final role update that names
/// all three. The bases write different roles, so neither names or reaches
/// the other. Returns the inputs before the final loss, that loss, and the
/// two bases.
fn p2_fixture() -> (
    Vec<GovernanceInput>,
    GovernanceInput,
    RoomOperationId,
    RoomOperationId,
) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 8812, member_bits());
    let role = p2_role(&mut story, "p2 role");
    let other_role = p2_role(&mut story, "p2 other role");
    // Base one on the owner's first device.
    let base_one = p2_role_update(&mut story, 0, role, "p2 base one");
    // The member joins so the kick has a subject.
    let member = story.join(2);
    // Base two on the owner's second device, naming only the other role, so
    // neither whole base holds the other.
    story.parents = Some(vec![other_role]);
    let base_two = p2_role_update(&mut story, 1, other_role, "p2 base two");
    // A fork of the second branch: two invites at the same chain place.
    let mut fork = Vec::with_capacity(2);
    for index in 0..2_u32 {
        story.parents = Some(vec![base_two]);
        story.place = Some((2, Some(base_two)));
        let mut target = [0xea; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        fork.push(
            story.control(
                1,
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
            ),
        );
    }
    // The reduced loss between the bases and the final loss.
    story.parents = Some(vec![base_one]);
    let kick = p2_kick(&mut story, member);
    // The final whole loss names both bases and traverses the reduced one.
    let target = {
        story.parents = Some(vec![kick, fork[0], fork[1]]);
        p2_role_update(&mut story, 0, role, "p2 target")
    };
    let mut inputs = story.inputs();
    let at = inputs
        .iter()
        .position(|input| input.operation.unsigned.operation_id == target)
        .expect("the target");
    let target = inputs.remove(at);
    (inputs, target, base_one, base_two)
}

#[test]
fn a_loss_between_two_bases_a_fork_and_a_reduced_loss_uses_a_stored_base() {
    let (before_inputs, target, base_one, base_two) = p2_fixture();
    let room = before_inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let report = evaluator.insert(before_inputs);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let (one_reaches_two, two_reaches_one) = evaluator
        .reaches_each_other(base_one, base_two)
        .expect("both bases");
    assert!(!one_reaches_two, "base one reaches base two");
    assert!(!two_reaches_one, "base two reaches base one");
    let before = evaluator.measurements();
    let report = evaluator.insert(vec![target]);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let after = evaluator.measurements();
    assert_eq!(
        after.loss_frontier_full_walks, before.loss_frontier_full_walks,
        "the base path fell back to the full walk"
    );
    // The deepest-first walk reaches both concurrent branches' whole bases,
    // so two bases answer this frontier; the full-walk cross-check still
    // compares every record of it.
    assert!(
        after.loss_frontier_bases >= before.loss_frontier_bases + 2,
        "the base path found {} bases, expected at least 2",
        after.loss_frontier_bases - before.loss_frontier_bases
    );
    assert_eq!(
        after.loss_frontier_builds,
        before.loss_frontier_builds + 1,
        "the fixture must build one loss frontier"
    );
}
