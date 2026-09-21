//! In-process tests for ADR 0055 plan slice S7 (first half): scoped message
//! projection and query over state two or three [`HubApp`] instances build
//! purely through [`super::ScopedRoomUseCases`] (S6 authoring) and
//! [`super::ScopedRoomUseCases::import_operations`] -- exactly [`super::tests`]'s
//! own pattern, copied here rather than shared across the two (sibling,
//! independent) test modules. No network session is started anywhere in
//! this file.

use std::sync::Arc;

use hub_core::{
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_category::{RoomCategoryIdBody, derive_room_category_id},
    room_operation::RoomOperationKind,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::LocalIdentity;
use tokio::sync::broadcast::error::TryRecvError;

use crate::{HubApp, InitialVaultProtector, StateInvalidationScope, UnlockedLocalDevice};

use super::{
    ScopedChannelNeighbors, ScopedRoomError, authoring,
    projection::{
        MAX_SCOPED_CHANNEL_UNREAD_COUNT, ScopedMessageContent, ScopedMessagePageRequest,
        ScopedProjectionError,
    },
    read_marker::ScopedReadMarkerError,
};

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Trimmed to exactly what this file's tests use: unlike
/// `super::tests::TestAccount`, no `restart` (nothing here exercises
/// process-restart durability).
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

/// Creates a Space and one channel as `owner`, invites and admits `member`
/// as a channel-access-granted member, and opens both devices' writer
/// lanes -- the exact S6 sequence `super::tests::invitee_joins_and_both_exchange_text`
/// already exercises, factored out so every multi-account test below does
/// not repeat it. Consumes `base_ms .. base_ms + 65`; callers pick their own
/// `now_ms` values above that.
fn setup_shared_channel(
    owner: &TestAccount,
    member: &TestAccount,
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .unwrap();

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
        .invite(owner.device(), room_id, member_account, base_ms + 20)
        .unwrap();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
                .unwrap(),
            Vec::new(),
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
        .request_join(member.device(), &ticket, base_ms + 30)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 40)
        .unwrap();

    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            member_account,
            accept_op.unsigned.operation_id,
            true,
            base_ms + 50,
        )
        .unwrap();

    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(
                owner.app.store(),
                authoring::channel_scope(room_id, channel_id),
            )
            .unwrap(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "channel import rejected: {report:?}"
    );

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, base_ms + 60)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, base_ms + 65)
        .unwrap();

    (room_id, channel_id)
}

/// Creates a Space as `owner` and admits `member`'s accepted join, with no
/// channel at all: the minimal setup the S7a member-list tests need,
/// factored out of [`setup_shared_channel`]'s own first half (Space
/// creation and invite/accept) since neither test needs a channel, epoch
/// key or writer lane. Returns the room ID and `member`'s own
/// `TARGET_INVITE_ACCEPTED` operation ID (its membership incarnation, see
/// [`super::projection::ScopedSpaceMember::membership_operation_id`]).
/// Consumes `base_ms .. base_ms + 30`.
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
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    (room_id, accept_op.unsigned.operation_id)
}

/// Creates a Space and one channel as `owner` alone, with its writer lane
/// already open: the minimal setup every S7a read-marker/unread-count test
/// below needs. No second account is involved -- `owner` already holds its
/// own self-sealed epoch key grant from [`ScopedRoomUseCases::create_channel`],
/// so it can send to itself with no cross-account epoch delivery required,
/// unlike [`setup_shared_channel`]. Consumes `base_ms .. base_ms + 20`.
fn setup_owned_channel(owner: &TestAccount, base_ms: u64) -> (RoomId, RoomChannelId) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, base_ms + 20)
        .unwrap();
    (room_id, channel_id)
}

/// This account's current `CHANNEL_ACCESS_GRANTED` operation ID for
/// `subject_account_id`, read back out of `account`'s own folded state.
fn channel_grant_id(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject_account_id: AccountId,
) -> RoomOperationId {
    let state = authoring::fetch_state(
        account.app.store(),
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold space and channel state");
    state
        .channel_access_grant(channel_id, subject_account_id)
        .expect("account holds a channel access grant")
}

/// Moves one author's complete writer lane (its `OPENED` control operation
/// plus every message so far) from `from_app` to `to_app`, along with every
/// message's channel object. Mirrors `super::tests::move_message`,
/// generalised to move a whole lane at once. Unlike the retired per-message
/// key grant model, no key material moves with the lane: `to_app` reads
/// [`ScopedMessageContent::KeyPending`] for everything moved here until
/// [`deliver_channel_epoch_grant`] separately delivers the channel's own
/// epoch key grant.
fn move_writer_lane(
    from_app: &Arc<HubApp>,
    to_app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    grant_id: RoomOperationId,
) {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, grant_id);
    let lane_ops =
        authoring::fetch_scope_operations(from_app.store(), writer).expect("read writer lane");
    let mut objects = Vec::new();
    for operation in &lane_ops {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication = decode_scoped_channel_publication(operation).expect("decode publication");
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive object id");
        if let Some(object) = from_app
            .store()
            .room_scoped_object(object_id)
            .expect("read object")
        {
            objects.push(object);
        }
    }
    let report = to_app
        .scoped_rooms()
        .import_operations(room_id, lane_ops, objects, Vec::new())
        .expect("import writer lane");
    assert!(report.rejected.is_empty(), "lane rejected: {report:?}");
}

