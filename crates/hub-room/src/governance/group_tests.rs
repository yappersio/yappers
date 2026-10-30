use super::*;

/// A device-loss history whose fold holds unsettled revocations and an epoch
/// the model holds: the oracle's bounded loss-cycle boundary marks the epoch
/// unsettled by itself, and every record left in the comparison matches.
/// Random histories move with every rule that changes what one admits, so
/// the seed is the one that shows this today.
#[test]
fn group_current_space_device_seed_212_matches_fold() {
    let cast = cast();
    let (room, history) = random_mixed_history(&cast, 212, true, true, true, false);
    let state = reduce_scoped_space(room, &history).unwrap();
    let derivation = derive(&history, &state);
    let evaluated = evaluate(&derivation.inputs);
    let records = Records::of(&history);
    let mut differences = derivation.differences.clone();
    for input in &derivation.inputs {
        let id = input.operation.unsigned.operation_id;
        if evaluated.cut_component_size(id) > 1 {
            differences.entry(id).or_insert(Difference::Ranked);
        }
    }
    mark_unsettled(&records, &derivation, &state, &mut differences);
    assert!(
        !state.unsettled_revocations().is_empty(),
        "current identity layout exercises the oracle's bounded loss-cycle boundary"
    );
    let held_epoch = records
        .list
        .iter()
        .find(|(record, action)| {
            matches!(action, Action::ChannelKeyEpoch(_))
                && evaluated.verdict(record.unsigned.operation_id) == Some(&GovernanceVerdict::Held)
                && fold_class(&state, record.unsigned.operation_id) == Class::Effective
        })
        .unwrap()
        .0
        .unsigned
        .operation_id;
    assert!(differences.contains_key(&held_epoch));
    let mut unsettled = BTreeMap::new();
    mark_unsettled(&records, &derivation, &state, &mut unsettled);
    assert_eq!(unsettled.get(&held_epoch), Some(&Difference::Unsettled));

    taint(&records, &derivation, &state, &evaluated, &mut differences);
    for (record, _) in &records.list {
        let id = record.unsigned.operation_id;
        if !differences.contains_key(&id) {
            assert_eq!(
                fold_class(&state, id),
                model_class(evaluated.verdict(id)),
                "{}: {:?}",
                describe(&records, id),
                evaluated.verdict(id)
            );
        }
    }
}

pub(super) fn group_cast() -> Vec<Author> {
    let mut result = vec![cast().remove(0)];
    for index in 1..=52_u8 {
        result.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy(index + 40)).unwrap(),
            account: AccountId::from_bytes([index + 80; 32]),
            manifest: ManifestId::from_bytes([index + 140; 32]),
        });
    }
    result
}

