//! In-process tests for ADR 0055 plan slice S25b1 (approval joins, local
//! half): setting a Space's join policy, the device-local pending-request
//! book, and the owner/invite-holder's approve/deny actions over it. No
//! network session is started anywhere in this file -- exactly
//! `projection_tests.rs`'s own posture, whose `TestAccount`/
//! `setup_space_membership` helpers this file copies rather than shares,
//! per that module's own doc comment about sibling test modules keeping
//! their own copies. A requester account id never needs to actually connect
//! here: a second `TestAccount`'s id (or, where no real account is needed at
//! all, a bare synthetic [`AccountId`]) is enough, since
//! `ScopedRoomUseCases::record_join_request` only ever reads local Space
//! state, never the network.

use std::sync::Arc;

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedJoinPolicy, decode_room_scoped_control_action,
    },
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, StateInvalidationScope, UnlockedLocalDevice};

use super::{
    ScopedJoinLinkOptions, ScopedJoinRequestError, ScopedJoinRequestRecorded, ScopedRoomError,
    authoring,
};

/// When the tests read the request book: after every request they record,
/// before any invite they mint expires.
const LISTED_AT_MS: u64 = 20_000;

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Copied from `projection_tests.rs`'s own `TestAccount`.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
}

impl TestAccount {
    fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        Self {
            _dir: dir,
            app,
            identity,
            unlocked,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// Creates a Space as `owner` and admits `member` as a full member through
/// the real S6/S11b2 invite-and-accept sequence, entirely in-process (no
/// network). Copied and trimmed from `projection_tests.rs`'s own
/// `setup_space_membership`. Consumes `base_ms .. base_ms + 30`; callers
/// pick their own `now_ms` values above that.
fn setup_space_membership(
    owner: &TestAccount,
    member: &TestAccount,
    base_ms: u64,
) -> (RoomId, RoomOperationId) {
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap();
    let room_id = space.room_id;

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, base_ms + 10)
        .unwrap();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
                .unwrap(),
            Vec::new(),
        )
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "space import rejected: {report:?}"
    );

    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 20)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 30)
        .unwrap();

    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    (room_id, accept_op.unsigned.operation_id)
}

#[test]
fn fresh_space_reads_invite_only_then_owner_opens_it_through_approval_to_open() {
    let owner = TestAccount::create("s25b1-owner-1");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    assert_eq!(
        owner.app.scoped_rooms().join_policy(room_id).unwrap(),
        RoomScopedJoinPolicy::INVITE_ONLY
    );

    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            1_010,
        )
        .unwrap();
    assert_eq!(
        owner.app.scoped_rooms().join_policy(room_id).unwrap(),
        RoomScopedJoinPolicy::APPROVAL
    );

    owner
        .app
        .scoped_rooms()
        .set_join_policy(owner.device(), room_id, RoomScopedJoinPolicy::OPEN, 1_020)
        .unwrap();
    assert_eq!(
        owner.app.scoped_rooms().join_policy(room_id).unwrap(),
        RoomScopedJoinPolicy::OPEN
    );
}

#[test]
fn member_without_manage_space_cannot_set_join_policy() {
    let owner = TestAccount::create("s25b1-owner-2");
    let member = TestAccount::create("s25b1-member-2");
    let (room_id, _accept_operation_id) = setup_space_membership(&owner, &member, 2_000);

    let result = member.app.scoped_rooms().set_join_policy(
        member.device(),
        room_id,
        RoomScopedJoinPolicy::APPROVAL,
        2_100,
    );
    assert!(matches!(
        result,
        Err(ScopedJoinRequestError::Room(ScopedRoomError::Rejected(
            ScopedRejectReason::SpaceJoinPolicyPermissionDenied
        )))
    ));
}

#[test]
fn record_join_request_is_refused_under_invite_only() {
    let owner = TestAccount::create("s25b1-owner-3");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 3_000)
        .unwrap();
    let room_id = space.room_id;
    let requester_account_id = AccountId::from_bytes([0x30; 32]);

    let result = owner.app.scoped_rooms().record_join_request(
        room_id,
        requester_account_id,
        None,
        None,
        &super::join_request::test_link(),
        3_010,
    );
    assert!(matches!(
        result,
        Err(ScopedJoinRequestError::PolicyDoesNotAcceptRequests { room_id: refused })
            if refused == room_id
    ));
}

