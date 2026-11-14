use super::group_tests::assert_group_parity;
use super::*;
use hub_core::room_scoped_control::{
    RoomJoinLinkCreatedAction, RoomScopedJoinPolicy, RoomSpaceJoinPolicySetAction,
};
use hub_core::wire::Ed25519PublicKey;

fn policy_control(policy: RoomScopedJoinPolicy) -> RoomScopedControlAction {
    RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy,
        ext: Default::default(),
    })
    .unwrap()
}

#[test]
fn group_approval_concurrent_policy_uses_only_issuance_past_in_both_id_orders() {
    let mut orders = BTreeSet::new();
    let mut link_orders = BTreeSet::new();
    for seed in 930..950 {
        let cast = member_cap_cast();
        let mut story = Story::new_group(&cast, seed);
        let (_, third) = join_both(&mut story);
        let policy = story.space_record(
            0,
            &policy_control(RoomScopedJoinPolicy::APPROVAL),
            vec![third],
        );
        // Different author chains and the common parent only: a real DAG fork.
        let invite = story.invite(2, cast[5].account, vec![third]);
        let link = story.space_record(
            4,
            &RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
                version: WireVersion::new(),
                link_key: Ed25519PublicKey::from_bytes([110; 32]),
                expires_at_ms: None,
                max_uses: None,
                requires_approval: false,
                ext: Default::default(),
            })
            .unwrap(),
            vec![third],
        );
        let accepted = story.accept(5, invite, vec![invite, policy, link]);
        orders.insert(invite < policy);
        link_orders.insert(link < policy);
        assert_group_parity(
            &story,
            &[
                (invite, Class::Effective),
                (link, Class::Effective),
                (accepted, Class::Effective),
            ],
        );
        if orders.len() == 2 && link_orders.len() == 2 {
            break;
        }
    }
    assert_eq!(orders.len(), 2);
    assert_eq!(link_orders.len(), 2);
}

#[test]
fn group_approval_pending_policy_is_not_prunable_and_reload_keeps_proposal_pending() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 951);
    let (_, third) = join_both(&mut story);
    let on = story.space_record(
        0,
        &policy_control(RoomScopedJoinPolicy::APPROVAL),
        vec![third],
    );
    let pending = story.invite(2, AccountId::from_bytes([111; 32]), vec![on]);
    let off = story.space_record(
        0,
        &policy_control(RoomScopedJoinPolicy::INVITE_ONLY),
        vec![pending],
    );
    let full = assert_group_parity(&story, &[(pending, Class::NoEffect)]);
    let digest = full.checkpoint_digest_at(story.space(), &[off]).unwrap();
    assert_eq!(
        digest.stub_count, 0,
        "GROUP policies are issuance evidence, never replaceable settings"
    );
    assert!(full.stub(on).is_none());
    assert!(full.stub(off).is_none());
    let rename = |name: &str| {
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new(name.into()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap()
    };
    let old_name = story.space_record(0, &rename("old"), vec![off]);
    let mut head = story.space_record(0, &rename("new"), vec![old_name]);
    for n in 0..256 {
        let mut target = [120; 32];
        target[..2].copy_from_slice(&(n as u16).to_le_bytes());
        head = story.invite(0, AccountId::from_bytes(target), vec![head]);
    }
    let full = evaluate(&story.inputs());
    let digest = full.checkpoint_digest_at(story.space(), &[head]).unwrap();
    assert_eq!(
        digest.stub_count, 1,
        "only the dominated name can be pruned"
    );
    let checkpoint = story.space_record(0, &checkpoint_control(&digest, None), vec![head]);
    let full = evaluate(&story.inputs());
    assert_eq!(
        full.verdict(checkpoint),
        Some(&GovernanceVerdict::Effective)
    );
    for reverse in [false, true] {
        let mut loaded = GovernanceEvaluator::new(story.room(), NOW_MS);
        loaded.seed(
            BTreeMap::new(),
            BTreeMap::from([(checkpoint, digest.clone())]),
        );
        loaded.seed_stubs(BTreeMap::from([(old_name, full.stub(old_name).unwrap())]));
        let mut inputs: Vec<_> = story
            .inputs()
            .into_iter()
            .filter(|input| input.operation.unsigned.operation_id != old_name)
            .collect();
        if reverse {
            inputs.reverse();
        }
        for batch in inputs.chunks(7) {
            loaded.insert(batch.to_vec());
        }
        assert_eq!(loaded.verdict(pending), full.verdict(pending));
        assert_eq!(
            loaded.current_state().group_pending_approvals().count(),
            full.state().group_pending_approvals().count()
        );
    }
}

fn linked_invite(
    story: &mut Story<'_>,
    author: usize,
    link: RoomOperationId,
    target: AccountId,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let mut action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: target,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    action.ext.link = Some(link);
    story.space_record(
        author,
        &RoomScopedControlAction::target_invite_created(&action).unwrap(),
        parents,
    )
}