fn slot(
    story: &mut Story<'_>,
    author: usize,
    nonce: [u8; 32],
    kind: RoomChannelType,
) -> (RoomChannelId, RoomOperationId) {
    story.tick();
    let channel = RoomChannelIdBody {
        version: WireVersion::new(),
        room_id: story.room(),
        nonce,
    };
    let id = derive_room_channel_id(&channel).unwrap();
    let action = RoomChannelCreatedAction {
        version: WireVersion::new(),
        kind: RoomChannelCreatedKind::GENESIS,
        channel_type: kind,
        channel,
        name: RoomChannelName::new("group".into()).unwrap(),
        icon: None,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_created(&action).unwrap();
    let draft = Draft {
        scope: super::super::channel_scope(story.room(), id),
        authority: super::super::space_authority(story.room()),
        kind: RoomOperationKind::GOVERNANCE,
        payload: governance_payload(&control),
        parents: Vec::new(),
        name_heads: false,
    };
    let creation = story.sign(author, draft, Vec::new(), None);
    (id, creation)
}

pub(super) fn assert_group_parity(
    story: &Story<'_>,
    probes: &[(RoomOperationId, Class)],
) -> GovernanceEvaluator {
    let inputs = story.inputs();
    let mut expected = evaluate(&inputs);
    let mut shuffled = inputs.clone();
    let mut rng = SplitMix64(801);
    for mode in 0..5 {
        if mode == 0 {
            shuffled.reverse();
        } else {
            for index in (1..shuffled.len()).rev() {
                let other = rng.below(index + 1);
                shuffled.swap(index, other);
            }
        }
        let mut actual = evaluate(&shuffled);
        assert_eq!(outcome(&actual).0, outcome(&expected).0);
        assert_eq!(
            actual
                .current_state()
                .first_difference(&expected.current_state()),
            None
        );
        let folded = reduce_scoped_space(
            story.room(),
            &shuffled
                .iter()
                .map(|i| i.operation.as_ref().clone())
                .collect::<Vec<_>>(),
        )
        .unwrap();
        for (id, class) in probes {
            assert_eq!(model_class(actual.verdict(*id)), *class, "evaluator {id:?}");
            assert_eq!(fold_class(&folded, *id), *class, "fold {id:?}");
        }
    }
    expected
}

#[test]
fn group_only_founder_matching_text_and_voice_slots_are_effective() {
    for (author, nonce, kind, expected) in [
        (0, [201; 32], RoomChannelType::TEXT, Class::Effective),
        (0, [202; 32], RoomChannelType::VOICE, Class::Effective),
        (0, [201; 32], RoomChannelType::VOICE, Class::NoEffect),
        (0, [202; 32], RoomChannelType::TEXT, Class::NoEffect),
        (0, [203; 32], RoomChannelType::TEXT, Class::NoEffect),
        (2, [201; 32], RoomChannelType::TEXT, Class::NoEffect),
    ] {
        let cast = cast();
        let mut story = Story::new_group(&cast, 804);
        join_both(&mut story);
        let (_, created) = slot(&mut story, author, nonce, kind);
        assert_group_parity(&story, &[(created, expected)]);
    }
}

#[test]
fn group_concurrent_at_49_converges_and_next_join_after_overshoot_is_refused() {
    let cast = group_cast();
    let mut story = Story::new_group(&cast, 805);
    let mut last = story.genesis;
    for (index, cast_member) in cast.iter().enumerate().take(49).skip(1) {
        let invite = story.invite(0, cast_member.account, vec![last]);
        last = story.accept(index, invite, vec![invite]);
    }
    let invite_a = story.invite(0, cast[49].account, vec![last]);
    let invite_b = story.invite(0, cast[50].account, vec![last]);
    let a = story.accept(49, invite_a, vec![invite_a]);
    let b = story.accept(50, invite_b, vec![invite_b]);
    let next_invite = story.invite(0, cast[51].account, vec![a, b]);
    let next = story.accept(51, next_invite, vec![next_invite]);
    let result = assert_group_parity(
        &story,
        &[
            (a, Class::Effective),
            (b, Class::Effective),
            (next, Class::NoEffect),
        ],
    );
    assert_eq!(result.state().member_count(), 51);
    assert_eq!(
        verdict(&result, next),
        no_effect(ScopedRejectReason::SpaceFull)
    );
}

#[test]
fn group_edit_info_allows_independent_description_but_no_policy_management() {
    use hub_core::room_scoped_control::{
        RoomDescription, RoomScopedJoinPolicy, RoomSpaceJoinPolicySetAction, RoomSpaceUpdatedAction,
    };
    let cast = cast();
    let mut story = Story::new_group(&cast, 806);
    let (_, joined) = join_both(&mut story);
    let everyone = RoomScopedControlAction::space_everyone_permissions_set(
        &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
            version: WireVersion::new(),
            permissions: RoomPermissions::GROUP_MEMBER_DEFAULT.union(RoomPermissions::EDIT_INFO),
            ext: Default::default(),
        },
    )
    .unwrap();
    let mask = story.space_record(0, &everyone, vec![joined]);
    let description = RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: None,
        description: Some(RoomDescription::new("Friends".into()).unwrap()),
        ext: Default::default(),
    })
    .unwrap();
    let info = story.space_record(2, &description, vec![mask]);
    let rename = RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new("Circle".into()).unwrap()),
        description: None,
        ext: Default::default(),
    })
    .unwrap();
    let name = story.space_record(0, &rename, vec![info]);
    let policy = RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy: RoomScopedJoinPolicy::APPROVAL,
        ext: Default::default(),
    })
    .unwrap();
    let denied = story.space_record(2, &policy, vec![info]);
    let result = assert_group_parity(
        &story,
        &[
            (mask, Class::Effective),
            (info, Class::Effective),
            (name, Class::Effective),
            (denied, Class::NotAdmitted),
        ],
    );
    assert_eq!(result.state().name().unwrap().as_str(), "Circle");
    assert_eq!(result.state().description(), Some("Friends"));
    assert_eq!(fold(&story).description(), Some("Friends"));
    let digest = result.checkpoint_digest_at(story.space(), &[name]).unwrap();
    assert_eq!(digest.members, 3);
    let mut reverse = story.inputs();
    reverse.reverse();
    assert_eq!(
        evaluate(&reverse).checkpoint_digest_at(story.space(), &[name]),
        Some(digest)
    );
}