#[test]
fn record_join_request_stores_under_approval_and_a_repeat_refreshes_one_row() {
    let owner = TestAccount::create("s25b1-owner-4");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 4_000)
        .unwrap();
    let room_id = space.room_id;
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            4_010,
        )
        .unwrap();
    let requester_account_id = AccountId::from_bytes([0x40; 32]);

    let first = owner
        .app
        .scoped_rooms()
        .record_join_request(
            room_id,
            requester_account_id,
            Some("Ada"),
            None,
            &super::join_request::test_link(),
            4_020,
        )
        .unwrap();
    assert_eq!(first, ScopedJoinRequestRecorded::Stored);
    let second = owner
        .app
        .scoped_rooms()
        .record_join_request(
            room_id,
            requester_account_id,
            Some("Ada Lovelace"),
            None,
            &super::join_request::test_link(),
            4_030,
        )
        .unwrap();
    assert_eq!(second, ScopedJoinRequestRecorded::Stored);

    let pending = owner
        .app
        .scoped_rooms()
        .pending_join_requests(room_id, LISTED_AT_MS)
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].requester_account_id, requester_account_id);
    assert_eq!(pending[0].display_name.as_deref(), Some("Ada Lovelace"));
    assert_eq!(pending[0].requested_at_ms, 4_030);
}

/// A stored request, new or refreshed, wakes the Space scope of the device
/// that stored it, so an approval list already open there reads the book
/// again instead of staying empty.
#[test]
fn record_join_request_publishes_a_space_invalidation_on_store_and_refresh() {
    let owner = TestAccount::create("s25b1-owner-11");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 11_000)
        .unwrap();
    let room_id = space.room_id;
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            11_010,
        )
        .unwrap();
    let requester_account_id = AccountId::from_bytes([0xB0; 32]);
    let mut invalidations = owner.app.subscribe_state_invalidations();

    for (display_name, now_ms) in [("Ada", 11_020), ("Ada Lovelace", 11_030)] {
        let recorded = owner
            .app
            .scoped_rooms()
            .record_join_request(
                room_id,
                requester_account_id,
                Some(display_name),
                None,
                &super::join_request::test_link(),
                now_ms,
            )
            .unwrap();
        assert_eq!(recorded, ScopedJoinRequestRecorded::Stored);
        let published = invalidations
            .try_recv()
            .expect("the stored request's invalidation");
        assert_eq!(published.account_id, owner.account_id());
        // #36: the Space list badges the Spaces with requests waiting.
        assert_eq!(
            published.scopes.as_ref(),
            &[
                StateInvalidationScope::SpaceList,
                StateInvalidationScope::Space { room_id }
            ]
        );
    }
}

#[test]
fn record_join_request_under_open_approves_now_and_stores_nothing() {
    let owner = TestAccount::create("s25b1-owner-5");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 5_000)
        .unwrap();
    let room_id = space.room_id;
    owner
        .app
        .scoped_rooms()
        .set_join_policy(owner.device(), room_id, RoomScopedJoinPolicy::OPEN, 5_010)
        .unwrap();
    let requester_account_id = AccountId::from_bytes([0x50; 32]);

    let outcome = owner
        .app
        .scoped_rooms()
        .record_join_request(
            room_id,
            requester_account_id,
            None,
            None,
            &super::join_request::test_link(),
            5_020,
        )
        .unwrap();
    assert_eq!(outcome, ScopedJoinRequestRecorded::ApproveNow);
    assert!(
        owner
            .app
            .scoped_rooms()
            .pending_join_requests(room_id, LISTED_AT_MS)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn record_join_request_refuses_an_existing_member() {
    let owner = TestAccount::create("s25b1-owner-6");
    let member = TestAccount::create("s25b1-member-6");
    let (room_id, _accept_operation_id) = setup_space_membership(&owner, &member, 6_000);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            6_100,
        )
        .unwrap();

    let member_account_id = member.account_id();
    let result = owner.app.scoped_rooms().record_join_request(
        room_id,
        member_account_id,
        None,
        None,
        &super::join_request::test_link(),
        6_110,
    );
    assert!(matches!(
        result,
        Err(ScopedJoinRequestError::AlreadyMember { room_id: refused, account_id })
            if refused == room_id && account_id == member_account_id
    ));
}