/// Copies `room_id`/`channel_id`'s current channel epoch key grant
/// addressed to `target_device_id`, from `from_app`'s own store (where the
/// channel's issuer already sealed it) into `to_app`'s store. Mirrors
/// `super::tests::deliver_channel_epoch_grant`; `to_app` must already
/// locally know the channel's own `CHANNEL_KEY_EPOCH` announcement (part of
/// its channel scope, imported by `setup_shared_channel`) before this call
/// succeeds.
fn deliver_channel_epoch_grant(
    from_app: &Arc<HubApp>,
    to_app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    target_device_id: DeviceId,
) {
    let state = authoring::fetch_state(
        from_app.store(),
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold space and channel state");
    let epoch = state
        .channel_key_epoch(channel_id)
        .expect("channel has an admitted epoch");
    let epoch_id =
        derive_channel_key_epoch_id(&epoch.epoch_id_body).expect("derive channel key epoch id");
    let grant = from_app
        .store()
        .room_scoped_channel_epoch_grant(epoch_id, target_device_id)
        .expect("read channel epoch key grant")
        .expect("target device has a channel epoch key grant");
    let report = to_app
        .scoped_rooms()
        .import_operations(room_id, Vec::new(), Vec::new(), vec![grant])
        .expect("import channel epoch key grant");
    assert!(
        report.rejected.is_empty(),
        "epoch key grant import rejected: {report:?}"
    );
}

#[test]
fn messages_are_ordered_by_time_then_operation_id() {
    let owner = TestAccount::create("s7-owner-1");
    let member = TestAccount::create("s7-member-1");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let member_account = member.account_id();

    // The owner already holds its own self-sealed epoch key grant from
    // channel creation; member needs its own delivered before it can
    // encrypt anything at all, including its own send below.
    deliver_channel_epoch_grant(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        member.device().device_id(),
    );

    // Two independent authors' own first sends, at the identical
    // timestamp: G9 has no clock authority to break this tie with, only
    // `operation_id`.
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "owner-tie", 5_000)
        .unwrap();
    let member_sent = member
        .app
        .scoped_rooms()
        .send_text(member.device(), room_id, channel_id, "member-tie", 5_000)
        .unwrap();
    // A later, distinctly timed message from the owner.
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "owner-second", 6_000)
        .unwrap();

    let member_grant_id = channel_grant_id(&owner, room_id, channel_id, member_account);
    move_writer_lane(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_grant_id,
    );

    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 3);
    // Newest-first: strictly decreasing `(created_at_ms, operation_id)`
    // across the whole page, so the timestamp tie is resolved consistently
    // by `operation_id` alone.
    for pair in page.messages.windows(2) {
        let a = (pair[0].created_at_ms, pair[0].create_operation_id);
        let b = (pair[1].created_at_ms, pair[1].create_operation_id);
        assert!(a > b, "page must be strictly newest-first: {a:?} vs {b:?}");
    }
    assert_eq!(page.messages[0].created_at_ms, 6_000);
    assert_eq!(page.messages.last().unwrap().created_at_ms, 5_000);
    assert!(
        page.messages
            .iter()
            .any(|message| message.create_operation_id == member_sent.operation_id)
    );
}