#[test]
fn group_channel_and_category_structure_is_fixed_for_owner_admin_and_member() {
    use hub_core::room_scoped_control::*;
    use hub_core::{fractional_index::OrderKey, room_category::RoomCategoryIdBody};
    for author in [0, 2, 4] {
        let cast = cast();
        let mut story = Story::new_group(&cast, 807);
        let (member, _) = join_both(&mut story);
        story.appoint(0, MEMBER, member, vec![]);
        let (text, created) = slot(&mut story, 0, [201; 32], RoomChannelType::TEXT);
        let genesis = story.genesis;
        let self_grant = story.grant(
            0,
            text,
            RoomChannelAccessGrantee::Member {
                account_id: OWNER,
                membership_operation_id: genesis,
            },
            vec![created],
        );
        let everyone = story.grant(
            0,
            text,
            RoomChannelAccessGrantee::Everyone,
            vec![self_grant],
        );
        let (voice, voice_created) = slot(&mut story, 0, [202; 32], RoomChannelType::VOICE);
        let category_body = RoomCategoryIdBody {
            version: WireVersion::new(),
            room_id: story.room(),
            nonce: [77; 32],
        };
        let category = derive_room_category_id(&category_body).unwrap();
        let version = WireVersion::new();
        let controls = vec![
            (
                None,
                RoomScopedControlAction::category_created(&RoomCategoryCreatedAction {
                    version,
                    kind: RoomCategoryCreatedKind::GENESIS,
                    category: category_body,
                    name: RoomChannelName::new("category".into()).unwrap(),
                    order_key: OrderKey::first(),
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            (
                None,
                RoomScopedControlAction::category_updated(&RoomCategoryUpdatedAction {
                    version,
                    category_id: category,
                    name: Some(RoomChannelName::new("changed".into()).unwrap()),
                    order_key: None,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            (
                None,
                RoomScopedControlAction::category_archived(&RoomCategoryArchivedAction {
                    version,
                    category_id: category,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            (
                Some(text),
                RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
                    version,
                    name: Some(RoomChannelName::new("changed".into()).unwrap()),
                    topic: None,
                    icon: None,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            (
                Some(voice),
                RoomScopedControlAction::channel_archived(&RoomChannelArchivedAction {
                    version,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            (
                Some(text),
                RoomScopedControlAction::channel_placement_set(&RoomChannelPlacementSetAction {
                    version,
                    category_id: None,
                    order_key: OrderKey::first(),
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            (
                Some(text),
                RoomScopedControlAction::channel_permission_override_set(
                    &RoomChannelPermissionOverrideSetAction {
                        version,
                        target: RoomPermissionOverrideTarget::Everyone,
                        allow: RoomPermissions::NONE,
                        deny: RoomPermissions::ADD_REACTIONS,
                        ext: Default::default(),
                    },
                )
                .unwrap(),
            ),
            (
                Some(text),
                RoomScopedControlAction::channel_access_revoked(&RoomChannelAccessRevokedAction {
                    version,
                    grant_operation_id: everyone,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
            (
                Some(text),
                RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
                    version,
                    grantee: RoomChannelAccessGrantee::Everyone,
                    history: RoomHistoryEntitlement::ALL_RETAINED,
                    mode: RoomChannelAccessMode::READ_WRITE,
                    ext: Default::default(),
                })
                .unwrap(),
            ),
        ];
        let mut probes = vec![
            (created, Class::Effective),
            (voice_created, Class::Effective),
            (self_grant, Class::Effective),
            (everyone, Class::Effective),
        ];
        for (channel, control) in controls {
            story.tick();
            let id = match channel {
                Some(channel) => story.channel_record(author, channel, &control, vec![]),
                None => story.space_record(author, &control, vec![]),
            };
            probes.push((id, Class::NoEffect));
        }
        let result = assert_group_parity(&story, &probes);
        assert_eq!(result.state().channels().count(), 2);
        assert!(!result.state().is_channel_archived(voice));
        assert_eq!(result.state().categories().count(), 0);
    }
}

#[test]
fn group_custom_role_lifecycle_stays_without_effect() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 808);
    let (member, _) = join_both(&mut story);
    let role = story.define_role(0, RoomPermissions::EDIT_INFO, vec![]);
    let update = story.update_role(0, role, RoomPermissions::INVITE, vec![role]);
    let delete = story.delete_role(0, role, vec![update]);
    let assign = RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
        version: WireVersion::new(),
        role_id: role,
        subject_account_id: MEMBER,
        subject_membership_operation_id: member,
        ext: Default::default(),
    })
    .unwrap();
    let assigned = story.space_record(0, &assign, vec![role]);
    let unassign = RoomScopedControlAction::role_unassigned(&RoomRoleUnassignedAction {
        version: WireVersion::new(),
        assignment_operation_id: assigned,
        ext: Default::default(),
    })
    .unwrap();
    let removed = story.space_record(0, &unassign, vec![assigned]);
    assert_group_parity(
        &story,
        &[
            (role, Class::NoEffect),
            (update, Class::NoEffect),
            (delete, Class::NoEffect),
            (assigned, Class::NoEffect),
            (removed, Class::NoEffect),
        ],
    );
}

#[test]
fn group_sequential_51st_admission_has_no_effect_in_both_engines() {
    let cast = group_cast();
    let mut story = Story::new_group(&cast, 803);
    let mut last = story.genesis;
    for (index, cast_member) in cast.iter().enumerate().take(51).skip(1) {
        let invite = story.invite(0, cast_member.account, vec![last]);
        last = story.accept(index, invite, vec![invite]);
    }
    let evaluated = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluated, last),
        no_effect(ScopedRejectReason::SpaceFull)
    );
    assert_eq!(evaluated.state().member_count(), 50);
    assert_eq!(fold_class(&fold(&story), last), Class::NoEffect);
}

#[test]
fn group_extra_channel_and_custom_role_have_no_effect_in_both_engines() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 801);
    let (_, extra) = story.create_channel(0);
    let role = story.define_role(0, RoomPermissions::INVITE, vec![]);
    let inputs = story.inputs();
    for reverse in [false, true] {
        let mut ordered = inputs.clone();
        if reverse {
            ordered.reverse();
        }
        let evaluated = evaluate(&ordered);
        assert!(matches!(
            verdict(&evaluated, extra),
            GovernanceVerdict::NoEffect(_)
        ));
        assert!(matches!(
            verdict(&evaluated, role),
            GovernanceVerdict::NoEffect(_)
        ));
    }
    let folded = fold(&story);
    assert_eq!(fold_class(&folded, extra), Class::NoEffect);
    assert_eq!(fold_class(&folded, role), Class::NoEffect);
}

#[test]
fn group_ordinary_member_may_stream_in_the_group_call() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 806);
    join_both(&mut story);
    let (voice, created) = slot(&mut story, 0, [202; 32], RoomChannelType::VOICE);
    // The call's grants as group creation writes them: the founder, then everyone.
    let founder = RoomChannelAccessGrantee::Member {
        account_id: OWNER,
        membership_operation_id: story.genesis,
    };
    let own = story.grant(0, voice, founder, vec![created]);
    let everyone = story.grant(0, voice, RoomChannelAccessGrantee::Everyone, vec![own]);
    let probes = [created, own, everyone].map(|id| (id, Class::Effective));
    let mut evaluated = assert_group_parity(&story, &probes);
    let state = evaluated.current_state();
    let held = state.channel_permissions(MEMBER, voice).unwrap();
    assert!(held.contains(RoomPermissions::STREAM));
    assert!(state.stream_standing(MEMBER, voice));
}

#[test]
fn group_member_mask_cannot_add_manage_space_in_both_engines() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 802);
    let control = RoomScopedControlAction::space_everyone_permissions_set(
        &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
            version: WireVersion::new(),
            permissions: RoomPermissions::GROUP_MEMBER_DEFAULT.union(RoomPermissions::MANAGE_SPACE),
            ext: Default::default(),
        },
    )
    .unwrap();
    let update = story.space_record(0, &control, vec![]);
    let evaluated = evaluate(&story.inputs());
    assert!(matches!(
        verdict(&evaluated, update),
        GovernanceVerdict::NoEffect(_)
    ));
    assert_eq!(fold_class(&fold(&story), update), Class::NoEffect);
}

#[test]
fn group_wrong_type_creation_cannot_poison_the_committed_slot() {
    let mut exercised_lower_id = false;
    for seed in 810..818 {
        let cast = cast();
        let mut story = Story::new_group(&cast, seed);
        let (_, wrong) = slot(&mut story, 1, [201; 32], RoomChannelType::VOICE);
        let (_, right) = slot(&mut story, 0, [201; 32], RoomChannelType::TEXT);
        if wrong < right {
            exercised_lower_id = true;
            assert_group_parity(
                &story,
                &[(wrong, Class::NoEffect), (right, Class::Effective)],
            );
        }
    }
    assert!(
        exercised_lower_id,
        "fixture must exercise the smaller invalid declaration"
    );
}

#[test]
fn group_open_policy_has_no_effect_and_supported_member_switches_do_not_manage() {
    use hub_core::room_scoped_control::{RoomScopedJoinPolicy, RoomSpaceJoinPolicySetAction};
    let cast = cast();
    let mut story = Story::new_group(&cast, 819);
    let mut probes = Vec::new();
    for mask in [
        RoomPermissions::GROUP_MEMBER_BASE,
        RoomPermissions::GROUP_MEMBER_DEFAULT,
        RoomPermissions::GROUP_MEMBER_BASE.union(RoomPermissions::EDIT_INFO),
        RoomPermissions::GROUP_MEMBER_DEFAULT.union(RoomPermissions::EDIT_INFO),
    ] {
        story.tick();
        let control = RoomScopedControlAction::space_everyone_permissions_set(
            &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
                version: WireVersion::new(),
                permissions: mask,
                ext: Default::default(),
            },
        )
        .unwrap();
        probes.push((story.space_record(0, &control, vec![]), Class::Effective));
    }
    // Extra bits are refused, and so is a base without STREAM: every member may stream.
    let stream = RoomPermissions::GROUP_MEMBER_DEFAULT.difference(RoomPermissions::STREAM);
    let extra = [4, 6, 7, 8, 9, 10, 11, 13, 15, 63].map(|bit| {
        RoomPermissions::GROUP_MEMBER_DEFAULT.union(RoomPermissions::from_bits(1 << bit))
    });
    for permissions in extra.into_iter().chain([stream]) {
        story.tick();
        let control = RoomScopedControlAction::space_everyone_permissions_set(
            &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
                version: WireVersion::new(),
                permissions,
                ext: Default::default(),
            },
        )
        .unwrap();
        probes.push((story.space_record(0, &control, vec![]), Class::NoEffect));
    }
    let open = RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
        version: WireVersion::new(),
        policy: RoomScopedJoinPolicy::OPEN,
        ext: Default::default(),
    })
    .unwrap();
    probes.push((story.space_record(0, &open, vec![]), Class::NoEffect));
    assert_group_parity(&story, &probes);
}