#[test]
fn owner_lists_pending_requests_and_member_without_invite_is_refused() {
    let owner = TestAccount::create("s25b1-owner-7");
    let member = TestAccount::create("s25b1-member-7");
    let (room_id, _accept_operation_id) = setup_space_membership(&owner, &member, 7_000);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            7_100,
        )
        .unwrap();
    let requester_account_id = AccountId::from_bytes([0x70; 32]);
    owner
        .app
        .scoped_rooms()
        .record_join_request(
            room_id,
            requester_account_id,
            Some("Grace"),
            None,
            &super::join_request::test_link(),
            7_110,
        )
        .unwrap();

    let pending = owner
        .app
        .scoped_rooms()
        .pending_join_requests(room_id, LISTED_AT_MS)
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].requester_account_id, requester_account_id);
    assert_eq!(pending[0].display_name.as_deref(), Some("Grace"));
    assert_eq!(pending[0].requested_at_ms, 7_110);

    let member_account_id = member.account_id();
    let result = member
        .app
        .scoped_rooms()
        .pending_join_requests(room_id, LISTED_AT_MS);
    assert!(matches!(
        result,
        Err(ScopedJoinRequestError::InvitePermissionDenied { room_id: refused, account_id })
            if refused == room_id && account_id == member_account_id
    ));
}

#[test]
fn approving_creates_targeted_invite_for_requester_and_removes_the_request() {
    let owner = TestAccount::create("s25b1-owner-8");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 8_000)
        .unwrap();
    let room_id = space.room_id;
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            8_010,
        )
        .unwrap();
    let requester_account_id = AccountId::from_bytes([0x80; 32]);
    owner
        .app
        .scoped_rooms()
        .record_join_request(
            room_id,
            requester_account_id,
            None,
            None,
            &super::join_request::test_link(),
            8_020,
        )
        .unwrap();

    let ticket = owner
        .app
        .scoped_rooms()
        .approve_join_request(owner.device(), room_id, requester_account_id, 8_030)
        .unwrap();
    assert_eq!(ticket.room_id, room_id);
    match decode_room_scoped_control_action(&ticket.invite_operation).unwrap() {
        DecodedRoomScopedControlAction::TargetInviteCreated(action) => {
            assert_eq!(action.target_account_id, requester_account_id);
        }
        other => panic!("expected TargetInviteCreated, got {other:?}"),
    }

    assert!(
        owner
            .app
            .scoped_rooms()
            .pending_join_requests(room_id, LISTED_AT_MS)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn approving_unknown_request_under_approval_is_refused() {
    let owner = TestAccount::create("s25b1-owner-9");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 9_000)
        .unwrap();
    let room_id = space.room_id;
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            9_010,
        )
        .unwrap();
    let requester_account_id = AccountId::from_bytes([0x90; 32]);

    let result = owner.app.scoped_rooms().approve_join_request(
        owner.device(),
        room_id,
        requester_account_id,
        9_020,
    );
    assert!(matches!(
        result,
        Err(ScopedJoinRequestError::RequestNotFound { room_id: refused, account_id })
            if refused == room_id && account_id == requester_account_id
    ));
}

#[test]
fn denying_removes_request_and_a_second_deny_returns_false() {
    let owner = TestAccount::create("s25b1-owner-10");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 10_000)
        .unwrap();
    let room_id = space.room_id;
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            10_010,
        )
        .unwrap();
    let requester_account_id = AccountId::from_bytes([0xA0; 32]);
    owner
        .app
        .scoped_rooms()
        .record_join_request(
            room_id,
            requester_account_id,
            None,
            None,
            &super::join_request::test_link(),
            10_020,
        )
        .unwrap();

    assert!(
        owner
            .app
            .scoped_rooms()
            .deny_join_request(room_id, requester_account_id)
            .unwrap()
    );
    assert!(
        owner
            .app
            .scoped_rooms()
            .pending_join_requests(room_id, LISTED_AT_MS)
            .unwrap()
            .is_empty()
    );
    assert!(
        !owner
            .app
            .scoped_rooms()
            .deny_join_request(room_id, requester_account_id)
            .unwrap()
    );
}

