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
    room_operation::RoomOperationKind,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedRoomError, authoring,
    projection::{ScopedMessageContent, ScopedMessagePageRequest, ScopedProjectionError},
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