#[test]
fn group_approval_admin_removal_concurrent_with_invite_and_transfer_before_acceptance() {
    for transfer in [false, true] {
        let cast = member_cap_cast();
        let mut story = Story::new_group(&cast, 960 + u64::from(transfer));
        let (member, third) = join_both(&mut story);
        let appointed = story.appoint(0, THIRD, third, vec![third]);
        let policy = story.space_record(
            0,
            &policy_control(RoomScopedJoinPolicy::APPROVAL),
            vec![appointed],
        );
        if transfer {
            let invite = story.invite(0, cast[5].account, vec![policy]);
            let lost = story.hand_over(0, 2, MEMBER, member, vec![invite]);
            let accepted = story.accept(5, invite, vec![invite, lost]);
            assert_group_parity(
                &story,
                &[(invite, Class::Effective), (accepted, Class::NoEffect)],
            );
        } else {
            let removed = story.remove_admin(0, appointed, vec![policy]);
            let invite = story.invite(4, cast[5].account, vec![policy]);
            let accepted = story.accept(5, invite, vec![invite, removed]);
            assert_group_parity(
                &story,
                &[(invite, Class::NoEffect), (accepted, Class::NoEffect)],
            );
        }
    }
}

#[test]
fn group_approval_pending_link_cannot_admit_and_third_member_cannot_cancel_proposal() {
    let cast = member_cap_cast();
    let mut story = Story::new_group(&cast, 962);
    let (_, third) = join_both(&mut story);
    let on = story.space_record(
        0,
        &policy_control(RoomScopedJoinPolicy::APPROVAL),
        vec![third],
    );
    let pending = story.invite(2, cast[5].account, vec![on]);
    let cancelled = story.cancel(4, pending, vec![pending]);
    let link = story.space_record(
        2,
        &RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
            version: WireVersion::new(),
            link_key: Ed25519PublicKey::from_bytes([121; 32]),
            expires_at_ms: None,
            max_uses: None,
            requires_approval: false,
            ext: Default::default(),
        })
        .unwrap(),
        vec![on],
    );
    let forged = linked_invite(&mut story, 0, link, cast[5].account, vec![link]);
    let accepted = story.accept(5, forged, vec![forged]);
    assert_group_parity(
        &story,
        &[
            (cancelled, Class::NoEffect),
            (link, Class::NoEffect),
            (forged, Class::NoEffect),
            (accepted, Class::NoEffect),
        ],
    );
}

#[test]
fn group_approval_link_revoke_concurrent_with_redemption_and_exact_expiry() {
    for expired in [false, true] {
        let cast = member_cap_cast();
        let mut story = Story::new_group(&cast, 963 + u64::from(expired));
        let (_, third) = join_both(&mut story);
        let expires = story.builder.clock() + 2_000;
        let link = story.space_record(
            2,
            &RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
                version: WireVersion::new(),
                link_key: Ed25519PublicKey::from_bytes([122; 32]),
                expires_at_ms: Some(expires),
                max_uses: None,
                requires_approval: false,
                ext: Default::default(),
            })
            .unwrap(),
            vec![third],
        );
        let revoke = story.space_record(
            0,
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
        if expired {
            story.builder.step = (expires - 1_000 - 1) as usize * 2;
        }
        let invite = linked_invite(&mut story, 2, link, cast[5].account, vec![link]);
        if expired {
            assert_eq!(
                story
                    .history()
                    .last()
                    .unwrap()
                    .unsigned
                    .id_body
                    .created_at_ms,
                expires
            );
        }
        let accepted = story.accept(5, invite, vec![invite, revoke]);
        let class = if expired {
            Class::NoEffect
        } else {
            Class::Effective
        };
        assert_group_parity(&story, &[(invite, class), (accepted, class)]);
    }
}

#[test]
fn group_approval_approved_link_admission_at_49_and_refusal_at_50() {
    let cast = super::group_tests::group_cast();
    let mut story = Story::new_group(&cast, 966);
    let mut head = story.genesis;
    for (n, cast_member) in cast.iter().enumerate().take(49).skip(1) {
        let invite = story.invite(0, cast_member.account, vec![head]);
        head = story.accept(n, invite, vec![invite]);
    }
    let on = story.space_record(
        0,
        &policy_control(RoomScopedJoinPolicy::APPROVAL),
        vec![head],
    );
    let link = story.space_record(
        0,
        &RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
            version: WireVersion::new(),
            link_key: Ed25519PublicKey::from_bytes([123; 32]),
            expires_at_ms: None,
            max_uses: None,
            requires_approval: false,
            ext: Default::default(),
        })
        .unwrap(),
        vec![on],
    );
    let first = linked_invite(&mut story, 0, link, cast[49].account, vec![link]);
    let joined = story.accept(49, first, vec![first]);
    let second = linked_invite(&mut story, 0, link, cast[50].account, vec![joined]);
    let refused = story.accept(50, second, vec![second]);
    let result = assert_group_parity(
        &story,
        &[(joined, Class::Effective), (refused, Class::NoEffect)],
    );
    assert_eq!(result.state().members().count(), 50);
}

#[test]
fn group_approval_reappointment_does_not_restore_an_invites_named_admin_grant() {
    let cast = member_cap_cast();
    let mut story = Story::new_group(&cast, 952);
    let (_, third) = join_both(&mut story);
    let appointed = story.appoint(0, THIRD, third, vec![third]);
    let policy = story.space_record(
        0,
        &policy_control(RoomScopedJoinPolicy::APPROVAL),
        vec![appointed],
    );
    let invite = story.invite(4, cast[5].account, vec![policy]);
    let removed = story.remove_admin(0, appointed, vec![invite]);
    let reappointed = story.appoint(0, THIRD, third, vec![removed]);
    let accepted = story.accept(5, invite, vec![reappointed, invite]);
    assert_group_parity(
        &story,
        &[(invite, Class::Effective), (accepted, Class::NoEffect)],
    );
}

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
