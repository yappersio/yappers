use super::group_tests::assert_group_parity;
use super::*;
use hub_core::room_scoped_control::{
    RoomJoinLinkCreatedAction, RoomScopedJoinPolicy, RoomSpaceJoinPolicySetAction,
};
use hub_core::wire::Ed25519PublicKey;

#[test]
fn group_approval_member_invites_and_false_approval_links_have_no_effect() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 901);
    let (_, third) = join_both(&mut story);
    let policy = RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy: RoomScopedJoinPolicy::APPROVAL,
        ext: Default::default(),
    })
    .unwrap();
    let policy = story.space_record(0, &policy, vec![third]);
    let invite = story.invite(2, AccountId::from_bytes([91; 32]), vec![policy]);
    let link = RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
        version: WireVersion::new(),
        link_key: Ed25519PublicKey::from_bytes([92; 32]),
        expires_at_ms: None,
        max_uses: None,
        requires_approval: false,
        ext: Default::default(),
    })
    .unwrap();
    let link = story.space_record(2, &link, vec![policy]);
    let admin_invite = story.invite(0, AccountId::from_bytes([93; 32]), vec![policy]);
    assert_group_parity(
        &story,
        &[
            (invite, Class::NoEffect),
            (link, Class::NoEffect),
            (admin_invite, Class::Effective),
        ],
    );
}

#[test]
fn group_approval_admin_invite_admits_but_lost_admin_standing_voids_acceptance() {
    for demote in [false, true] {
        let cast = member_cap_cast();
        let mut story = Story::new_group(&cast, 902);
        let (_, third) = join_both(&mut story);
        let appointed = story.appoint(0, THIRD, third, vec![third]);
        let policy =
            RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
                version: WireVersion::new(),
                policy: RoomScopedJoinPolicy::APPROVAL,
                ext: Default::default(),
            })
            .unwrap();
        let policy = story.space_record(0, &policy, vec![appointed]);
        let pending = story.invite(2, cast[5].account, vec![policy]);
        let approved = story.invite(4, cast[5].account, vec![policy, pending]);
        let mut parents = vec![approved];
        if demote {
            parents.push(story.remove_admin(0, appointed, vec![approved]));
        }
        let accepted = story.accept(5, approved, parents);
        assert_group_parity(
            &story,
            &[
                (pending, Class::NoEffect),
                (approved, Class::Effective),
                (
                    accepted,
                    if demote {
                        Class::NoEffect
                    } else {
                        Class::Effective
                    },
                ),
            ],
        );
    }
}

#[test]
fn group_approval_invite_only_member_links_work_in_both_engines() {
    let cast = member_cap_cast();
    let mut story = Story::new_group(&cast, 903);
    let (_, third) = join_both(&mut story);
    let link = RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
        version: WireVersion::new(),
        link_key: Ed25519PublicKey::from_bytes([94; 32]),
        expires_at_ms: None,
        max_uses: Some(1),
        requires_approval: false,
        ext: Default::default(),
    })
    .unwrap();
    let link = story.space_record(2, &link, vec![third]);
    story.tick();
    let mut action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: cast[5].account,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    action.ext.link = Some(link);
    let invite = story.space_record(
        2,
        &RoomScopedControlAction::target_invite_created(&action).unwrap(),
        vec![link],
    );
    let accepted = story.accept(5, invite, vec![invite]);
    assert_group_parity(
        &story,
        &[
            (link, Class::Effective),
            (invite, Class::Effective),
            (accepted, Class::Effective),
        ],
    );
}