#[test]
fn recipient_reads_text_of_both_authors() {
    let owner = TestAccount::create("s7-owner-2");
    let member = TestAccount::create("s7-member-2");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    // The owner already holds its own self-sealed epoch key grant from
    // channel creation (so it can already read member's message once the
    // operation/object below arrive); member needs its own delivered
    // before it can encrypt anything at all, including its own send below.
    deliver_channel_epoch_grant(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        member.device().device_id(),
    );

    let owner_sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hi from owner", 5_000)
        .unwrap();
    let member_sent = member
        .app
        .scoped_rooms()
        .send_text(
            member.device(),
            room_id,
            channel_id,
            "hi from member",
            5_010,
        )
        .unwrap();

    let owner_grant_id = channel_grant_id(&owner, room_id, channel_id, owner_account);
    let member_grant_id = channel_grant_id(&owner, room_id, channel_id, member_account);
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_grant_id,
    );
    move_writer_lane(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_grant_id,
    );

    let request = ScopedMessagePageRequest {
        before: None,
        limit: 10,
    };
    let owner_page = owner
        .app
        .scoped_rooms()
        .messages(owner.device(), room_id, channel_id, request)
        .unwrap();
    let member_page = member
        .app
        .scoped_rooms()
        .messages(member.device(), room_id, channel_id, request)
        .unwrap();

    for page in [&owner_page, &member_page] {
        assert_eq!(page.messages.len(), 2);
        let owner_message = page
            .messages
            .iter()
            .find(|message| message.create_operation_id == owner_sent.operation_id)
            .expect("owner message present");
        assert_eq!(
            owner_message.content,
            ScopedMessageContent::Text("hi from owner".to_string())
        );
        let member_message = page
            .messages
            .iter()
            .find(|message| message.create_operation_id == member_sent.operation_id)
            .expect("member message present");
        assert_eq!(
            member_message.content,
            ScopedMessageContent::Text("hi from member".to_string())
        );
    }
}

#[test]
fn message_without_epoch_key_is_key_pending() {
    let owner = TestAccount::create("s7-owner-3");
    let member = TestAccount::create("s7-member-3");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let owner_account = owner.account_id();

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "no grant yet", 5_000)
        .unwrap();

    let owner_grant_id = channel_grant_id(&owner, room_id, channel_id, owner_account);
    // Move the operation and its encrypted object, but never deliver the
    // channel's epoch key grant to member's device at all.
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_grant_id,
    );

    let page = member
        .app
        .scoped_rooms()
        .messages(
            member.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].create_operation_id, sent.operation_id);
    assert_eq!(page.messages[0].content, ScopedMessageContent::KeyPending);
}

#[test]
fn non_member_cannot_list_channel_messages() {
    let owner = TestAccount::create("s7-owner-4");
    let outsider = TestAccount::create("s7-outsider-4");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    let error = outsider
        .app
        .scoped_rooms()
        .messages(
            outsider.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        ScopedProjectionError::Room(ScopedRoomError::NoChannelAccess { .. })
    ));
}

#[test]
fn paging_returns_newest_first_with_cursor() {
    let owner = TestAccount::create("s7-owner-5");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();

    let mut operation_ids = Vec::new();
    for (index, now_ms) in [2_000_u64, 2_010, 2_020, 2_030, 2_040]
        .into_iter()
        .enumerate()
    {
        let sent = owner
            .app
            .scoped_rooms()
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("message {index}"),
                now_ms,
            )
            .unwrap();
        operation_ids.push(sent.operation_id);
    }

    let mut seen = Vec::new();
    let mut request = ScopedMessagePageRequest {
        before: None,
        limit: 2,
    };
    loop {
        let page = owner
            .app
            .scoped_rooms()
            .messages(owner.device(), room_id, channel_id, request)
            .unwrap();
        assert!(page.messages.len() <= 2);
        seen.extend(
            page.messages
                .iter()
                .map(|message| message.create_operation_id),
        );
        match page.next_cursor {
            Some(cursor) => {
                request = ScopedMessagePageRequest {
                    before: Some(cursor),
                    limit: 2,
                };
            }
            None => break,
        }
    }

    let mut expected_newest_first = operation_ids.clone();
    expected_newest_first.reverse();
    assert_eq!(seen, expected_newest_first);
}

#[test]
fn list_spaces_and_channels_reflect_local_state() {
    let owner = TestAccount::create("s7-owner-6");
    let other = TestAccount::create("s7-other-6");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    let spaces = owner.app.scoped_rooms().list_spaces().unwrap();
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("space listed");
    assert_eq!(summary.name.as_str(), "Owner Space");
    assert_eq!(summary.owner_account_id, Some(owner.account_id()));
    assert!(summary.is_owner);
    assert!(summary.is_member);
    assert_eq!(summary.channel_count, 1);

    let channels = owner.app.scoped_rooms().channels(room_id).unwrap();
    let channel_summary = channels
        .iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("channel listed");
    assert_eq!(channel_summary.name.as_str(), "general");
    assert!(channel_summary.has_access);

    // Discovery is per-store (`Store::room_scoped_known_rooms`/
    // `room_scoped_known_scopes`): an account that never admitted anything
    // for this room does not even see its room ID, let alone its channel.
    let other_spaces = other.app.scoped_rooms().list_spaces().unwrap();
    assert!(
        other_spaces
            .iter()
            .all(|summary| summary.room_id != room_id)
    );
    let other_channels = other.app.scoped_rooms().channels(room_id).unwrap();
    assert!(other_channels.is_empty());
}

