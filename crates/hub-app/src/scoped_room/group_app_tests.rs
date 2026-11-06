use super::*;

#[test]
fn group_app_ordinary_space_call_refresh_does_not_load_governance_or_wake() {
    let owner = TestAccount::create("ordinary-space-group-call-cache");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    governance::reload(&owner.app, space.room_id);
    let before = governance::state_builds(&owner.app);
    assert!(
        owner
            .app
            .scoped_room_runtime
            .group_calls()
            .refresh(&owner.app, space.room_id)
            .is_none()
    );
    assert_eq!(governance::state_builds(&owner.app), before);
    assert!(
        owner
            .app
            .scoped_room_runtime
            .group_calls()
            .take_dirty()
            .is_empty()
    );
}
use crate::{ScopedEndpointHint, ScopedJoinLinkOptions};
use hub_core::room_scope::RoomScopeKind;
use hub_core::room_scoped_control::{
    DecodedRoomScopedControlAction, RoomChannelType, decode_room_scoped_control_action,
};

#[test]
fn group_app_creation_commits_one_usable_founding_transaction() {
    let owner = TestAccount::create("group-owner");
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Friends", 1_000)
        .unwrap();
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_revision(group.room_id)
            .unwrap(),
        1
    );
    let state = governance::committed_state(&owner.app, group.room_id).unwrap();
    assert_eq!(
        state.channel_type(group.text_channel_id),
        Some(RoomChannelType::TEXT)
    );
    assert_eq!(
        state.channel_type(group.voice_channel_id),
        Some(RoomChannelType::VOICE)
    );
    for channel in [group.text_channel_id, group.voice_channel_id] {
        let ops = channel_ops(&owner.app, group.room_id, channel);
        let mut found = ops
            .iter()
            .filter(|op| {
                op.unsigned.id_body.author_device_id == owner.device().device_id()
                    && op.unsigned.id_body.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
            })
            .collect::<Vec<_>>();
        found.sort_by_key(|op| op.unsigned.id_body.author_seq);
        assert!(matches!(
            decode_room_scoped_control_action(found[0]).unwrap(),
            DecodedRoomScopedControlAction::ChannelCreated(_)
        ));
        assert!(matches!(
            decode_room_scoped_control_action(found[1]).unwrap(),
            DecodedRoomScopedControlAction::ChannelAccessGranted(_)
        ));
        assert!(matches!(
            decode_room_scoped_control_action(found[2]).unwrap(),
            DecodedRoomScopedControlAction::ChannelAccessGranted(_)
        ));
        assert!(state.channel_key_epoch(channel).is_some());
    }
    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            group.room_id,
            group.text_channel_id,
            "hello",
            1_030,
        )
        .unwrap();
}

fn copy_group(from: &TestAccount, to: &TestAccount, room: RoomId) {
    let mut operations = Vec::new();
    let mut objects = Vec::new();
    for scope in from.app.store().room_scoped_known_scopes(room).unwrap() {
        operations.extend(authoring::fetch_scope_operations(from.app.store(), scope).unwrap());
    }
    for op in &operations {
        if op.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE {
            let publication =
                hub_core::channel_publication::decode_scoped_channel_publication(op).unwrap();
            let object = hub_core::channel_object::derive_channel_object_commitment_digest(
                &publication.commitment,
            )
            .unwrap();
            if let Some(object) = from.app.store().room_scoped_object(object).unwrap() {
                objects.push(object);
            }
        }
    }
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room, operations, objects)
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    crate::scoped_room::test_support::finish_deferred_index(&to.app, room);
}