#[test]
fn group_final_link_and_admin_approval_invites_share_the_50_member_cap() {
    use hub_core::room_scoped_control::{
        RoomJoinLinkCreatedAction, RoomScopedJoinPolicy, RoomSpaceJoinPolicySetAction,
    };
    use hub_core::wire::Ed25519PublicKey;
    for link_path in [true, false] {
        let cast = group_cast();
        let mut story = Story::new_group(&cast, 820);
        let mut last = story.genesis;
        let mut first_member = None;
        for (index, cast_member) in cast.iter().enumerate().take(50).skip(1) {
            let invite = story.invite(0, cast_member.account, vec![last]);
            last = story.accept(index, invite, vec![invite]);
            if index == 1 {
                first_member = Some(last);
            }
        }
        let invite = if link_path {
            let link = RoomScopedControlAction::join_link_created(&RoomJoinLinkCreatedAction {
                version: WireVersion::new(),
                link_key: Ed25519PublicKey::from_bytes([42; 32]),
                expires_at_ms: None,
                max_uses: None,
                requires_approval: false,
                ext: Default::default(),
            })
            .unwrap();
            let link_id = story.space_record(0, &link, vec![last]);
            story.tick();
            let mut action = RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: cast[50].account,
                invite_nonce: story.builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
                ext: Default::default(),
            };
            action.ext.link = Some(link_id);
            let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
            story.space_record(0, &control, vec![link_id])
        } else {
            let admin = story.appoint(0, cast[1].account, first_member.unwrap(), vec![last]);
            let policy =
                RoomScopedControlAction::space_join_policy_set(&RoomSpaceJoinPolicySetAction {
                    version: WireVersion::new(),
                    policy: RoomScopedJoinPolicy::APPROVAL,
                    ext: Default::default(),
                })
                .unwrap();
            let approved = story.space_record(0, &policy, vec![admin]);
            story.invite(1, cast[50].account, vec![approved])
        };
        let join = story.accept(50, invite, vec![invite]);
        let result = assert_group_parity(&story, &[(join, Class::NoEffect)]);
        assert_eq!(
            verdict(&result, join),
            no_effect(ScopedRejectReason::SpaceFull)
        );
    }
}