#[test]
fn space_members_lists_owner_and_member_with_flags() {
    let owner = TestAccount::create("s7a-owner-1");
    let member = TestAccount::create("s7a-member-1");
    let (room_id, accept_operation_id) = setup_space_membership(&owner, &member, 1_000);
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let owner_view = owner.app.scoped_rooms().space_members(room_id).unwrap();
    assert_eq!(owner_view.len(), 2);
    let owner_seen_by_owner = owner_view
        .iter()
        .find(|entry| entry.account_id == owner_account)
        .expect("owner listed");
    assert!(owner_seen_by_owner.is_owner);
    assert!(owner_seen_by_owner.is_local);
    let member_seen_by_owner = owner_view
        .iter()
        .find(|entry| entry.account_id == member_account)
        .expect("member listed");
    assert!(!member_seen_by_owner.is_owner);
    assert!(!member_seen_by_owner.is_local);
    assert_eq!(
        member_seen_by_owner.membership_operation_id,
        accept_operation_id
    );

    // The same list from the member's own store flips exactly the
    // `is_local` flags: `is_owner` never depends on who is asking.
    let member_view = member.app.scoped_rooms().space_members(room_id).unwrap();
    assert_eq!(member_view.len(), 2);
    let owner_seen_by_member = member_view
        .iter()
        .find(|entry| entry.account_id == owner_account)
        .expect("owner listed");
    assert!(owner_seen_by_member.is_owner);
    assert!(!owner_seen_by_member.is_local);
    let member_seen_by_member = member_view
        .iter()
        .find(|entry| entry.account_id == member_account)
        .expect("member listed");
    assert!(!member_seen_by_member.is_owner);
    assert!(member_seen_by_member.is_local);
    assert_eq!(
        member_seen_by_member.membership_operation_id,
        accept_operation_id
    );
}

#[test]
fn non_member_cannot_list_space_members() {
    let owner = TestAccount::create("s7a-owner-2");
    let outsider = TestAccount::create("s7a-outsider-2");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();

    let error = outsider
        .app
        .scoped_rooms()
        .space_members(space.room_id)
        .unwrap_err();
    assert!(matches!(
        error,
        ScopedProjectionError::Room(ScopedRoomError::NotSpaceMember { .. })
    ));
}

#[test]
fn mark_channel_read_stores_reads_back_and_never_regresses() {
    let owner = TestAccount::create("s7a-owner-3");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    assert!(
        owner
            .app
            .scoped_rooms()
            .channel_read_marker(room_id, channel_id)
            .unwrap()
            .is_none()
    );

    let first = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "one", 2_000)
        .unwrap();
    let second = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "two", 2_010)
        .unwrap();
    let third = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "three", 2_020)
        .unwrap();

    let advanced = owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, second.operation_id)
        .unwrap();
    assert_eq!(advanced.operation_id(), second.operation_id);
    let stored = owner
        .app
        .scoped_rooms()
        .channel_read_marker(room_id, channel_id)
        .unwrap()
        .expect("marker stored");
    assert_eq!(stored.operation_id(), second.operation_id);

    // Marking an older message than the current marker leaves it exactly
    // where it is rather than moving it backwards.
    let unchanged = owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, first.operation_id)
        .unwrap();
    assert_eq!(unchanged.operation_id(), second.operation_id);

    // Marking the same message again is idempotent.
    let same = owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, second.operation_id)
        .unwrap();
    assert_eq!(same.operation_id(), second.operation_id);

    // Marking a newer message advances it.
    let advanced_again = owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, third.operation_id)
        .unwrap();
    assert_eq!(advanced_again.operation_id(), third.operation_id);
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .channel_read_marker(room_id, channel_id)
            .unwrap()
            .expect("marker stored")
            .operation_id(),
        third.operation_id
    );
}