#[test]
fn inviting_into_a_full_space_is_refused_before_signing() {
    let owner = TestAccount::create("mc3-full-owner");
    let member = TestAccount::create("mc3-full-member");
    let (room_id, _) = setup_space_membership(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            1_100,
        )
        .unwrap();
    let target = AccountId::from_bytes([0xa5; 32]);
    rooms
        .record_join_request(
            room_id,
            target,
            None,
            None,
            &super::join_request::test_link(),
            1_110,
        )
        .unwrap();
    rooms.set_member_cap_for_test(2);
    let state = super::governance::state(&owner.app, room_id).unwrap();
    assert_eq!(state.member_count(), 2);
    let before = authoring::next_author_step(
        owner.app.store(),
        authoring::space_scope(room_id),
        owner.account_id(),
        owner.device().device_id(),
        owner.device().generation(),
    )
    .unwrap();
    assert!(matches!(
        rooms.invite(owner.device(), room_id, target, 1_120),
        Err(ScopedRoomError::Rejected(ScopedRejectReason::SpaceFull))
    ));
    assert!(matches!(
        rooms.approve_join_request(owner.device(), room_id, target, 1_120),
        Err(ScopedJoinRequestError::Room(ScopedRoomError::Rejected(
            ScopedRejectReason::SpaceFull
        )))
    ));
    assert!(matches!(
        rooms.record_join_request(
            room_id,
            AccountId::from_bytes([0xa6; 32]),
            None,
            None,
            &super::join_request::test_link(),
            1_120
        ),
        Err(ScopedJoinRequestError::Room(ScopedRoomError::Rejected(
            ScopedRejectReason::SpaceFull
        )))
    ));
    let address = hub_net::endpoint_addr_from_id(owner.identity.iroh_endpoint_id())
        .unwrap()
        .with_ip_addr(std::net::SocketAddr::from((
            std::net::Ipv4Addr::LOCALHOST,
            4_433,
        )));
    let hint = super::ScopedEndpointHint::from_endpoint_addr(&address).unwrap();
    let options = ScopedJoinLinkOptions {
        expires_in_ms: None,
        max_uses: None,
        requires_approval: false,
    };
    assert!(matches!(
        rooms.create_join_link(owner.device(), room_id, options, hint, 1_120),
        Err(super::ScopedJoinLinkCreateError::Room(
            ScopedRoomError::Rejected(ScopedRejectReason::SpaceFull)
        ))
    ));
    assert_eq!(
        authoring::next_author_step(
            owner.app.store(),
            authoring::space_scope(room_id),
            owner.account_id(),
            owner.device().device_id(),
            owner.device().generation()
        )
        .unwrap(),
        before
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_join_request(room_id, target)
            .unwrap()
            .is_some()
    );
    let state = super::governance::state(&owner.app, room_id).unwrap();
    assert!(state.is_member(owner.account_id()));
    assert!(state.is_member(member.account_id()));
    assert_eq!(state.member_count(), 2);
    // Existing membership remains usable at the cap; the gate only protects a new slot.
    assert!(
        rooms
            .require_new_member_capacity(&state, member.account_id())
            .is_ok()
    );
}