#[test]
fn group_approval_toggle_does_not_activate_pending_or_remove_observed_invites() {
    let cast = member_cap_cast();
    let mut story = Story::new_group(&cast, 904);
    let (_, third) = join_both(&mut story);
    let old = story.invite(2, cast[5].account, vec![third]);
    let set = |policy| {
        RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
            version: WireVersion::new(),
            policy,
            ext: Default::default(),
        })
        .unwrap()
    };
    let approval = story.space_record(0, &set(RoomScopedJoinPolicy::APPROVAL), vec![old]);
    let pending = story.invite(2, AccountId::from_bytes([98; 32]), vec![approval]);
    let off = story.space_record(0, &set(RoomScopedJoinPolicy::INVITE_ONLY), vec![pending]);
    let accepted = story.accept(5, old, vec![off]);
    assert_group_parity(
        &story,
        &[
            (old, Class::Effective),
            (pending, Class::NoEffect),
            (accepted, Class::Effective),
        ],
    );
}
#[test]
fn group_approval_issuer_losing_invite_voids_pending_direct_and_link_admissions() {
    let cast = member_cap_cast();
    let mut story = Story::new_group(&cast, 905);
    let (_, third) = join_both(&mut story);
    let invite = story.invite(2, cast[5].account, vec![third]);
    let control = RoomScopedControlAction::space_everyone_permissions_set(
        &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
            version: WireVersion::new(),
            permissions: RoomPermissions::GROUP_MEMBER_BASE,
            ext: Default::default(),
        },
    )
    .unwrap();
    let loss = story.space_record(0, &control, vec![invite]);
    let accepted = story.accept(5, invite, vec![loss]);
    assert_group_parity(
        &story,
        &[(invite, Class::Effective), (accepted, Class::NoEffect)],
    );
}
#[test]
fn group_approval_admin_can_deny_pending_request_and_member_cannot_revoke_admin_link() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 906);
    let (_, third) = join_both(&mut story);
    let set = RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy: RoomScopedJoinPolicy::APPROVAL,
        ext: Default::default(),
    })
    .unwrap();
    let policy = story.space_record(0, &set, vec![third]);
    let pending = story.invite(2, AccountId::from_bytes([96; 32]), vec![policy]);
    let denied = story.cancel(0, pending, vec![pending]);
    let action = RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
        version: WireVersion::new(),
        link_key: Ed25519PublicKey::from_bytes([97; 32]),
        expires_at_ms: None,
        max_uses: None,
        requires_approval: false,
        ext: Default::default(),
    })
    .unwrap();
    let link = story.space_record(0, &action, vec![denied]);
    let revoke = RoomScopedControlAction::join_link_revoked(
        &hub_core::room_scoped_control::RoomJoinLinkRevokedAction {
            version: WireVersion::new(),
            link_operation_id: link,
            ext: Default::default(),
        },
    )
    .unwrap();
    let revoked = story.space_record(2, &revoke, vec![link]);
    assert_group_parity(
        &story,
        &[
            (pending, Class::NoEffect),
            (denied, Class::Effective),
            (link, Class::Effective),
            (revoked, Class::NoEffect),
        ],
    );
}

#[test]
fn group_approval_link_use_limit_and_issuer_permission_loss_are_causal_in_both_engines() {
    let cast = member_cap_cast();
    let mut story = Story::new_group(&cast, 907);
    let (_, third) = join_both(&mut story);
    let control = RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
        version: WireVersion::new(),
        link_key: Ed25519PublicKey::from_bytes([99; 32]),
        expires_at_ms: None,
        max_uses: Some(1),
        requires_approval: false,
        ext: Default::default(),
    })
    .unwrap();
    let link = story.space_record(2, &control, vec![third]);
    let linked = |story: &mut Story<'_>,
                  source: RoomOperationId,
                  target: AccountId,
                  parents: Vec<RoomOperationId>| {
        story.tick();
        let mut invite = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: target,
            invite_nonce: story.builder.nonce(),
            expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
            ext: Default::default(),
        };
        invite.ext.link = Some(source);
        story.space_record(
            0,
            &RoomScopedControlAction::target_invite_created(&invite).unwrap(),
            parents,
        )
    };
    let first = linked(&mut story, link, cast[5].account, vec![link]);
    let second = linked(
        &mut story,
        link,
        AccountId::from_bytes([100; 32]),
        vec![first],
    );
    let fresh = story.space_record(
        2,
        &RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
            version: WireVersion::new(),
            link_key: Ed25519PublicKey::from_bytes([103; 32]),
            expires_at_ms: None,
            max_uses: None,
            requires_approval: false,
            ext: Default::default(),
        })
        .unwrap(),
        vec![second],
    );
    let loss = story.space_record(
        0,
        &RoomScopedControlAction::space_everyone_permissions_set(
            &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
                version: WireVersion::new(),
                permissions: RoomPermissions::GROUP_MEMBER_BASE,
                ext: Default::default(),
            },
        )
        .unwrap(),
        vec![fresh],
    );
    let third = linked(
        &mut story,
        fresh,
        AccountId::from_bytes([101; 32]),
        vec![loss],
    );
    assert_group_parity(
        &story,
        &[
            (link, Class::Effective),
            (first, Class::Effective),
            (second, Class::NoEffect),
            (third, Class::NoEffect),
        ],
    );
}

#[test]
fn group_approval_effective_link_management_is_admin_only() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 908);
    let (_, third) = join_both(&mut story);
    let link = story.space_record(
        2,
        &RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
            version: WireVersion::new(),
            link_key: Ed25519PublicKey::from_bytes([102; 32]),
            expires_at_ms: None,
            max_uses: None,
            requires_approval: false,
            ext: Default::default(),
        })
        .unwrap(),
        vec![third],
    );
    let revoke = story.space_record(
        2,
        &RoomScopedControlAction::join_link_revoked(
            &hub_core::room_scoped_control::RoomJoinLinkRevokedAction {
                version: WireVersion::new(),
                link_operation_id: link,
                ext: Default::default(),
            },
        )
        .unwrap(),
        vec![link],
    );
    assert_group_parity(
        &story,
        &[(link, Class::Effective), (revoke, Class::NoEffect)],
    );
}