#[test]
fn group_app_second_peer_reads_writes_and_joins_fixed_voice_room() {
    let owner = TestAccount::create("group-peer-owner");
    let member = TestAccount::create("group-peer-member");
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Friends", 1_000)
        .unwrap();
    let room = group.room_id;
    for (from, to) in [(&owner, &member), (&member, &owner)] {
        to.app.scoped_rooms().register_account_authority(
            from.app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
    }
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, member.account_id(), 1_010)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room, space_ops(&owner.app, room), Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .unwrap();
    let accepted = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![accepted], Vec::new())
        .unwrap();
    for channel in [group.text_channel_id, group.voice_channel_id] {
        owner
            .app
            .scoped_rooms()
            .refresh_channel_epoch(owner.device(), room, channel, 1_040)
            .unwrap();
    }
    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room,
            group.text_channel_id,
            "owner message",
            1_050,
        )
        .unwrap();
    copy_group(&owner, &member, room);
    let info = member.app.scoped_rooms().group_info(room).unwrap();
    assert!(!info.syncing);
    assert_eq!(info.last_activity_ms, 1_050);
    assert!(info.preview_operation_id.is_some());
    assert!(info.unread_partial);
    let page = member
        .app
        .scoped_rooms()
        .messages(
            member.device(),
            room,
            group.text_channel_id,
            crate::scoped_room::ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    member
        .app
        .scoped_rooms()
        .send_text(
            member.device(),
            room,
            group.text_channel_id,
            "member message",
            1_060,
        )
        .unwrap();
    member
        .app
        .scoped_rooms()
        .join_voice(
            &member
                .unlocked
                .duplicate()
                .unwrap()
                .into_shared_signing_device(),
            room,
            group.voice_channel_id,
        )
        .unwrap();
    assert_eq!(
        member.app.scoped_rooms().local_voice_channel(),
        Some((room, group.voice_channel_id))
    );
    assert!(member.app.scoped_rooms().list_spaces().unwrap().is_empty());
    assert_eq!(member.app.scoped_rooms().list_groups().unwrap().len(), 1);
}

#[test]
fn group_app_member_request_requires_admin_publication_and_has_no_membership_effect() {
    let owner = TestAccount::create("group-approval-owner");
    let member = TestAccount::create("group-approval-member");
    let target = TestAccount::create("group-approval-target");
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Friends", 1_000)
        .unwrap();
    let room = group.room_id;
    for (from, to) in [(&owner, &member), (&member, &owner)] {
        to.app.scoped_rooms().register_account_authority(
            from.app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
    }
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, member.account_id(), 1_010)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room, space_ops(&owner.app, room), Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .unwrap();
    let accepted = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![accepted], Vec::new())
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room,
            hub_core::room_scoped_control::RoomScopedJoinPolicy::APPROVAL,
            1_040,
        )
        .unwrap();
    copy_group(&owner, &member, room);
    let pending = member
        .app
        .scoped_rooms()
        .request_group_invite(member.device(), room, target.account_id(), 1_050)
        .unwrap()
        .invite_operation
        .unsigned
        .operation_id;
    assert!(
        !governance::committed_state(&member.app, room)
            .unwrap()
            .is_member(target.account_id())
    );
    copy_group(&member, &owner, room);
    let requests = owner
        .app
        .scoped_rooms()
        .group_approval_requests(room, 1_060)
        .unwrap();
    assert_eq!(requests.len(), 1);
    assert!(
        member
            .app
            .scoped_rooms()
            .group_approval_requests(room, 1_060)
            .is_err()
    );
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room,
            hub_core::room_scoped_control::RoomScopedJoinPolicy::INVITE_ONLY,
            1_065,
        )
        .unwrap();
    copy_group(&owner, &member, room);
    assert!(
        !member
            .app
            .scoped_rooms()
            .group_info(room)
            .unwrap()
            .requires_approval
    );
    assert!(
        member
            .app
            .scoped_rooms()
            .group_publication_pending(room, pending)
            .unwrap()
    );
    let approved = owner
        .app
        .scoped_rooms()
        .approve_group_invitation(owner.device(), room, pending, 1_070)
        .unwrap();
    assert_ne!(approved.invite_operation.unsigned.operation_id, pending);
    assert!(
        owner
            .app
            .scoped_rooms()
            .group_approval_requests(room, 1_070 + 31 * 24 * 60 * 60 * 1_000)
            .unwrap()
            .is_empty()
    );
    assert!(
        owner
            .app
            .scoped_rooms()
            .group_approval_requests(room, 1_080)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn group_app_creation_failure_leaves_no_admissions_and_genesis_alone_is_syncing() {
    let owner = TestAccount::create("group-atomic-failure");
    let peer = TestAccount::create("group-atomic-bootstrap");
    assert!(
        owner
            .app
            .scoped_rooms()
            .create_group(owner.device(), " Friends", 1_000)
            .is_err()
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_known_rooms()
            .unwrap()
            .is_empty()
    );
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Friends", 1_010)
        .unwrap();
    peer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(group.room_id)
            .unwrap(),
    );
    // A sibling projection sharing the account has membership from the genesis;
    // an unrelated peer can verify it but cannot use any channel yet.
    let genesis = space_ops(&owner.app, group.room_id);
    peer.app
        .scoped_rooms()
        .import_operations(group.room_id, genesis, Vec::new())
        .unwrap();
    let state = governance::committed_state(&peer.app, group.room_id).unwrap();
    assert_eq!(
        state.space_kind(),
        Some(hub_core::room_scoped_control::SpaceKind::GROUP)
    );
    assert!(state.channel_type(group.text_channel_id).is_none());
    assert!(peer.app.scoped_rooms().list_spaces().unwrap().is_empty());
    // A newly admitted member with only governance also gets a syncing row.
    owner.app.scoped_rooms().register_account_authority(
        peer.app
            .scoped_rooms()
            .local_account_authority(group.room_id)
            .unwrap(),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), group.room_id, peer.account_id(), 1_020)
        .unwrap();
    peer.app
        .scoped_rooms()
        .import_operations(
            group.room_id,
            space_ops(&owner.app, group.room_id),
            Vec::new(),
        )
        .unwrap();
    let request = peer
        .app
        .scoped_rooms()
        .request_join(peer.device(), &ticket, 1_030)
        .unwrap();
    peer.app
        .scoped_rooms()
        .accept_join(peer.device(), &ticket, request, 1_040)
        .unwrap();
    assert!(peer.app.scoped_rooms().list_groups().unwrap()[0].syncing);
    assert!(
        peer.app
            .scoped_rooms()
            .join_group_call(
                &peer
                    .unlocked
                    .duplicate()
                    .unwrap()
                    .into_shared_signing_device(),
                group.room_id
            )
            .is_err()
    );
}