/// ADR 0055 plan slice S18: `mark_channel_read` publishes the same scope
/// set legacy's own `rooms::read_state::mark_channel_read` publishes for
/// the same action (`SpaceList`, `Space`, `SpaceChannel`), and only when
/// the call actually advances the marker -- mirroring
/// `mark_channel_read_stores_reads_back_and_never_regresses`'s own
/// advance/regress/idempotent sequence, with an invalidation subscription
/// added to check each step's publish (or deliberate non-publish).
#[test]
fn mark_channel_read_publishes_invalidation_only_when_marker_advances() {
    let owner = TestAccount::create("s18-owner-5");
    let owner_account = owner.account_id();
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    let first = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "one", 2_000)
        .unwrap();
    let second = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "two", 2_010)
        .unwrap();

    let mut invalidations = owner.app.subscribe_state_invalidations();

    let advanced = owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, second.operation_id)
        .unwrap();
    assert_eq!(advanced.operation_id(), second.operation_id);
    let advance_invalidation = invalidations.try_recv().expect("read marker invalidation");
    assert_eq!(advance_invalidation.account_id, owner_account);
    assert_eq!(
        advance_invalidation.scopes.as_ref(),
        &[
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            },
        ]
    );
    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));

    // Marking an older message than the current marker leaves it unchanged,
    // so it publishes nothing.
    let unchanged = owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, first.operation_id)
        .unwrap();
    assert_eq!(unchanged.operation_id(), second.operation_id);
    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));

    // Marking the exact same message again is idempotent and, likewise,
    // publishes nothing.
    let same = owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, second.operation_id)
        .unwrap();
    assert_eq!(same.operation_id(), second.operation_id);
    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn mark_channel_read_unknown_message_is_typed_error() {
    let owner = TestAccount::create("s7a-owner-4");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello", 2_000)
        .unwrap();

    let unknown_operation_id = RoomOperationId::from_bytes([0xAB; 32]);
    let error = owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, unknown_operation_id)
        .unwrap_err();
    assert!(matches!(
        error,
        ScopedReadMarkerError::MessageNotFound { operation_id, .. }
            if operation_id == unknown_operation_id
    ));
}

#[test]
fn channel_unread_count_reflects_read_marker() {
    let owner = TestAccount::create("s7a-owner-5");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    let unread_count = || -> u32 {
        owner
            .app
            .scoped_rooms()
            .channels(room_id)
            .unwrap()
            .into_iter()
            .find(|summary| summary.channel_id == channel_id)
            .expect("channel listed")
            .unread_count
    };

    // A channel with no messages at all has nothing unread.
    assert_eq!(unread_count(), 0);

    let first = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "one", 2_000)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "two", 2_010)
        .unwrap();
    let third = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "three", 2_020)
        .unwrap();

    // No marker yet: every admitted message counts as unread.
    assert_eq!(unread_count(), 3);

    owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, first.operation_id)
        .unwrap();
    assert_eq!(unread_count(), 2);

    owner
        .app
        .scoped_rooms()
        .mark_channel_read(room_id, channel_id, third.operation_id)
        .unwrap();
    assert_eq!(unread_count(), 0);
}

#[test]
fn channel_unread_count_saturates_at_cap() {
    let owner = TestAccount::create("s7a-owner-6");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    let over_cap = u64::from(MAX_SCOPED_CHANNEL_UNREAD_COUNT) + 5;
    for index in 0..over_cap {
        owner
            .app
            .scoped_rooms()
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("message {index}"),
                2_000 + index,
            )
            .unwrap();
    }

    let unread_count = owner
        .app
        .scoped_rooms()
        .channels(room_id)
        .unwrap()
        .into_iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("channel listed")
        .unread_count;
    assert_eq!(unread_count, MAX_SCOPED_CHANNEL_UNREAD_COUNT);
}

/// ADR 0055 plan slice S20: `categories` returns only active categories, in
/// their `(order_key, category_id)` order, with an archived category left
/// out entirely rather than flagged -- see that method's own doc for why.
#[test]
fn categories_query_returns_active_categories_in_order_excluding_archived() {
    let owner = TestAccount::create("s20-owner-proj-4");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    let first = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "First", 1_010)
        .unwrap();
    let second = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "Second", 1_020)
        .unwrap();
    let third = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "Third", 1_030)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .archive_category(owner.device(), room_id, second, 1_040)
        .unwrap();

    let categories = owner.app.scoped_rooms().categories(room_id).unwrap();
    let ids: Vec<_> = categories
        .iter()
        .map(|summary| summary.category_id)
        .collect();
    assert_eq!(ids, vec![first, third]);
    assert_eq!(categories[0].name.as_str(), "First");
    assert_eq!(categories[1].name.as_str(), "Third");
}

