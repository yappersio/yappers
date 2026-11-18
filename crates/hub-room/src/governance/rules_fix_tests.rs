//! Regressions of the r2 backbone review of the rules memo and the state
//! tracker: graph-shape epochs, named no-effect versions, fork maxima, the
//! incarnation test, removal takes, stubbed clocks and role-channel refreshes.

use super::*;

use hub_core::room_scoped_control::RoomSpaceEveryonePermissionsSetAction;

/// Item 1: remove, compact and add a record that waits at the gate restore the
/// same node and id counts under another numbering. The memo entries of the
/// first shape must not answer for the second.
#[test]
fn memo_entries_drop_after_remove_compact_and_a_waiting_readd() {
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 7211, member_bits());
    history.join(2);
    history.channel();
    let role = history.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("memo epoch".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for round in 0..3 {
        history.control(
            0,
            None,
            RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                version: WireVersion::new(),
                role_id: role,
                name: RoomChannelName::new(format!("memo epoch {round}")).unwrap(),
                permissions: if round % 2 == 0 {
                    RoomPermissions::VIEW_CHANNEL
                } else {
                    RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE)
                },
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let inputs = history.inputs();
    let mut evaluator = evaluate(&inputs);
    let baseline = evaluator
        .current_state()
        .role(role)
        .expect("the role stands")
        .permissions;
    assert!(
        evaluator.rule_memo_entries() > 0,
        "the role and Everyone snapshots are memoised"
    );
    let records = evaluator.len();
    let removable = inputs
        .iter()
        .find(|input| {
            matches!(
                decode_room_scoped_control_action(&input.operation),
                Ok(Action::ChannelAccessGranted(_))
            )
        })
        .expect("the channel's Everyone grant");
    let removable_id = removable.operation.unsigned.operation_id;
    let mut forks = Vec::new();
    for offset in 1..=records as u64 {
        let mut operation = (*removable.operation).clone();
        operation.unsigned.id_body.created_at_ms = operation
            .unsigned
            .id_body
            .created_at_ms
            .saturating_add(offset);
        operation.unsigned.operation_id =
            derive_room_scoped_operation_id(&operation.unsigned.id_body).unwrap();
        let fork = GovernanceInput {
            operation: Arc::new(operation),
            header: removable.header.clone(),
        };
        let report = evaluator.insert(vec![fork.clone()]);
        assert!(report.refused.is_empty(), "fork refused: {report:?}");
        forks.push(fork.operation.unsigned.operation_id);
    }
    forks.push(removable_id);
    let removed = evaluator.remove(&forks);
    assert_eq!(
        removed.removed.len(),
        forks.len(),
        "every fork and the grant"
    );
    assert_eq!(
        evaluator.len(),
        records - 1,
        "the removal compacted the graph"
    );
    // A record naming a missing parent is stored but waits at the gate: its
    // slot and id count restore the counts the memo was built under.
    let missing = RoomOperationId::from_bytes([0x9a; 32]);
    let waiting = history.story.invite(0, THIRD, vec![missing]);
    let waiting = history
        .story
        .inputs()
        .into_iter()
        .find(|input| input.operation.unsigned.operation_id == waiting)
        .expect("the waiting invite's derived header");
    let report = evaluator.insert(vec![waiting]);
    assert!(report.refused.is_empty(), "{report:?}");
    assert_eq!(evaluator.len(), records, "the same id count as before");
    assert_eq!(
        evaluator.rule_memo_entries(),
        0,
        "the shape counter dropped every entry"
    );
    assert_eq!(
        evaluator
            .current_state()
            .role(role)
            .expect("the role stands")
            .permissions,
        baseline,
        "the renumbered graph answers the same role"
    );
}

/// Item 2: a reader names an effective version and a no-effect one that
/// superseded the loss between them. The no-effect name still proves the
/// loss seen, so the chain suffix must fall back to the pairwise branch.
#[test]
fn a_named_no_effect_version_keeps_its_superseded_loss_seen() {
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 7213, member_bits());
    history.join(2);
    let allowed = history.everyone(member_bits());
    let loss = history.everyone(member_bits().difference(RoomPermissions::INVITE));
    let no_effect = history.control(
        2,
        None,
        RoomScopedControlAction::space_everyone_permissions_set(
            &RoomSpaceEveryonePermissionsSetAction {
                version: WireVersion::new(),
                permissions: member_bits(),
                ext: Default::default(),
            },
        )
        .unwrap(),
    );
    assert_eq!(
        history.evaluator.verdict(loss),
        Some(&GovernanceVerdict::Effective)
    );
    assert!(
        !history
            .evaluator
            .verdict(no_effect)
            .is_some_and(GovernanceVerdict::is_effective),
        "the member's Everyone set has no effect"
    );
    history.names = Some(Box::new(move |names: Vec<RoomOperationId>| {
        let mut names: Vec<RoomOperationId> = names.into_iter().filter(|id| *id != loss).collect();
        names.push(allowed);
        names.push(no_effect);
        names
    }));
    history.parents = Some(vec![loss]);
    let invite = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: THIRD,
        invite_nonce: history.story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(history.story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    let reader = history.control(
        3,
        None,
        RoomScopedControlAction::target_invite_created(&invite).unwrap(),
    );
    assert_eq!(
        history.evaluator.verdict(reader),
        Some(&GovernanceVerdict::Effective),
        "the pairwise branch keeps the bit its named versions gave"
    );
}
/// Item 3: d dominates v, e dominates d, but e and v are concurrent, so the
/// one-pass maxima drops v only under some arrival orders. Every permutation
/// must equal the pairwise answer.
#[test]
fn maxima_equal_the_pairwise_answer_in_every_arrival_order() {
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 7214, member_bits());
    let role = history.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("fork maxima".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    for round in 0..4 {
        history.control(
            0,
            None,
            RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
                version: WireVersion::new(),
                role_id: role,
                name: RoomChannelName::new(format!("fork maxima a{round}")).unwrap(),
                permissions: if round % 2 == 0 {
                    RoomPermissions::VIEW_CHANNEL
                } else {
                    RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE)
                },
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let v = history.control(
        0,
        None,
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new("fork maxima v".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let d7 = history.control(
        1,
        None,
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new("fork maxima d7".into()).unwrap(),
            permissions: RoomPermissions::SEND_MESSAGE,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let d = history.control(
        1,
        None,
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new("fork maxima d".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let e = history.control(
        1,
        None,
        RoomScopedControlAction::role_updated(&RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new("fork maxima e".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let mut inputs = history.inputs();
    // e supersedes nothing and has seen nothing of v: own dot only.
    let e_input = inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == e)
        .expect("e");
    let own = chain_ref_of(&e_input.operation);
    let write = &e_input.header.writes.as_slice()[0];
    let clock: Vec<_> = write
        .clock
        .entries
        .as_slice()
        .iter()
        .copied()
        .filter(|(chain, _)| *chain == own)
        .collect();
    e_input.header.writes = BoundedVec::new(vec![SubjectWrite {
        subject: write.subject,
        supersedes: BoundedVec::new(Vec::new()).unwrap(),
        clock: SubjectClock {
            entries: BoundedVec::new(clock).unwrap(),
            truncated: false,
        },
    }])
    .unwrap();
    let setup: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| ![v, d7, d, e].contains(&input.operation.unsigned.operation_id))
        .cloned()
        .collect();
    let variants: Vec<GovernanceInput> = [v, d7, d, e]
        .iter()
        .map(|id| {
            inputs
                .iter()
                .find(|input| input.operation.unsigned.operation_id == *id)
                .unwrap()
                .clone()
        })
        .collect();
    let mut orders = 0;
    for first in 0..4 {
        for second in 0..4 {
            for third in 0..4 {
                for fourth in 0..4 {
                    if [first, second, third, fourth]
                        .iter()
                        .collect::<BTreeSet<_>>()
                        .len()
                        != 4
                    {
                        continue;
                    }
                    orders += 1;
                    let mut ordered = setup.clone();
                    for index in [first, second, third, fourth] {
                        ordered.push(variants[index].clone());
                    }
                    let evaluator = evaluate(&ordered);
                    let (got, expected) = evaluator.role_maxima_for_test(role);
                    assert_eq!(
                        got, expected,
                        "arrival order {first}{second}{third}{fourth}"
                    );
                }
            }
        }
    }
    assert_eq!(orders, 24);
}

/// Item 4: a channel lane of an old incarnation does not need the record of a
/// loss that takes only the new one. The state and the fold agree.
#[test]
fn unrecorded_losses_ignore_an_old_incarnation_lane() {
    let cast = cast();
    let mut story = Story::new(&cast, 7215, member_bits());
    let genesis = story.genesis;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    let first = story.accept(2, invite, vec![invite]);
    let (channel, creation) = story.create_channel(0);
    story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: first,
        },
        vec![creation],
    );
    let role = story.define_role(0, RoomPermissions::VIEW_CHANNEL, vec![first]);
    let left = story.deny(
        2,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(first),
        vec![first],
    );
    let invite_again = story.invite(0, MEMBER, vec![left]);
    let rejoin = story.accept(3, invite_again, vec![invite_again]);
    let assignment = story.assign(0, role, MEMBER, rejoin, vec![rejoin]);
    let revocation = story.delete_role(0, role, vec![assignment]);
    let inputs = story.inputs();
    let mut evaluator = evaluate(&inputs);
    let state = evaluator.current_state();
    let folded = reduce_scoped_space(story.room(), story.history()).unwrap();
    assert_eq!(
        state.loss_incarnations(revocation, MEMBER),
        BTreeSet::from([rejoin]),
        "the revocation takes only the new incarnation"
    );
    let old_lane = BTreeSet::from([(MEMBER, first)]);
    assert_eq!(
        state.unrecorded_losses_among(channel, &old_lane),
        folded.unrecorded_losses_among(channel, &old_lane),
        "an old incarnation's lane needs no cutoff"
    );
    assert!(
        !state
            .unrecorded_losses_among(channel, &old_lane)
            .contains(&(revocation, MEMBER))
    );
    let new_lane = BTreeSet::from([(MEMBER, rejoin)]);
    assert_eq!(
        state.unrecorded_losses_among(channel, &new_lane),
        folded.unrecorded_losses_among(channel, &new_lane),
        "the new incarnation's lane does"
    );
    assert!(
        state
            .unrecorded_losses_among(channel, &new_lane)
            .contains(&(revocation, MEMBER))
    );
}

/// Item 5: a removal stands as a take of its assignment's incarnation, and
/// the takes oracle now includes removals too (it skipped them before).
#[test]
fn removal_takes_are_checked_against_the_oracle() {
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 7216, member_bits());
    let membership = history.join(2);
    let role = history.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("removal takes".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let assignment = history.control(
        0,
        None,
        RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id: role,
            subject_account_id: MEMBER,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let removal = history.control(
        0,
        None,
        RoomScopedControlAction::role_unassigned(&RoomRoleUnassignedAction {
            version: WireVersion::new(),
            assignment_operation_id: assignment,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let state = history.evaluator.current_state();
    assert!(
        state
            .loss_incarnations(removal, MEMBER)
            .contains(&membership),
        "the removal takes the assignment's incarnation"
    );
    assert!(
        state.loss_subjects(removal).contains(&MEMBER),
        "the removal reaches the assignment's account"
    );
}

/// Item 6: a supersedes id standing in a stub is a clock this record's chain
/// check never saw, so the versions are not a chain.
#[test]
fn a_stubbed_supersedes_id_disables_the_chain_fast_path() {
    let cast = cast();
    let mut story = Story::new(&cast, 7217, member_bits());
    let role = story.define_role(0, RoomPermissions::VIEW_CHANNEL, vec![]);
    story.update_role(0, role, RoomPermissions::SEND_MESSAGE, vec![role]);
    let last = story.update_role(
        0,
        role,
        RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE),
        vec![],
    );
    let mut evaluator = evaluate(&story.inputs());
    assert_eq!(
        evaluator.verdict(last),
        Some(&GovernanceVerdict::Effective),
        "the last update"
    );
    assert!(
        evaluator.role_is_chain_for_test(role),
        "a chain of present versions"
    );
    assert!(
        evaluator.replace_with_stub_for_test(role),
        "the definition becomes a stub"
    );
    assert!(
        !evaluator.role_is_chain_for_test(role),
        "the stub's supersedes id is unchecked"
    );
}

/// Item 7: when a role starts reaching channels, every holder's part runs
/// again and its removal takes appear.
#[test]
fn a_role_that_starts_reaching_channels_refreshes_its_holders() {
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 7218, member_bits());
    let membership = history.join(2);
    let role = history.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("channel reach".into()).unwrap(),
            permissions: RoomPermissions::INVITE,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let assignment = history.control(
        0,
        None,
        RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id: role,
            subject_account_id: MEMBER,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let removal = history.control(
        0,
        None,
        RoomScopedControlAction::role_unassigned(&RoomRoleUnassignedAction {
            version: WireVersion::new(),
            assignment_operation_id: assignment,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let channel = history.channel();
    assert!(
        !history
            .evaluator
            .current_state()
            .loss_incarnations(removal, MEMBER)
            .contains(&membership),
        "a role reaching no channel keeps no removal take"
    );
    history.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            grantee: RoomChannelAccessGrantee::Role { role_id: role },
            mode: RoomChannelAccessMode::READ_WRITE,
            history: RoomHistoryEntitlement::ALL_RETAINED,
            ext: Default::default(),
        })
        .unwrap(),
    );
    assert!(
        history
            .evaluator
            .current_state()
            .loss_incarnations(removal, MEMBER)
            .contains(&membership),
        "an access grant naming the role makes the removal reach channels"
    );
}

/// Item 2: a stub decides whether a history is a chain, so seeding one bumps
/// the graph shape and drops every memo entry derived before it arrived.
#[test]
fn seeding_a_stub_drops_the_rules_memo() {
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 7220, member_bits());
    let role = history.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("stub epoch".into()).unwrap(),
            permissions: RoomPermissions::VIEW_CHANNEL,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let _ = history
        .evaluator
        .current_state()
        .role(role)
        .expect("the role stands");
    assert!(
        history.evaluator.rule_memo_entries() > 0,
        "the role snapshot is memoised"
    );
    let id = history
        .story
        .history()
        .last()
        .expect("the last record")
        .unsigned
        .operation_id;
    let stub = history.evaluator.stub(id).expect("a present record's stub");
    let unknown = RoomOperationId::from_bytes([7; 32]);
    history
        .evaluator
        .seed_stubs(BTreeMap::from([(unknown, stub)]));
    assert_eq!(
        history.evaluator.rule_memo_entries(),
        0,
        "the stub's arrival dropped every entry"
    );
}

/// Item 1: the as-of-layer one-chain path reads the version before the judged
/// one and keeps every later version's dropped bits; the test-only oracle
/// compares it with the pairwise answer on every read. Position 0 and a middle
/// version take the path; a second writer's version is not one chain and must
/// fall back.
#[test]
fn as_of_layer_chain_path_matches_the_pairwise_oracle_and_stops_at_a_second_writer() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 7219, member_bits());
    history.join(2);
    let channel = history.channel();
    let first = history.override_(
        0,
        channel,
        Target::Everyone,
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::ADD_REACTIONS,
    );
    let middle = history.override_(
        0,
        channel,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::NONE,
    );
    let last = history.override_(
        0,
        channel,
        Target::Everyone,
        RoomPermissions::PIN_MESSAGES,
        RoomPermissions::STREAM,
    );
    assert!(
        [first, middle, last]
            .iter()
            .all(|id| history.evaluator.verdict(*id) == Some(&GovernanceVerdict::Effective)),
        "the owner's three versions stand"
    );

    let hits = history.evaluator.as_of_layer_chain_hits_for_test();
    assert_eq!(
        history
            .evaluator
            .as_of_layer_for_test(first, channel, Target::Everyone),
        (RoomPermissions::ATTACH_FILES, RoomPermissions::NONE),
        "position 0 keeps the allow bits every later version dropped"
    );
    assert_eq!(
        history.evaluator.as_of_layer_chain_hits_for_test(),
        hits + 1,
        "position 0 takes the chain path"
    );

    let hits = history.evaluator.as_of_layer_chain_hits_for_test();
    assert_eq!(
        history
            .evaluator
            .as_of_layer_for_test(middle, channel, Target::Everyone),
        (
            RoomPermissions::ATTACH_FILES,
            RoomPermissions::ADD_REACTIONS
        ),
        "the middle version reads the first and keeps the last's dropped deny"
    );
    assert_eq!(
        history.evaluator.as_of_layer_chain_hits_for_test(),
        hits + 1,
        "the middle version takes the chain path"
    );

    let other = history.override_(
        1,
        channel,
        Target::Everyone,
        RoomPermissions::STREAM,
        RoomPermissions::NONE,
    );
    assert_eq!(
        history.evaluator.verdict(other),
        Some(&GovernanceVerdict::Effective),
        "the owner's second device writes another version"
    );
    let hits = history.evaluator.as_of_layer_chain_hits_for_test();
    assert_eq!(
        history
            .evaluator
            .as_of_layer_for_test(other, channel, Target::Everyone),
        (RoomPermissions::PIN_MESSAGES, RoomPermissions::STREAM),
        "the second writer's layer is the pairwise answer"
    );
    assert_eq!(
        history.evaluator.as_of_layer_chain_hits_for_test(),
        hits,
        "a second writer's version is not one chain"
    );
    assert!(
        history
            .evaluator
            .as_of_layer_for_test(middle, channel, Target::Everyone)
            .0
            .contains(RoomPermissions::ATTACH_FILES),
        "the first writer's middle version still reads its past"
    );
    assert_eq!(
        history.evaluator.as_of_layer_chain_hits_for_test(),
        hits,
        "another writer's version disables the path for every version"
    );
}

/// The acceptance's context is read from the decoded records already in the
/// graph, and a pair that does not bind is refused by both it and the
/// decoding oracle.
#[test]
fn acceptance_context_reads_the_decoded_records() {
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 7221, member_bits());
    let first = history.join(2);
    let second = history.join(3);
    let inputs = history.inputs();
    let evaluator = evaluate(&inputs);
    let invite_of = |acceptance| {
        let input = inputs
            .iter()
            .find(|input| input.operation.unsigned.operation_id == acceptance)
            .expect("the acceptance input");
        match decode_room_scoped_control_action(&input.operation).expect("decodes") {
            Action::TargetInviteAccepted(acceptance) => acceptance.invite_operation_id,
            action => panic!("not an acceptance: {action:?}"),
        }
    };
    let first_invite = invite_of(first);
    let second_invite = invite_of(second);
    assert!(
        evaluator.acceptance_context_for_test(first, first_invite),
        "the first acceptance binds to its invite"
    );
    assert!(
        evaluator.acceptance_context_for_test(second, second_invite),
        "the second acceptance binds to its invite"
    );
    assert!(
        !evaluator.acceptance_context_for_test(first, second_invite),
        "another invite's target does not bind"
    );
    assert!(
        !evaluator.acceptance_context_for_test(second, first_invite),
        "the pairing is checked from both sides"
    );
}