#[test]
fn group_app_bare_join_refused_even_with_approval_enabled() {
    let owner = TestAccount::create("group-bare");
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Friends", 1_000)
        .unwrap();
    for (n, policy) in [
        hub_core::room_scoped_control::RoomScopedJoinPolicy::INVITE_ONLY,
        hub_core::room_scoped_control::RoomScopedJoinPolicy::APPROVAL,
    ]
    .into_iter()
    .enumerate()
    {
        owner
            .app
            .scoped_rooms()
            .set_join_policy(owner.device(), group.room_id, policy, 1_010 + n as u64)
            .unwrap();
        assert!(
            owner
                .app
                .scoped_rooms()
                .record_join_request(
                    group.room_id,
                    AccountId::from_bytes([11; 32]),
                    None,
                    None,
                    &super::super::join_request::test_link(),
                    1_020
                )
                .is_err()
        );
    }
}

#[test]
fn group_app_pending_links_keep_local_secret_and_admin_can_approve_or_deny() {
    let owner = TestAccount::create("group-pending-link-owner");
    let member = TestAccount::create("group-pending-link-member");
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Friends", 1_000)
        .unwrap();
    let room = group.room_id;
    for (from, to) in [(&owner, &member), (&member, &owner)] {
        to.app.scoped_rooms().register_account_authority(
            from.app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
    }
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, member.account_id(), 1_010)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room, space_ops(&owner.app, room), Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .unwrap();
    let accepted = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room, vec![accepted], Vec::new())
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room,
            hub_core::room_scoped_control::RoomScopedJoinPolicy::APPROVAL,
            1_040,
        )
        .unwrap();
    copy_group(&owner, &member, room);
    let addr = hub_net::endpoint_addr_from_id(member.identity.iroh_endpoint_id())
        .unwrap()
        .with_ip_addr(std::net::SocketAddr::from((
            std::net::Ipv4Addr::LOCALHOST,
            4_433,
        )));
    let hint = ScopedEndpointHint::from_endpoint_addr(&addr).unwrap();
    let options = ScopedJoinLinkOptions {
        expires_in_ms: Some(100_000),
        max_uses: Some(1),
        requires_approval: false,
    };
    let first = member
        .app
        .scoped_rooms()
        .create_join_link(member.device(), room, options, hint.clone(), 1_050)
        .unwrap();
    let second = member
        .app
        .scoped_rooms()
        .create_join_link(member.device(), room, options, hint.clone(), 1_060)
        .unwrap();
    assert!(
        member
            .app
            .store()
            .own_room_link_key(room, first.link_operation_id())
            .unwrap()
            .is_some()
    );
    copy_group(&member, &owner, room);
    governance::discard_authored(&owner.app, room);
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .group_approval_requests(room, 1_070)
            .unwrap()
            .len(),
        2
    );
    let approved = owner
        .app
        .scoped_rooms()
        .approve_group_link(owner.device(), room, first.link_operation_id(), 1_080)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .deny_group_request(owner.device(), room, second.link_operation_id(), 1_090)
        .unwrap();
    assert!(
        owner
            .app
            .scoped_rooms()
            .group_approval_requests(room, 1_100)
            .unwrap()
            .is_empty()
    );
    copy_group(&owner, &member, room);
    let published = member
        .app
        .scoped_rooms()
        .group_approved_link(
            member.device(),
            room,
            first.link_operation_id(),
            approved,
            hint,
            1_110,
        )
        .unwrap();
    assert_eq!(published.link_operation_id(), approved);
    assert!(
        member
            .app
            .scoped_rooms()
            .join_links(room, 1_110)
            .unwrap()
            .iter()
            .any(|link| link.link_operation_id == approved && link.own)
    );
    let shown = member
        .app
        .scoped_rooms()
        .join_link(
            member.device(),
            room,
            approved,
            ScopedEndpointHint::from_endpoint_addr(&addr).unwrap(),
            1_110,
        )
        .unwrap();
    assert_eq!(shown.link_operation_id(), approved);
    assert!(
        governance::committed_state(&member.app, room)
            .unwrap()
            .join_link_admits(approved, 1_110)
    );
    assert!(
        !governance::committed_state(&member.app, room)
            .unwrap()
            .is_effective(first.link_operation_id())
    );
    let own = member
        .app
        .scoped_rooms()
        .create_join_link(
            member.device(),
            room,
            options,
            ScopedEndpointHint::from_endpoint_addr(&addr).unwrap(),
            1_120,
        )
        .unwrap();
    member
        .app
        .scoped_rooms()
        .revoke_join_link(member.device(), room, own.link_operation_id(), 1_130)
        .unwrap();
    let invite = member
        .app
        .scoped_rooms()
        .request_group_invite(
            member.device(),
            room,
            AccountId::from_bytes([112; 32]),
            1_140,
        )
        .unwrap()
        .invite_operation
        .unsigned
        .operation_id;
    member
        .app
        .scoped_rooms()
        .cancel_invite(member.device(), room, invite, 1_150)
        .unwrap();
    copy_group(&member, &owner, room);
    assert!(
        owner
            .app
            .scoped_rooms()
            .group_approval_requests(room, 1_160)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn group_app_metadata_and_paged_listing_do_not_expose_spaces() {
    let owner = TestAccount::create("group-page-owner");
    owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Community", 1_000)
        .unwrap();
    let first = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "First", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Second", 1_020)
        .unwrap();
    assert_eq!(owner.app.scoped_rooms().list_spaces().unwrap().len(), 1);
    let (page, next) = owner.app.scoped_rooms().list_groups_page(None, 1).unwrap();
    assert_eq!(page.len(), 1);
    assert!(next.is_some());
    let (second, next) = owner.app.scoped_rooms().list_groups_page(next, 1).unwrap();
    assert_eq!(second.len(), 1);
    assert!(next.is_none());
    assert_ne!(page[0].room_id, second[0].room_id);
    owner
        .app
        .scoped_rooms()
        .update_group_info(
            owner.device(),
            first.room_id,
            Some("Renamed"),
            Some("Description"),
            1_030,
        )
        .unwrap();
    let info = owner.app.scoped_rooms().group_info(first.room_id).unwrap();
    assert!(!info.unread_partial);
    assert_eq!(info.name, "Renamed");
    assert_eq!(info.description.as_deref(), Some("Description"));
}

#[test]
fn group_app_commit_refusal_discards_full_prepared_batch_and_keys_then_restart_is_usable() {
    let owner = TestAccount::create("group-commit-refusal");
    let staged = std::cell::RefCell::new(None);
    let result = owner.app.scoped_rooms().create_group_with_commit(
        owner.device(),
        "Friends",
        1_000,
        |room, batch, _| {
            let state = governance::state(&owner.app, room).unwrap();
            let epochs = state
                .channels()
                .map(|(channel, _)| state.channel_key_epoch(channel).unwrap().epoch_id)
                .collect::<Vec<_>>();
            assert_eq!(epochs.len(), 2);
            assert!(batch.len() > 7);
            staged.replace(Some((room, epochs)));
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::InvalidPayload,
            ))
        },
    );
    assert!(result.is_err());
    let (room, epochs) = staged.into_inner().unwrap();
    assert_eq!(owner.app.store().room_scoped_revision(room).unwrap(), 0);
    assert!(
        owner
            .app
            .store()
            .room_scoped_known_rooms()
            .unwrap()
            .is_empty()
    );
    assert!(
        governance::state(&owner.app, room)
            .unwrap()
            .genesis_operation_id()
            .is_none()
    );
    for epoch in epochs {
        assert!(
            owner
                .app
                .scoped_room_runtime
                .cached_channel_epoch_key(epoch)
                .is_none()
        );
    }
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Friends", 1_010)
        .unwrap();
    let owner = owner.restart(1_020);
    assert!(
        !owner
            .app
            .scoped_rooms()
            .group_info(group.room_id)
            .unwrap()
            .syncing
    );
    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            group.room_id,
            group.text_channel_id,
            "after reopening",
            1_030,
        )
        .unwrap();
}