/// ADR 0055 plan slice S20: `move_channel` to the start, to the end and
/// between two neighbours of a category each land exactly where asked in
/// `channels`'s own returned order, and each move writes exactly one
/// `CHANNEL_PLACEMENT_SET` operation into the moved channel's own scope.
#[test]
fn moving_a_channel_updates_the_projected_order_and_writes_one_operation() {
    let owner = TestAccount::create("s20-owner-proj-5");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let category_id = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "General", 1_010)
        .unwrap();

    let channel_a = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "alpha", 1_020)
        .unwrap();
    let channel_b = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "bravo", 1_030)
        .unwrap();
    let channel_c = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "charlie", 1_040)
        .unwrap();

    // The only channel in the category yet: the sole-item shape.
    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_a,
            Some(category_id),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_050,
        )
        .unwrap();
    // To the very start, before alpha.
    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_b,
            Some(category_id),
            ScopedChannelNeighbors {
                after: None,
                before: Some(channel_a),
            },
            1_060,
        )
        .unwrap();
    // To the very end, after alpha (today's order is bravo, alpha).
    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_c,
            Some(category_id),
            ScopedChannelNeighbors {
                after: Some(channel_a),
                before: None,
            },
            1_070,
        )
        .unwrap();

    let ops_for = |channel_id| {
        authoring::fetch_scope_operations(
            owner.app.store(),
            authoring::channel_scope(room_id, channel_id),
        )
        .unwrap()
    };
    // Each channel: CHANNEL_CREATED, the owner's own self-grant and its
    // initial epoch announcement (three, from `create_channel`), plus
    // exactly one CHANNEL_PLACEMENT_SET from its own `move_channel` call.
    assert_eq!(ops_for(channel_a).len(), 4);
    assert_eq!(ops_for(channel_b).len(), 4);
    assert_eq!(ops_for(channel_c).len(), 4);

    let channels = owner.app.scoped_rooms().channels(room_id).unwrap();
    let order: Vec<_> = channels.iter().map(|summary| summary.channel_id).collect();
    assert_eq!(order, vec![channel_b, channel_a, channel_c]);
    for summary in &channels {
        assert_eq!(summary.category_id, Some(category_id));
    }

    // Now bravo moves to sit strictly between alpha and charlie.
    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_b,
            Some(category_id),
            ScopedChannelNeighbors {
                after: Some(channel_a),
                before: Some(channel_c),
            },
            1_080,
        )
        .unwrap();
    assert_eq!(ops_for(channel_b).len(), 5);
    let channels = owner.app.scoped_rooms().channels(room_id).unwrap();
    let order: Vec<_> = channels.iter().map(|summary| summary.channel_id).collect();
    assert_eq!(order, vec![channel_a, channel_b, channel_c]);
}

/// ADR 0055 plan slice S20: `channels` resolves a placement naming an
/// archived category, or one this device has never admitted
/// `CATEGORY_CREATED` for at all, to uncategorised -- the read half of
/// `hub_room`'s S20a rule that a channel's visibility must never depend on
/// unrelated category state. Neither channel disappears from the list.
#[test]
fn archived_or_unknown_category_placement_reads_as_uncategorised() {
    let owner = TestAccount::create("s20-owner-proj-6");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    let archived_category = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "Old", 1_010)
        .unwrap();
    let channel_archived = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "was-categorised", 1_020)
        .unwrap();
    let channel_dangling = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "dangling", 1_030)
        .unwrap();

    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_archived,
            Some(archived_category),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_040,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .archive_category(owner.device(), room_id, archived_category, 1_050)
        .unwrap();

    // A category id this device has never admitted `CATEGORY_CREATED` for
    // at all -- constructed the same way one genuinely would be, but never
    // authored or imported here.
    let unknown_category_body = RoomCategoryIdBody {
        version: WireVersion::new(),
        room_id,
        nonce: [7_u8; 32],
    };
    let unknown_category_id = derive_room_category_id(&unknown_category_body).unwrap();
    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_dangling,
            Some(unknown_category_id),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_060,
        )
        .unwrap();

    let channels = owner.app.scoped_rooms().channels(room_id).unwrap();
    let archived_summary = channels
        .iter()
        .find(|summary| summary.channel_id == channel_archived)
        .expect("archived-category channel still listed");
    let dangling_summary = channels
        .iter()
        .find(|summary| summary.channel_id == channel_dangling)
        .expect("dangling-category channel still listed");
    assert_eq!(archived_summary.category_id, None);
    assert_eq!(dangling_summary.category_id, None);
}