#[test]
fn group_checkpoint_reconstruction_keeps_identity_slots_description_and_cap() {
    use hub_core::room_scoped_control::{RoomDescription, RoomSpaceUpdatedAction, SpaceKind};
    let cast = group_cast();
    let mut story = Story::new_group(&cast, 821);
    let (text, _) = slot(&mut story, 0, [201; 32], RoomChannelType::TEXT);
    let (voice, _) = slot(&mut story, 0, [202; 32], RoomChannelType::VOICE);
    let description = RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: None,
        description: Some(RoomDescription::new("Friends".into()).unwrap()),
        ext: Default::default(),
    })
    .unwrap();
    let mut last = story.space_record(0, &description, vec![]);
    for (index, cast_member) in cast.iter().enumerate().take(50).skip(1) {
        let invite = story.invite(0, cast_member.account, vec![last]);
        last = story.accept(index, invite, vec![invite]);
    }
    for _ in 0..160 {
        last = story.invite(0, cast[51].account, vec![last]);
    }
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    let digest = full.checkpoint_digest_at(story.space(), &[last]).unwrap();
    let checkpoint = story.space_record(0, &checkpoint_control(&digest, None), vec![last]);
    let invite = story.invite(0, cast[50].account, vec![checkpoint]);
    let refused = story.accept(50, invite, vec![invite]);
    let inputs = story.inputs();
    let complete = evaluate(&inputs);
    assert_eq!(verdict(&complete, checkpoint), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&complete, refused),
        no_effect(ScopedRejectReason::SpaceFull)
    );
    let mut restored = GovernanceEvaluator::new(story.room(), NOW_MS).with_member_cap(10_000);
    restored.seed(
        BTreeMap::new(),
        BTreeMap::from([(checkpoint, digest.clone())]),
    );
    let mut reverse = inputs;
    reverse.reverse();
    restored.insert(reverse);
    let state = restored.state();
    assert_eq!(state.space_kind(), Some(SpaceKind::GROUP));
    assert_eq!(state.group_channels().unwrap().text_nonce, [201; 32]);
    assert_eq!(state.channel_type(text), Some(RoomChannelType::TEXT));
    assert_eq!(state.channel_type(voice), Some(RoomChannelType::VOICE));
    assert_eq!(state.description(), Some("Friends"));
    assert_eq!(restored.checkpoint_digest(checkpoint), Some(&digest));
    assert_eq!(
        verdict(&restored, refused),
        no_effect(ScopedRejectReason::SpaceFull)
    );
    assert_eq!(restored.state().first_difference(&complete.state()), None);
}