#[tokio::test]
async fn p8_group_call_errors_preserve_causes_and_conflicts_preserve_the_current_call() {
    let owner = TestAccount::create("p8-group-calls-owner");
    let peer = TestAccount::create("p8-group-calls-peer");
    let rooms = owner.app.scoped_rooms();
    let device = owner
        .unlocked
        .duplicate()
        .unwrap()
        .into_shared_signing_device();
    let space = rooms.create_space(owner.device(), "Space", 1_000).unwrap();
    assert!(matches!(
        rooms.group_call(space.room_id),
        Err(ScopedRoomError::NotGroup { .. })
    ));
    let first = rooms.create_group(owner.device(), "First", 1_100).unwrap();
    let second = rooms.create_group(owner.device(), "Second", 1_200).unwrap();
    peer.app
        .scoped_rooms()
        .register_account_authority(rooms.local_account_authority(first.room_id).unwrap());
    peer.app
        .scoped_rooms()
        .import_operations(
            first.room_id,
            space_ops(&owner.app, first.room_id),
            Vec::new(),
        )
        .unwrap();
    assert!(matches!(
        peer.app.scoped_rooms().group_call(first.room_id),
        Err(ScopedRoomError::NotSpaceMember { .. })
    ));
    assert!(
        !peer
            .app
            .scoped_room_runtime
            .group_calls()
            .active(first.room_id)
    );
    rooms.join_group_call(&device, first.room_id).unwrap();
    assert!(rooms.group_call(first.room_id).unwrap().local_joined);
    assert!(matches!(
        rooms.join_group_call(&device, second.room_id),
        Err(ScopedRoomError::AlreadyInCall)
    ));
    assert_eq!(
        rooms.local_voice_channel(),
        Some((first.room_id, first.voice_channel_id))
    );
    rooms.join_group_call(&device, first.room_id).unwrap();
    rooms.leave_voice().unwrap();
    rooms.join_group_call(&device, second.room_id).unwrap();
    assert_eq!(
        rooms.local_voice_channel(),
        Some((second.room_id, second.voice_channel_id))
    );
    rooms
        .archive_space(owner.device(), second.room_id, 1_300)
        .unwrap();
    assert!(matches!(
        rooms.group_call(second.room_id),
        Err(ScopedRoomError::SpaceArchived { .. })
    ));
    assert!(
        !owner
            .app
            .scoped_room_runtime
            .group_calls()
            .active(second.room_id)
    );
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .group_calls()
            .next_due(second.room_id),
        None
    );
    rooms.leave_voice().unwrap();
}