/// ADR 0055 plan slice S20: two channels moved with no stated neighbours
/// both legitimately land on the identical seed key
/// (`ScopedChannelNeighbors`'s own doc: "I do not care where amongst
/// today's siblings this lands"), and `channels` still orders them
/// deterministically, by `channel_id` -- exactly the `(order_key, id)`
/// total order `hub_core::fractional_index`'s module doc requires.
#[test]
fn channels_with_equal_order_keys_tie_break_by_channel_id() {
    let owner = TestAccount::create("s20-owner-proj-7");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let category_id = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "General", 1_010)
        .unwrap();

    let channel_one = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "one", 1_020)
        .unwrap();
    let channel_two = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "two", 1_030)
        .unwrap();

    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_one,
            Some(category_id),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_040,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_two,
            Some(category_id),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_050,
        )
        .unwrap();

    let channels = owner.app.scoped_rooms().channels(room_id).unwrap();
    assert_eq!(channels[0].order_key, channels[1].order_key);
    let order: Vec<_> = channels.iter().map(|summary| summary.channel_id).collect();
    let mut expected = vec![channel_one, channel_two];
    expected.sort();
    assert_eq!(order, expected);
}

/// ADR 0055 plan slice S21: an author's own edit replaces the projected
/// text, flags the message `edited`, and -- the easiest part of this slice
/// to get wrong -- still lists the message exactly once, at its original
/// `(created_at_ms, operation_id)` position (G9: editing never moves a
/// message). A second edit, naming the same original create again, then
/// supersedes the first the same way.
#[test]
fn author_edits_own_message_and_second_edit_supersedes_first() {
    let owner = TestAccount::create("s21-owner-1");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "v1", 1_100)
        .unwrap();

    let request = ScopedMessagePageRequest {
        before: None,
        limit: 10,
    };
    let page = owner
        .app
        .scoped_rooms()
        .messages(owner.device(), room_id, channel_id, request)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(
        page.messages[0].content,
        ScopedMessageContent::Text("v1".to_string())
    );
    assert!(!page.messages[0].edited);

    let first_edit = owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            "v2",
            1_200,
        )
        .unwrap();
    // An edit reuses its original create's own message identity verbatim
    // (see `ScopedRoomUseCases::edit_text`'s own doc) -- it is the same
    // logical message, not a new one.
    assert_eq!(first_edit.message_id, sent.message_id);
    assert_ne!(first_edit.operation_id, sent.operation_id);

    let page = owner
        .app
        .scoped_rooms()
        .messages(owner.device(), room_id, channel_id, request)
        .unwrap();
    assert_eq!(
        page.messages.len(),
        1,
        "an edit must not appear as a second, separate message: {page:?}"
    );
    assert_eq!(page.messages[0].create_operation_id, sent.operation_id);
    assert_eq!(
        page.messages[0].created_at_ms, 1_100,
        "editing never moves a message (G9)"
    );
    assert_eq!(
        page.messages[0].content,
        ScopedMessageContent::Text("v2".to_string())
    );
    assert!(page.messages[0].edited);

    owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            "v3",
            1_300,
        )
        .unwrap();

    let page = owner
        .app
        .scoped_rooms()
        .messages(owner.device(), room_id, channel_id, request)
        .unwrap();
    assert_eq!(
        page.messages.len(),
        1,
        "a second edit still lists the message exactly once: {page:?}"
    );
    assert_eq!(page.messages[0].create_operation_id, sent.operation_id);
    assert_eq!(page.messages[0].created_at_ms, 1_100);
    assert_eq!(
        page.messages[0].content,
        ScopedMessageContent::Text("v3".to_string()),
        "the second edit must supersede the first"
    );
    assert!(page.messages[0].edited);
}

/// ADR 0055 plan slice S21: a non-author's attempt to edit someone else's
/// message is refused -- and by exactly the reducer's own verdict
/// (`hub_room::scoped_space::authorize_message_edited`'s own
/// identity-binding check), not a locally invented refusal. The member
/// must already hold the owner's create locally (moved in below) for this
/// to prove what it claims: without it, the reducer could not tell the
/// difference between "wrong author" and "haven't seen that create yet"
/// (`Pending`), and this test would prove nothing about permission at all.
#[test]
fn non_author_edit_is_refused_with_invalid_message_edit_context() {
    let owner = TestAccount::create("s21-owner-2");
    let member = TestAccount::create("s21-member-2");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let owner_account = owner.account_id();

    // `edit_text` resolves an epoch key before it ever reaches the identity
    // check below, so member needs its own delivered first, or this would
    // fail earlier with `ChannelEpochKeyUnavailable` and prove nothing
    // about authorship either.
    deliver_channel_epoch_grant(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        member.device().device_id(),
    );

    let owner_sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "owner's message",
            5_000,
        )
        .unwrap();

    let owner_grant_id = channel_grant_id(&owner, room_id, channel_id, owner_account);
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_grant_id,
    );

    let error = member
        .app
        .scoped_rooms()
        .edit_text(
            member.device(),
            room_id,
            channel_id,
            owner_sent.operation_id,
            "hijacked",
            5_100,
        )
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::InvalidMessageEditContext)
        ),
        "expected InvalidMessageEditContext, got {error:?}"
    );
}