/// 6e E1: approving a request that came through a link that still admits
/// mints its invite through the link, which counts the use; approving one
/// whose requester already holds an open invite hands that invite back and
/// mints nothing (R-SPACE-2: two members approving at once).
#[test]
fn approving_through_a_live_link_names_it_and_an_open_invite_is_reused() {
    let owner = TestAccount::create("6e-owner-approve");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 12_000)
        .unwrap()
        .room_id;
    rooms
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            12_010,
        )
        .unwrap();
    let address = hub_net::endpoint_addr_from_id(owner.identity.iroh_endpoint_id())
        .unwrap()
        .with_ip_addr(std::net::SocketAddr::from((
            std::net::Ipv4Addr::LOCALHOST,
            4_433,
        )));
    let hint = super::ScopedEndpointHint::from_endpoint_addr(&address).unwrap();
    let options = ScopedJoinLinkOptions {
        expires_in_ms: None,
        max_uses: Some(5),
        requires_approval: false,
    };
    let link = rooms
        .create_join_link(owner.device(), room_id, options, hint, 12_020)
        .unwrap();
    let state = super::governance::state(&owner.app, room_id).unwrap();
    let recorded_link = state.join_link(link.link_operation_id()).unwrap().clone();
    let requester = AccountId::from_bytes([0xc0; 32]);
    assert_eq!(
        rooms
            .record_join_request(room_id, requester, None, None, &recorded_link, 12_030)
            .unwrap(),
        ScopedJoinRequestRecorded::Stored
    );
    let ticket = rooms
        .approve_join_request(owner.device(), room_id, requester, 12_040)
        .unwrap();
    match decode_room_scoped_control_action(&ticket.invite_operation).unwrap() {
        DecodedRoomScopedControlAction::TargetInviteCreated(action) => {
            assert_eq!(action.ext.link, Some(link.link_operation_id()));
        }
        other => panic!("expected TargetInviteCreated, got {other:?}"),
    }
    let state = super::governance::state(&owner.app, room_id).unwrap();
    assert_eq!(state.join_link_uses(link.link_operation_id()), 1);

    // Another request from the same account, approved while the invite is
    // open, gets that same invite back.
    rooms
        .record_join_request(room_id, requester, None, None, &recorded_link, 12_050)
        .unwrap();
    let again = rooms
        .approve_join_request(owner.device(), room_id, requester, 12_060)
        .unwrap();
    assert_eq!(
        again.invite_operation.unsigned.operation_id,
        ticket.invite_operation.unsigned.operation_id
    );
    let state = super::governance::state(&owner.app, room_id).unwrap();
    assert_eq!(state.join_link_uses(link.link_operation_id()), 1);
    assert!(
        rooms
            .pending_join_requests(room_id, LISTED_AT_MS)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn p8_pending_reads_are_pure_and_expiry_agrees_with_the_badge() {
    let owner = TestAccount::create("p8-request-reader");
    let rooms = owner.app.scoped_rooms();
    let room = rooms
        .create_space(owner.device(), "pending", 1000)
        .unwrap()
        .room_id;
    rooms
        .set_join_policy(owner.device(), room, RoomScopedJoinPolicy::APPROVAL, 1010)
        .unwrap();
    let requester = AccountId::from_bytes([80; 32]);
    rooms
        .record_join_request(
            room,
            requester,
            None,
            None,
            &super::join_request::test_link(),
            1020,
        )
        .unwrap();
    let before = owner.app.store().room_scoped_join_requests(room).unwrap();
    for now in [
        1020,
        1020 + hub_store::OUTGOING_JOIN_LIFETIME_MS - 1,
        1020 + hub_store::OUTGOING_JOIN_LIFETIME_MS,
    ] {
        let list = rooms.pending_join_requests(room, now).unwrap();
        let counts = rooms.pending_join_request_counts(now).unwrap();
        assert_eq!(
            counts
                .iter()
                .find(|(id, _)| *id == room)
                .map_or(0, |(_, count)| *count),
            list.len()
        );
        assert_eq!(
            list.len(),
            usize::from(now < 1020 + hub_store::OUTGOING_JOIN_LIFETIME_MS)
        );
        assert_eq!(
            owner.app.store().room_scoped_join_requests(room).unwrap(),
            before
        );
    }
    assert!(matches!(
        rooms.approve_join_request(
            owner.device(),
            room,
            requester,
            1020 + hub_store::OUTGOING_JOIN_LIFETIME_MS
        ),
        Err(ScopedJoinRequestError::RequestNotFound { .. })
    ));
    owner
        .app
        .store()
        .remove_room_scoped_join_request(room, requester)
        .unwrap();
    assert!(rooms.pending_join_requests(room, 1030).unwrap().is_empty());
    assert!(!rooms.deny_join_request(room, requester).unwrap());
}

#[test]
fn p8_a_retained_denial_rejects_fresh_signed_times_and_missing_pending_since() {
    let owner = TestAccount::create("p8-denial-owner");
    let requester = TestAccount::create("p8-denial-requester");
    let rooms = owner.app.scoped_rooms();
    let base = hub_core::time::unix_now_ms_saturating();
    let room = rooms
        .create_space(owner.device(), "denial", base)
        .unwrap()
        .room_id;
    rooms
        .set_join_policy(
            owner.device(),
            room,
            RoomScopedJoinPolicy::APPROVAL,
            base + 10,
        )
        .unwrap();
    let link = super::join_request::test_link();
    let sign = |at| {
        super::join::sign_link_request(
            &requester.app,
            requester.device(),
            room,
            link.operation_id,
            None,
            None,
            at,
        )
        .unwrap()
    };
    rooms
        .record_signed_join_request(room, &sign(base + 20), &link, base + 20, None)
        .unwrap();
    assert!(
        rooms
            .deny_join_request(room, requester.account_id())
            .unwrap()
    );
    for since in [None, Some(base + 10), Some(base + 20), Some(base + 40)] {
        assert!(matches!(
            rooms.record_signed_join_request(room, &sign(base + 40), &link, base + 40, since),
            Err(ScopedJoinRequestError::Store(
                hub_store::RoomScopedJoinRequestError::Denied
            ))
        ));
    }
    rooms
        .set_join_policy(owner.device(), room, RoomScopedJoinPolicy::OPEN, base + 50)
        .unwrap();
    for since in [None, Some(base + 10), Some(base + 20), Some(base + 60)] {
        assert!(matches!(
            rooms.record_signed_join_request(room, &sign(base + 60), &link, base + 60, since),
            Err(ScopedJoinRequestError::Store(
                hub_store::RoomScopedJoinRequestError::Denied
            ))
        ));
    }
    assert!(
        rooms
            .pending_join_requests(room, base + 60)
            .unwrap()
            .is_empty()
    );
    let denial = owner
        .app
        .store()
        .room_scoped_join_denial_of_link(room, requester.account_id(), Some(link.operation_id))
        .unwrap()
        .expect("still retained");
    assert_eq!(denial.denied_through_ms, base + 20);
    let last = denial.denied_through_ms + 30 * 24 * 60 * 60 * 1_000;
    assert!(!denial.expired(last));
    assert!(denial.expired(last + 1));
}