#[test]
fn group_app_unnamed_group_previews_three_other_members_in_a_stable_order() {
    let owner = TestAccount::create("group-preview-owner");
    let members: Vec<_> = (0..4)
        .map(|n| TestAccount::create(&format!("group-preview-member-{n}")))
        .collect();
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "", 1_000)
        .unwrap();
    let room = group.room_id;
    let everyone: Vec<&TestAccount> = std::iter::once(&owner).chain(&members).collect();
    for from in &everyone {
        let authority = from
            .app
            .scoped_rooms()
            .local_account_authority(room)
            .unwrap();
        for to in &everyone {
            to.app
                .scoped_rooms()
                .register_account_authority(Arc::clone(&authority));
        }
    }
    for (n, member) in members.iter().enumerate() {
        let now = 1_010 + 10 * n as u64;
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(owner.device(), room, member.account_id(), now)
            .unwrap();
        member
            .app
            .scoped_rooms()
            .import_operations(room, space_ops(&owner.app, room), Vec::new())
            .unwrap();
        let request = member
            .app
            .scoped_rooms()
            .request_join(member.device(), &ticket, now + 1)
            .unwrap();
        let accepted = member
            .app
            .scoped_rooms()
            .accept_join(member.device(), &ticket, request, now + 2)
            .unwrap();
        owner
            .app
            .scoped_rooms()
            .import_operations(room, vec![accepted], Vec::new())
            .unwrap();
    }
    let info = owner.app.scoped_rooms().group_info(room).unwrap();
    assert_eq!(info.name, "");
    assert_eq!(info.member_count, 5);
    let mut others: Vec<_> = members.iter().map(TestAccount::account_id).collect();
    others.sort();
    let preview: Vec<_> = info
        .preview_members
        .iter()
        .map(|member| member.account_id)
        .collect();
    assert_eq!(
        preview,
        others[..crate::scoped_room::groups::GROUP_PREVIEW_MEMBERS]
    );
    let again = owner.app.scoped_rooms().group_info(room).unwrap();
    assert_eq!(again.preview_members, info.preview_members);
    // A member never previews itself.
    let reader = &members[0];
    reader
        .app
        .scoped_rooms()
        .import_operations(room, space_ops(&owner.app, room), Vec::new())
        .unwrap();
    let theirs = reader.app.scoped_rooms().group_info(room).unwrap();
    assert_eq!(
        theirs.preview_members.len(),
        crate::scoped_room::groups::GROUP_PREVIEW_MEMBERS
    );
    assert!(
        theirs
            .preview_members
            .iter()
            .all(|member| member.account_id != reader.account_id())
    );
    // Renaming to a name and back to none is allowed; the stored name is the one given.
    for (name, now) in [("Tokyo", 1_100), ("", 1_110)] {
        owner
            .app
            .scoped_rooms()
            .update_group_info(owner.device(), room, Some(name), None, now)
            .unwrap();
        assert_eq!(
            owner.app.scoped_rooms().group_info(room).unwrap().name,
            name
        );
    }
}