/// ADR 0055 plan slice S21: a deleted message stays in the projected list
/// -- so the conversation keeps its shape -- but carries no text and reads
/// as deleted.
#[test]
fn author_deletes_own_message_and_projection_shows_deleted() {
    let owner = TestAccount::create("s21-owner-3");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "gone soon", 1_100)
        .unwrap();

    let request = ScopedMessagePageRequest {
        before: None,
        limit: 10,
    };
    let page = owner
        .app
        .scoped_rooms()
        .messages(owner.device(), room_id, channel_id, request)
        .unwrap();
    assert_eq!(
        page.messages[0].content,
        ScopedMessageContent::Text("gone soon".to_string())
    );

    let tombstone_operation_id = owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            1_200,
        )
        .unwrap();
    assert_ne!(tombstone_operation_id, sent.operation_id);

    let page = owner
        .app
        .scoped_rooms()
        .messages(owner.device(), room_id, channel_id, request)
        .unwrap();
    assert_eq!(
        page.messages.len(),
        1,
        "a deleted message stays in the list: {page:?}"
    );
    assert_eq!(page.messages[0].create_operation_id, sent.operation_id);
    assert_eq!(page.messages[0].content, ScopedMessageContent::Deleted);
    assert!(!page.messages[0].edited);
}

/// ADR 0055 plan slice S21: the owner holds `DELETE_OTHERS_MESSAGES`
/// (every assignable bit, per `hub_room::ScopedSpaceState::permission_of`)
/// and can delete a member's message, written through the owner's own
/// writer lane (never the member's) -- and the deletion shows up in the
/// owner's own projection exactly like a self-delete does.
#[test]
fn owner_deletes_members_message() {
    let owner = TestAccount::create("s21-owner-4");
    let member = TestAccount::create("s21-member-4");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let member_account = member.account_id();

    deliver_channel_epoch_grant(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        member.device().device_id(),
    );

    let member_sent = member
        .app
        .scoped_rooms()
        .send_text(
            member.device(),
            room_id,
            channel_id,
            "member's message",
            5_000,
        )
        .unwrap();

    let member_grant_id = channel_grant_id(&owner, room_id, channel_id, member_account);
    move_writer_lane(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_grant_id,
    );

    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            member_sent.operation_id,
            5_100,
        )
        .unwrap();

    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let deleted = page
        .messages
        .iter()
        .find(|message| message.create_operation_id == member_sent.operation_id)
        .expect("member's message is still present");
    assert_eq!(deleted.content, ScopedMessageContent::Deleted);
}

/// ADR 0055 plan slice S21: a plain member -- default permissions only,
/// per `super::authoring::DEFAULT_MEMBER_PERMISSIONS` -- holds neither
/// authorship of the owner's message nor `DELETE_OTHERS_MESSAGES`, so a
/// delete attempt against it is refused.
#[test]
fn member_cannot_delete_owners_message() {
    let owner = TestAccount::create("s21-owner-5");
    let member = TestAccount::create("s21-member-5");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let owner_account = owner.account_id();

    let owner_sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "owner's message",
            5_000,
        )
        .unwrap();

    let owner_grant_id = channel_grant_id(&owner, room_id, channel_id, owner_account);
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_grant_id,
    );

    let error = member
        .app
        .scoped_rooms()
        .delete_message(
            member.device(),
            room_id,
            channel_id,
            owner_sent.operation_id,
            5_100,
        )
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::MessageDeletePermissionDenied)
        ),
        "expected MessageDeletePermissionDenied, got {error:?}"
    );
}

/// ADR 0055 plan slice S21: delete beats edit unconditionally. An edit
/// authored after the message is already tombstoned is refused, and the
/// message keeps reading as deleted -- the failed edit attempt leaves no
/// trace in the projection.
#[test]
fn edit_after_delete_is_refused_and_message_still_reads_deleted() {
    let owner = TestAccount::create("s21-owner-6");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "will be deleted",
            1_100,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            1_200,
        )
        .unwrap();

    let error = owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            "too late",
            1_300,
        )
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::MessageAlreadyDeleted)
        ),
        "expected MessageAlreadyDeleted, got {error:?}"
    );

    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].content, ScopedMessageContent::Deleted);
    assert!(!page.messages[0].edited);
}
