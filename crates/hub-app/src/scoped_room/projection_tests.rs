//! In-process tests for ADR 0055 plan slice S7 (first half): scoped message
//! projection and query over state two or three [`HubApp`] instances build
//! purely through [`super::ScopedRoomUseCases`] (S6 authoring) and
//! [`super::ScopedRoomUseCases::import_operations`] -- exactly [`super::tests`]'s
//! own pattern, copied here rather than shared across the two (sibling,
//! independent) test modules. No network session is started anywhere in
//! this file.

use std::sync::Arc;

use hub_core::{
    bounded::BoundedBytes,
    channel_object::{
        ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_channel_object_commitment_digest,
    },
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationKind, decode_scoped_channel_publication,
    },
    codec::encode_canonical_body,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_category::{RoomCategoryIdBody, derive_room_category_id},
    room_operation::RoomOperationKind,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::{
    LocalIdentity, RoomScopedAdmissionObject, RoomScopedIndexDelta, RoomScopedIndexTable,
    content_key,
};
use tokio::sync::broadcast::error::TryRecvError;

use crate::{HubApp, InitialVaultProtector, StateInvalidationScope, UnlockedLocalDevice};

use super::{
    ScopedChannelNeighbors, ScopedRoomError, authoring, governance, index,
    projection::{
        MAX_SCOPED_CHANNEL_UNREAD_COUNT, ScopedMessageAfterCursor, ScopedMessageContent,
        ScopedMessageCursor, ScopedMessagePageRequest, ScopedProjectionError,
    },
    read_marker::ScopedReadMarkerError,
};

mod dashboard_tests;
mod future_dated_tests;
mod lane_floor_tests;
mod space_read_tests;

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
/// as a channel-access-granted member, hands `member` the channel and the
/// owner's writer lane, which carries its key (ADR 0055 plan slice S46a),
/// and opens both devices' writer lanes -- the exact S6 sequence
/// `super::tests::invitee_joins_and_both_exchange_text` already exercises,
/// factored out so every multi-account test below does not repeat it.
/// Consumes `base_ms .. base_ms + 65`; callers pick their own `now_ms`
/// values above that.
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
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 50,
        )
        .unwrap();

    let owner_lane = authoring::writer_scope(
        room_id,
        channel_id,
        owner.account_id(),
        space.genesis_operation_id,
    );
    for scope in [authoring::channel_scope(room_id, channel_id), owner_lane] {
        let report = member
            .app
            .scoped_rooms()
            .import_operations(
                room_id,
                authoring::fetch_scope_operations(owner.app.store(), scope).unwrap(),
                Vec::new(),
            )
            .unwrap();
        assert!(
            report.rejected.is_empty(),
            "channel import rejected: {report:?}"
        );
    }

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

/// The membership incarnation `subject_account_id` writes under in
/// `channel_id` -- its writer lane there (ADR 0055 plan slice S34b) -- read
/// back out of `account`'s own folded state.
fn channel_lane(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject_account_id: AccountId,
) -> RoomOperationId {
    let state = governance::state(&account.app, room_id).expect("read the Space's governance");
    state
        .channel_lane_basis(channel_id, subject_account_id)
        .expect("account holds access to the channel")
}

/// Moves one author's complete writer lane (its `OPENED` control operation
/// plus every message so far) from `from_app` to `to_app`, along with every
/// message's channel object. Mirrors `super::tests::move_message`,
/// generalised to move a whole lane at once, with every key its author
/// sealed there (ADR 0055 plan slice S46a).
fn move_writer_lane(
    from_app: &Arc<HubApp>,
    to_app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    lane: RoomOperationId,
) {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, lane);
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
        .import_operations(room_id, lane_ops, objects)
        .expect("import writer lane");
    assert!(report.rejected.is_empty(), "lane rejected: {report:?}");
}

/// Real foreign author for unread-positive fixtures; identity is never relabelled.
/// Reuses existing admitted Space membership/grants, signed lanes and encrypted objects.
fn import_foreign_unread_fixture(
    reader: &TestAccount,
    foreign: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    assert_ne!(
        reader.account_id(),
        foreign.account_id(),
        "unread fixture needs an independent author"
    );
    let lane = channel_lane(reader, room_id, channel_id, foreign.account_id());
    let writer = authoring::writer_scope(room_id, channel_id, foreign.account_id(), lane);
    let mut operations = authoring::fetch_scope_operations(foreign.app.store(), writer)
        .expect("read the genuine foreign writer lane");
    operations.sort_by_key(|operation| {
        (
            operation.unsigned.id_body.author_seq,
            operation.unsigned.operation_id,
        )
    });
    // At most one object per operation: 1,024 operations +1,024 objects
    // remain below the existing 10,000 item admission bound. Keep all5,000
    // source messages and the original page20/marker4950/unread49 assertions.
    for chunk in operations.chunks(1024) {
        let mut objects = Vec::new();
        for operation in chunk {
            if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
                continue;
            }
            let publication =
                decode_scoped_channel_publication(operation).expect("decode foreign publication");
            let object_id = derive_channel_object_commitment_digest(&publication.commitment)
                .expect("foreign object id");
            if let Some(object) = foreign
                .app
                .store()
                .room_scoped_object(object_id)
                .expect("foreign object")
            {
                objects.push(object);
            }
        }
        let expected = chunk
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect::<Vec<_>>();
        assert!(chunk.len() + objects.len() <= authoring::SCOPED_ROOM_WORK_LIMIT as usize);
        let report = reader
            .app
            .scoped_rooms()
            .import_operations(room_id, chunk.to_vec(), objects)
            .expect("import a bounded foreign lane chunk");
        assert!(
            report.rejected.is_empty(),
            "foreign chunk rejected: {report:?}"
        );
        assert!(
            report.pending.is_empty(),
            "foreign fixture must be admitted, not merely unrejected: {report:?}"
        );
        assert!(
            expected
                .iter()
                .all(|operation| report.admitted.contains(operation)),
            "foreign chunk admission incomplete: {report:?}"
        );
    }
}

#[test]
fn messages_are_ordered_by_time_then_operation_id() {
    let owner = TestAccount::create("s7-owner-1");
    let member = TestAccount::create("s7-member-1");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let member_account = member.account_id();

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

    let member_lane = channel_lane(&owner, room_id, channel_id, member_account);
    move_writer_lane(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_lane,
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

    let owner_lane = channel_lane(&owner, room_id, channel_id, owner_account);
    let member_lane = channel_lane(&owner, room_id, channel_id, member_account);
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
    );
    move_writer_lane(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_lane,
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
            ScopedMessageContent::Available {
                text: Some("hi from owner".to_string()),
                attachments: Vec::new(),
                gif: None,
                gif_invalid: false,
                sticker: None,
            }
        );
        let member_message = page
            .messages
            .iter()
            .find(|message| message.create_operation_id == member_sent.operation_id)
            .expect("member message present");
        assert_eq!(
            member_message.content,
            ScopedMessageContent::Available {
                text: Some("hi from member".to_string()),
                attachments: Vec::new(),
                gif: None,
                gif_invalid: false,
                sticker: None,
            }
        );
    }
}

/// A member holding access to a channel but no sealed key of its epoch
/// reads the owner's message as key-pending: the owner sends before
/// `member` joins, after the channel's creation sealed its key, and nothing
/// seals it to `member` since (ADR 0055 plan slice S46a: the owner's lane
/// carries no key of `member`'s). An owner's send after the join would seal
/// it the key first (`epoch_rotation`'s reseal).
#[test]
fn message_without_epoch_key_is_key_pending() {
    let owner = TestAccount::create("s7-owner-3");
    let member = TestAccount::create("s7-member-3");
    let owner_account = owner.account_id();
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    let sent = rooms
        .send_text(owner.device(), room_id, channel_id, "no grant yet", 1_015)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .register_account_authority(rooms.local_account_authority(room_id).unwrap());
    rooms.register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let ticket = rooms
        .invite(owner.device(), room_id, member.account_id(), 1_020)
        .unwrap();
    let space_ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_030)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_040)
        .unwrap();
    let report = rooms
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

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
        )
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    let owner_lane = channel_lane(&owner, room_id, channel_id, owner_account);
    // Move the operation and its encrypted object; no key of the member's
    // rides the lane.
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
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

/// SPC-02: a member's device that has not completed an opening exchange in the Space yet does
/// not know a private channel's scope or its own grant. The read says it is catching up, not
/// that the member cannot access the channel.
#[test]
fn a_member_device_without_an_exchange_catches_up_on_a_channel_it_cannot_read() {
    let owner = TestAccount::create("spc02-fresh-owner");
    let member = TestAccount::create("spc02-fresh-member");
    let (room_id, _membership) = setup_space_membership(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "private", 1_100)
        .unwrap();
    assert!(!member.app.scoped_room_runtime.room_exchanged(room_id));

    let error = member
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
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedProjectionError::Room(ScopedRoomError::ChannelCatchingUp {
                room_id: named,
                channel_id: named_channel,
            }) if named == room_id && named_channel == channel_id
        ),
        "expected catching up, got {error:?}"
    );
}

/// SPC-02: once one opening exchange completed in the Space since the process started, the same
/// channel is a real refusal again.
#[test]
fn after_an_exchange_the_same_channel_is_no_access() {
    let owner = TestAccount::create("spc02-exchanged-owner");
    let member = TestAccount::create("spc02-exchanged-member");
    let (room_id, _membership) = setup_space_membership(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "private", 1_100)
        .unwrap();
    member.app.scoped_room_runtime.note_room_exchanged(room_id);

    let error = member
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
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedProjectionError::Room(ScopedRoomError::NoChannelAccess {
                room_id: named,
                channel_id: named_channel,
                ..
            }) if named == room_id && named_channel == channel_id
        ),
        "expected no access, got {error:?}"
    );
}

/// SPC-02: a non-member never catches up: the channel read keeps today's refusal, and the
/// Space-level surfaces keep their `scoped_not_member` path.
#[test]
fn a_non_member_never_catches_up() {
    let owner = TestAccount::create("spc02-outsider-owner");
    let outsider = TestAccount::create("spc02-outsider");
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
    assert!(!outsider.app.scoped_room_runtime.room_exchanged(room_id));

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
    assert!(
        matches!(
            error,
            ScopedProjectionError::Room(ScopedRoomError::NoChannelAccess { .. })
        ),
        "expected no access, got {error:?}"
    );
    let error = outsider
        .app
        .scoped_rooms()
        .space_members(room_id)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedProjectionError::Room(ScopedRoomError::NotSpaceMember { .. })
        ),
        "expected not a member, got {error:?}"
    );
}

/// SPC-02: a member with access reads normally before any exchange; only the refusal changes.
#[test]
fn a_member_with_access_reads_before_any_exchange() {
    let owner = TestAccount::create("spc02-access-owner");
    let member = TestAccount::create("spc02-access-member");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    assert!(!member.app.scoped_room_runtime.room_exchanged(room_id));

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
        .expect("a member with access reads before any exchange");
    assert!(page.messages.is_empty());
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
    assert!(!channel_summary.is_private);
    assert_eq!(channel_summary.mode, RoomChannelAccessMode::READ_WRITE);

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
    let foreign =
        TestAccount::create("c10-foreign-mark_channel_read_stores_reads_back_and_never_regresses");
    let (room_id, channel_id) = setup_shared_channel(&owner, &foreign, 1_000);

    assert!(
        owner
            .app
            .scoped_rooms()
            .channel_read_marker(room_id, channel_id)
            .unwrap()
            .is_none()
    );

    let first = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "one", 2_000)
        .unwrap();
    let second = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "two", 2_010)
        .unwrap();
    let third = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "three", 2_020)
        .unwrap();

    import_foreign_unread_fixture(&owner, &foreign, room_id, channel_id);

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

/// ADR 0055 plan slice S18, MC3 F1-c: `mark_channel_read` publishes
/// `SpaceList` alone -- the caller that marked the channel updates its own
/// unread count, and nothing the channel or Space scopes stand for moved --
/// and only when the call actually advances the marker -- mirroring
/// `mark_channel_read_stores_reads_back_and_never_regresses`'s own
/// advance/regress/idempotent sequence, with an invalidation subscription
/// added to check each step's publish (or deliberate non-publish).
#[test]
fn mark_channel_read_publishes_invalidation_only_when_marker_advances() {
    let owner = TestAccount::create("s18-owner-5");
    let owner_account = owner.account_id();
    let foreign = TestAccount::create(
        "c10-foreign-mark_channel_read_publishes_invalidation_only_when_marker_advances",
    );
    let (room_id, channel_id) = setup_shared_channel(&owner, &foreign, 1_000);

    let first = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "one", 2_000)
        .unwrap();
    let second = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "two", 2_010)
        .unwrap();

    import_foreign_unread_fixture(&owner, &foreign, room_id, channel_id);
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
            StateInvalidationScope::SpaceDashboard { room_id }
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
    let foreign = TestAccount::create("c10-foreign-channel_unread_count_reflects_read_marker");
    let (room_id, channel_id) = setup_shared_channel(&owner, &foreign, 1_000);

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

    let first = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "one", 2_000)
        .unwrap();
    foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "two", 2_010)
        .unwrap();
    let third = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "three", 2_020)
        .unwrap();

    import_foreign_unread_fixture(&owner, &foreign, room_id, channel_id);
    // No marker yet: every admitted foreign message counts as unread.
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
    let foreign = TestAccount::create("c10-foreign-channel_unread_count_saturates_at_cap");
    // A burst past the rate limit on purpose; the pacing rules have tests of their own.
    for account in [&owner, &foreign] {
        account.app.scoped_room_runtime.index_knobs().pace_freely();
    }
    let (room_id, channel_id) = setup_shared_channel(&owner, &foreign, 1_000);

    let over_cap = u64::from(MAX_SCOPED_CHANNEL_UNREAD_COUNT) + 5;
    for index in 0..over_cap {
        foreign
            .app
            .scoped_rooms()
            .send_text(
                foreign.device(),
                room_id,
                channel_id,
                &format!("message {index}"),
                2_000 + index,
            )
            .unwrap();
    }

    import_foreign_unread_fixture(&owner, &foreign, room_id, channel_id);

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

/// The O(page) read guard (S46e's own brief, item 4): a page read and an
/// unread-badge read on a channel of 5,000 messages touch only the newest
/// window each actually needs, never the rest of the channel -- proved
/// without timing or any production instrumentation. Every content row at
/// or before the read marker is overwritten with bytes no `ContentRow` ever
/// decodes from, leaving only the 49 messages after it valid; either read
/// straying into that history would hit one of them and fail loudly instead
/// of silently reading the whole channel.
#[test]
fn page_and_badge_reads_never_touch_history_before_their_window() {
    let owner = TestAccount::create("s46e2-o-page-owner");
    let foreign = TestAccount::create(
        "c10-foreign-page_and_badge_reads_never_touch_history_before_their_window",
    );
    // A burst past the rate limit on purpose; the pacing rules have tests of their own.
    for account in [&owner, &foreign] {
        account.app.scoped_room_runtime.index_knobs().pace_freely();
    }
    let (room_id, channel_id) = setup_shared_channel(&owner, &foreign, 1_000);
    let rooms = owner.app.scoped_rooms();

    const TOTAL: u64 = 5_000;
    const MARKER_INDEX: u64 = 4_950;
    let mut operation_ids = Vec::with_capacity(TOTAL as usize);
    for index in 0..TOTAL {
        let sent = foreign
            .app
            .scoped_rooms()
            .send_text(
                foreign.device(),
                room_id,
                channel_id,
                &format!("message {index}"),
                2_000 + index,
            )
            .unwrap();
        operation_ids.push(sent.operation_id);
    }
    import_foreign_unread_fixture(&owner, &foreign, room_id, channel_id);
    let marker_operation_id = operation_ids[MARKER_INDEX as usize];
    rooms
        .mark_channel_read(room_id, channel_id, marker_operation_id)
        .expect("mark read up to the boundary");

    // Drain the lazy decrypt worker's own backlog first: `messages`/`channels`
    // each run at most one bounded chunk of it (never the whole queue) as a
    // deliberate side effect, oldest-queued item first -- a legitimate,
    // fixed-size cost unrelated to the page/badge's own windowing, but one
    // that would otherwise open exactly the old rows below poisoned next,
    // for a reason that has nothing to do with what this test proves.
    let mut emptied = false;
    for _ in 0..(TOTAL / 100 + 10) {
        let chunk = rooms
            .run_decrypt_chunk(owner.device(), room_id)
            .expect("drain the decrypt worker's backlog");
        if chunk.emptied {
            emptied = true;
            break;
        }
    }
    assert!(emptied, "the decrypt worker's backlog never emptied");

    // Overwrite every content row at or before the marker with bytes no
    // `ContentRow` ever decodes from.
    let mut delta = RoomScopedIndexDelta::default();
    for operation_id in &operation_ids[..=(MARKER_INDEX as usize)] {
        delta.put(
            RoomScopedIndexTable::Content,
            &content_key(*operation_id),
            &[0xFF],
        );
    }
    owner
        .app
        .store()
        .commit_room_scoped_index(&delta)
        .expect("poison the untouched history");

    let page = rooms
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 20,
            },
        )
        .expect("a page read must never touch history before its window");
    assert_eq!(page.messages.len(), 20);
    assert!(
        page.messages
            .iter()
            .all(|message| message.author_account_id == foreign.account_id())
    );
    assert_eq!(
        page.messages[0].create_operation_id,
        *operation_ids.last().unwrap()
    );

    let unread_count = rooms
        .channels(room_id)
        .expect("a badge read must never touch history before its window")
        .into_iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("channel listed")
        .unread_count;
    assert_eq!(
        unread_count,
        u32::try_from(TOTAL - MARKER_INDEX - 1).unwrap()
    );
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
    // Each channel: CHANNEL_CREATED, the owner's own self-grant, the grant to
    // everyone, the placement at the end of the uncategorised channels (test
    // round 1, backlog item D) and its initial epoch announcement (five, from
    // `create_channel`, whose sealed key rides the owner's writer lane since
    // ADR 0055 plan slice S46a), plus exactly one CHANNEL_PLACEMENT_SET from
    // its own `move_channel` call.
    assert_eq!(ops_for(channel_a).len(), 6);
    assert_eq!(ops_for(channel_b).len(), 6);
    assert_eq!(ops_for(channel_c).len(), 6);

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
    // One more CHANNEL_PLACEMENT_SET.
    assert_eq!(ops_for(channel_b).len(), 7);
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
        ScopedMessageContent::Available {
            text: Some("v1".to_string()),
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
        }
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
            &[],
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
        ScopedMessageContent::Available {
            text: Some("v2".to_string()),
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
        }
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
            &[],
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
        ScopedMessageContent::Available {
            text: Some("v3".to_string()),
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
        },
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

    let owner_lane = channel_lane(&owner, room_id, channel_id, owner_account);
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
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
            &[],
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
        ScopedMessageContent::Available {
            text: Some("gone soon".to_string()),
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
        }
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
/// (every assignable bit, per `hub_room::GovernanceState::permission_of`)
/// and can delete a member's message, written through the owner's own
/// writer lane (never the member's) -- and the deletion shows up in the
/// owner's own projection exactly like a self-delete does.
#[test]
fn owner_deletes_members_message() {
    let owner = TestAccount::create("s21-owner-4");
    let member = TestAccount::create("s21-member-4");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let member_account = member.account_id();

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

    let member_lane = channel_lane(&owner, room_id, channel_id, member_account);
    move_writer_lane(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_lane,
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

/// Admits `joiner` into the Space [`setup_shared_channel`] built as one more
/// member holding access to `channel_id`: `joiner` and each of `owner` and
/// `others` register one another's account authority, `owner` invites and
/// admits `joiner` and grants it the channel, and `joiner` imports the
/// owner's Space and channel scopes. Consumes `base_ms ..= base_ms + 30`.
fn admit_to_shared_channel(
    owner: &TestAccount,
    others: &[&TestAccount],
    joiner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    base_ms: u64,
) {
    let joiner_rooms = joiner.app.scoped_rooms();
    for other in others.iter().copied().chain([owner]) {
        let other_rooms = other.app.scoped_rooms();
        let joiner_authority = joiner_rooms.local_account_authority(room_id).unwrap();
        other_rooms.register_account_authority(joiner_authority);
        let other_authority = other_rooms.local_account_authority(room_id).unwrap();
        joiner_rooms.register_account_authority(other_authority);
    }
    let owner_rooms = owner.app.scoped_rooms();
    let ticket = owner_rooms
        .invite(owner.device(), room_id, joiner.account_id(), base_ms)
        .unwrap();
    let import_from_owner = |scope| {
        let report = joiner_rooms
            .import_operations(
                room_id,
                authoring::fetch_scope_operations(owner.app.store(), scope).unwrap(),
                Vec::new(),
            )
            .unwrap();
        assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    };
    import_from_owner(authoring::space_scope(room_id));
    let request = joiner_rooms
        .request_join(joiner.device(), &ticket, base_ms + 10)
        .unwrap();
    let accept_op = joiner_rooms
        .accept_join(joiner.device(), &ticket, request, base_ms + 20)
        .unwrap();
    let report = owner_rooms
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
    owner_rooms
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: joiner.account_id(),
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 30,
        )
        .unwrap();
    import_from_owner(authoring::space_scope(room_id));
    import_from_owner(authoring::channel_scope(room_id, channel_id));
    // The joiner's key rides the owner's lane (ADR 0055 plan slice S46a).
    let owner_lane = channel_lane(owner, room_id, channel_id, owner.account_id());
    import_from_owner(authoring::writer_scope(
        room_id,
        channel_id,
        owner.account_id(),
        owner_lane,
    ));
}

/// What `account`'s own projection of `channel_id` shows for the message
/// `create_operation_id` founded.
fn message_content(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> ScopedMessageContent {
    account
        .app
        .scoped_rooms()
        .messages(
            account.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap()
        .messages
        .into_iter()
        .find(|message| message.create_operation_id == create_operation_id)
        .expect("the message is listed")
        .content
}

/// ADR 0055 plan slice S34b: a moderator's tombstone lives in its own
/// writer lane, never in the lane of the message it deletes, so a device
/// that admitted the message in an earlier batch must fold the message's
/// lane with the tombstone when the tombstone's lane arrives on its own. The
/// owner deletes MEMBER's message, and a third member's device, which
/// already shows it, admits the owner's lane -- tombstone and all, nothing
/// left pending -- and shows the message deleted.
#[test]
fn a_tombstone_in_another_lane_deletes_the_message_on_a_third_device() {
    let owner = TestAccount::create("s34b-owner-1");
    let member = TestAccount::create("s34b-member-1");
    let third = TestAccount::create("s34b-third-1");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    admit_to_shared_channel(&owner, &[&member], &third, room_id, channel_id, 2_000);
    let owner_account = owner.account_id();
    let member_account = member.account_id();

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
    let member_lane = channel_lane(&owner, room_id, channel_id, member_account);
    move_writer_lane(
        &member.app,
        &third.app,
        room_id,
        channel_id,
        member_account,
        member_lane,
    );
    assert!(matches!(
        message_content(&third, room_id, channel_id, member_sent.operation_id),
        ScopedMessageContent::Available { .. }
    ));

    move_writer_lane(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_lane,
    );
    let tombstone_id = owner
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

    let owner_lane = channel_lane(&owner, room_id, channel_id, owner_account);
    let owner_writer = authoring::writer_scope(room_id, channel_id, owner_account, owner_lane);
    let owner_lane_ops =
        authoring::fetch_scope_operations(owner.app.store(), owner_writer).unwrap();
    let report = third
        .app
        .scoped_rooms()
        .import_operations(room_id, owner_lane_ops, Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    assert!(report.admitted.contains(&tombstone_id), "{report:?}");
    assert_eq!(
        message_content(&third, room_id, channel_id, member_sent.operation_id),
        ScopedMessageContent::Deleted
    );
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

    let owner_lane = channel_lane(&owner, room_id, channel_id, owner_account);
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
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

/// ADR 0055 plan slice S21, split by S28b: delete beats edit
/// unconditionally. `edit_text` refuses to author an edit of a message this
/// device already reads as deleted -- its own user-facing rule,
/// [`ScopedRoomError::MessageAlreadyDeleted`] -- while the reducer itself
/// admits such an edit (its fold must not depend on whether the tombstone
/// arrived first): one built by hand is admitted and becomes the message's
/// current edit, and the message keeps reading as deleted either way.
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
            &[],
            1_300,
        )
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::MessageAlreadyDeleted { operation_id, .. }
                if operation_id == sent.operation_id
        ),
        "expected MessageAlreadyDeleted, got {error:?}"
    );
    let read_page = || {
        owner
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
            .unwrap()
    };
    let page = read_page();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].content, ScopedMessageContent::Deleted);
    assert!(!page.messages[0].edited);

    let (edit, object) =
        build_edit_bypassing_edit_text(&owner, room_id, channel_id, sent.operation_id, 1_400);
    let edit_id = edit.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![edit], vec![object])
        .unwrap();
    assert!(
        report.admitted.contains(&edit_id),
        "the reducer admits an edit of a deleted message: {report:?}"
    );
    let state = authoring::fetch_channel_content_state(&owner.app, room_id, channel_id).unwrap();
    assert!(state.is_message_deleted(sent.operation_id));
    assert_eq!(state.message_edit(sent.operation_id), Some(edit_id));

    let page = read_page();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].content, ScopedMessageContent::Deleted);
    assert!(!page.messages[0].edited);
}

/// Builds (but does not admit) a `MESSAGE_EDITED` publication revising
/// `create_operation_id` in `owner`'s own writer lane, exactly the shape
/// [`super::ScopedRoomUseCases::edit_text`] authors, but without that
/// method's own refusal of an already-deleted message (ADR 0055 plan slice
/// S28b) -- so a test can hand the reducer an edit that arrives after a
/// tombstone. Author step computed fresh, as for
/// [`build_message_with_raw_plaintext`]; the object is sealed with a plain,
/// freshly drawn key, as for [`build_attachment_origin`], since a deleted
/// message's content is never opened, but the publication still binds the
/// channel's current epoch, as admission requires (ADR 0055 plan slice
/// S32).
fn build_edit_bypassing_edit_text(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    now_ms: u64,
) -> (SignedRoomScopedOperation, RoomScopedAdmissionObject) {
    let local_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let account_id = local_authority.account_id();
    let manifest_id = local_authority.current_manifest().manifest_id;
    let lane = channel_lane(owner, room_id, channel_id, account_id);
    let message = owner
        .app
        .scoped_rooms()
        .indexed_message(room_id, channel_id, create_operation_id)
        .unwrap()
        .expect("the create is admitted")
        .identity;
    let epoch_id = owner
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .unwrap()
        .expect("channel has an admitted epoch");

    let writer = authoring::writer_scope(room_id, channel_id, account_id, lane);
    let (author_seq, previous) = authoring::next_author_step(
        owner.app.store(),
        writer,
        account_id,
        owner.device().device_id(),
        owner.device().generation(),
    )
    .unwrap();
    let causal_parents =
        authoring::causal_parents_excluding(owner.app.store(), writer, previous).unwrap();
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: account_id,
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
        object_nonce: [23; 32],
        message: Some(message),
    };
    let mut entropy = OsEntropy;
    let encrypted = hub_crypto::encrypt_channel_object(&identity, b"edited late", &mut entropy)
        .expect("encrypt the late edit's object");

    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_EDITED,
        commitment: encrypted.commitment.clone(),
        original_create_operation_id: Some(create_operation_id),
        epoch_id,
    };
    let authority = authoring::writer_authority(room_id, channel_id, lane).unwrap();
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: account_id,
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
        author_manifest_id: manifest_id,
        author_seq,
        previous_operation_id: previous,
        causal_parents,
        authority,
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(encode_canonical_body(&publication).unwrap()).unwrap(),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).unwrap();
    let signed = owner
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .unwrap();
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment,
        ciphertext: encrypted.ciphertext,
    };
    (signed, object)
}

/// Builds (but does not admit) one `MESSAGE_CREATED` operation in `owner`'s
/// own writer lane for `channel_id`, whose channel object is
/// `raw_plaintext` encrypted exactly as [`super::ScopedRoomUseCases::send_text`]
/// would -- same real channel-access grant, same current channel epoch key
/// -- except `send_text` itself always frames its plaintext as a
/// `hub_core::channel_message_payload::ChannelMessagePayload` first and this
/// helper never does, so a caller can hand it bytes a reader will fail to
/// decode as that payload (ADR 0055 plan slice S23) -- otherwise
/// unreachable through this crate's own honest authoring surface, since
/// `channel_message_payload` (`mod.rs`) is the only place `send_text`/
/// `edit_text` build one, and it always builds a well-formed payload.
///
/// Similar in spirit to `super::tests::build_bogus_message` (build a
/// candidate operation directly, bypassing `send_text`, for a scenario that
/// method's own honest authoring cannot produce), but this operation's
/// grant is genuinely `owner`'s own -- so admission accepts it, unlike that
/// helper's deliberately mismatched grant -- and its author step is
/// computed fresh (`authoring::next_author_step`/`causal_parents_excluding`)
/// rather than hardcoded, since unlike that helper's own untouched forged
/// lane, `owner`'s writer lane here may already hold a
/// `WRITER_LANE_OPENED` control operation. The point of this helper is a
/// malformed *payload* inside an otherwise entirely legitimate, authorized
/// message, never a rejected operation.
fn build_message_with_raw_plaintext(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    raw_plaintext: &[u8],
    now_ms: u64,
) -> (SignedRoomScopedOperation, RoomScopedAdmissionObject) {
    let local_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let account_id = local_authority.account_id();
    let manifest_id = local_authority.current_manifest().manifest_id;
    let lane = channel_lane(owner, room_id, channel_id, account_id);
    let epoch_id = owner
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .unwrap()
        .expect("channel has an admitted epoch");
    let epoch_key = owner
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, channel_id, owner.device(), epoch_id)
        .unwrap()
        .expect("owner resolves its own freshly granted epoch key");

    let writer = authoring::writer_scope(room_id, channel_id, account_id, lane);
    // Computed fresh, never hardcoded to `author_seq: 1` the way
    // `super::tests::build_bogus_message` can: that helper's own writer-lane
    // scope is never touched before it runs, but `owner`'s writer lane here
    // may already hold its own `WRITER_LANE_OPENED` control operation (from
    // `setup_owned_channel`/`ensure_writer_lane`), which would already
    // occupy `author_seq: 1` -- this must be whatever step genuinely comes
    // next in this exact scope, the same derivation `send_text` itself
    // uses.
    let (author_seq, previous) = authoring::next_author_step(
        owner.app.store(),
        writer,
        account_id,
        owner.device().device_id(),
        owner.device().generation(),
    )
    .unwrap();
    let causal_parents =
        authoring::causal_parents_excluding(owner.app.store(), writer, previous).unwrap();
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: account_id,
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
        object_nonce: [21; 32],
        message: Some(RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            author_account_id: account_id,
            nonce: [22; 32],
        }),
    };
    let mut entropy = OsEntropy;
    let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
        &epoch_key,
        &identity,
        raw_plaintext,
        &mut entropy,
    )
    .expect("encrypt deliberately malformed plaintext");

    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_CREATED,
        commitment: encrypted.commitment.clone(),
        original_create_operation_id: None,
        epoch_id,
    };
    let authority = authoring::writer_authority(room_id, channel_id, lane).unwrap();
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: account_id,
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
        author_manifest_id: manifest_id,
        author_seq,
        previous_operation_id: previous,
        causal_parents,
        authority,
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(encode_canonical_body(&publication).unwrap()).unwrap(),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).unwrap();
    let signed = owner
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .unwrap();
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment,
        ciphertext: encrypted.ciphertext,
    };
    (signed, object)
}

/// ADR 0055 plan slice S23, owner decision 21: a member is authorized to
/// publish a `MESSAGE_CREATED` object at all -- admission never decrypts one
/// to check what is inside -- so nothing about the framed-payload switch
/// stops a signed, admitted message from decrypting to bytes that do not
/// parse as a `ChannelMessagePayload`. That must not fail
/// [`super::ScopedRoomUseCases::messages`]'s whole page; it must show as
/// [`ScopedMessageContent::Malformed`] instead, exactly like every other
/// non-`Available` content state this module already reports rather than
/// erroring on.
#[test]
fn message_with_malformed_payload_is_shown_as_malformed() {
    let owner = TestAccount::create("s23b1-owner-3");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    let (signed, object) = build_message_with_raw_plaintext(
        &owner,
        room_id,
        channel_id,
        b"not a channel message payload",
        1_100,
    );
    let operation_id = signed.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![signed], vec![object])
        .unwrap();
    assert!(
        report.admitted.contains(&operation_id),
        "a malformed payload lives inside an otherwise legitimate, authorized message, \
         so admission itself must still accept it: {report:?}"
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
    assert_eq!(page.messages.len(), 1, "{page:?}");
    assert_eq!(page.messages[0].create_operation_id, operation_id);
    assert_eq!(page.messages[0].content, ScopedMessageContent::Malformed);
}

/// Forward behaviour (item 5): a message whose payload holds a critical field this build does
/// not know is a newer Yappers' message, not a broken one: it is kept as admitted and shows as
/// "needs a newer version", never as malformed and never as an error for the page.
#[test]
fn message_with_an_unknown_critical_field_needs_a_newer_version() {
    let owner = TestAccount::create("forward-owner-1");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let payload = hub_core::channel_message_payload::ChannelMessagePayload {
        version: WireVersion::new(),
        text: Some(
            hub_core::channel_message_payload::ChannelMessageText::new("hi".to_owned()).unwrap(),
        ),
        attachments: Default::default(),
        ext: Default::default(),
    };
    let mut plaintext = hub_core::codec::encode_canonical_body(&payload).unwrap();
    // A region holding field 25 (odd: critical), which no 0.0.2 build knows.
    plaintext.extend_from_slice(&[3, 25, 1, 0]);
    let (signed, object) =
        build_message_with_raw_plaintext(&owner, room_id, channel_id, &plaintext, 1_100);
    let operation_id = signed.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![signed], vec![object])
        .unwrap();
    assert!(report.admitted.contains(&operation_id), "{report:?}");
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
    assert_eq!(page.messages.len(), 1, "{page:?}");
    assert_eq!(page.messages[0].create_operation_id, operation_id);
    assert_eq!(
        page.messages[0].content,
        ScopedMessageContent::NeedsNewerVersion
    );
}

/// Builds (but does not admit) one `ATTACHMENT` publication in `owner`'s
/// own writer lane for `channel_id`: an attachment's own immutable origin
/// publication (ADR 0055 plan slice S23, owner decision 21), admitted on
/// exactly the same terms as a `MESSAGE_CREATED`
/// (`hub_room::scoped_space::authorize_attachment`). In the spirit of
/// [`build_message_with_raw_plaintext`] (real grant, author step computed
/// fresh via `authoring::next_author_step`/`causal_parents_excluding`
/// rather than hardcoded), but this object's identity carries
/// `ChannelObjectKind::ATTACHMENT` and `message: None` -- the only shape
/// `ChannelObjectIdentity::validate_shape` accepts for that kind -- and its
/// publication carries `ChannelPublicationKind::ATTACHMENT` rather than
/// `MESSAGE_CREATED`. Encrypted with a plain, freshly drawn key
/// (`hub_crypto::encrypt_channel_object`) rather than the channel's epoch
/// key: nothing anywhere ever decrypts this object in this file's own
/// tests -- an attachment origin is never itself a message to read (see
/// [`super::projection::ScopedRoomUseCases::channel_message_operations`]'s
/// own "Creates only" doc) -- so which key sealed it is irrelevant here.
/// Its publication still binds the channel's current epoch, as admission
/// requires (ADR 0055 plan slice S32).
fn build_attachment_origin(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    now_ms: u64,
) -> (SignedRoomScopedOperation, RoomScopedAdmissionObject) {
    let local_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let account_id = local_authority.account_id();
    let manifest_id = local_authority.current_manifest().manifest_id;
    let lane = channel_lane(owner, room_id, channel_id, account_id);
    let epoch_id = owner
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .unwrap()
        .expect("channel has an admitted epoch");

    let writer = authoring::writer_scope(room_id, channel_id, account_id, lane);
    let (author_seq, previous) = authoring::next_author_step(
        owner.app.store(),
        writer,
        account_id,
        owner.device().device_id(),
        owner.device().generation(),
    )
    .unwrap();
    let causal_parents =
        authoring::causal_parents_excluding(owner.app.store(), writer, previous).unwrap();
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: ChannelObjectKind::ATTACHMENT,
        author_account_id: account_id,
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
        object_nonce: [41; 32],
        message: None,
    };
    let mut entropy = OsEntropy;
    let encrypted =
        hub_crypto::encrypt_channel_object(&identity, b"attachment bytes", &mut entropy)
            .expect("encrypt attachment origin object");

    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind: ChannelPublicationKind::ATTACHMENT,
        commitment: encrypted.commitment.clone(),
        original_create_operation_id: None,
        epoch_id,
    };
    let authority = authoring::writer_authority(room_id, channel_id, lane).unwrap();
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: account_id,
        author_device_id: owner.device().device_id(),
        author_device_generation: owner.device().generation(),
        author_manifest_id: manifest_id,
        author_seq,
        previous_operation_id: previous,
        causal_parents,
        authority,
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(encode_canonical_body(&publication).unwrap()).unwrap(),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).unwrap();
    let signed = owner
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .unwrap();
    let object = RoomScopedAdmissionObject {
        commitment: encrypted.commitment,
        ciphertext: encrypted.ciphertext,
    };
    (signed, object)
}

/// Regression test for a gap live on master since S23a (698d14ea), closed
/// in this same S23b1 part: an admitted `ATTACHMENT` origin publication is
/// also a `RoomOperationKind::MESSAGE` operation, but
/// `ChannelObjectIdentity::validate_shape`'s own `ATTACHMENT` branch
/// requires `message: None`, always. Before `channel_message_operations`
/// excluded it, [`super::ScopedRoomUseCases::open_scoped_message_view`]
/// still tried to read that (absent) identity for it and failed
/// [`super::ScopedRoomUseCases::messages`]'s *entire* page with
/// `MissingMessageIdentity` -- any channel member, being authorized to
/// publish an attachment origin at all, could break every other member's
/// view of that channel this way.
///
/// Confirms through `ScopedSpaceState::attachment_origin` -- not just the
/// import report -- that the origin was genuinely folded as an admitted
/// `ATTACHMENT` by the reducer, so this test cannot pass merely because
/// [`build_attachment_origin`] happened to build something
/// `import_operations` rejected (which would also, trivially, leave it out
/// of every scan). Also checks [`super::ScopedRoomUseCases::channels`]'s
/// own `unread_count` (backed by the same `channel_message_operations`
/// scan via `channel_unread_count`), so both callers this scan shares stay
/// correct, not only `messages` itself.
#[test]
fn attachment_origin_is_excluded_from_the_message_list() {
    let owner = TestAccount::create("s23b1-owner-4");
    let foreign =
        TestAccount::create("c10-foreign-attachment_origin_is_excluded_from_the_message_list");
    let (room_id, channel_id) = setup_shared_channel(&owner, &foreign, 1_000);

    let first = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "hello", 1_100)
        .unwrap();
    let second = foreign
        .app
        .scoped_rooms()
        .send_text(foreign.device(), room_id, channel_id, "world", 1_110)
        .unwrap();

    import_foreign_unread_fixture(&owner, &foreign, room_id, channel_id);
    let (signed, object) = build_attachment_origin(&foreign, room_id, channel_id, 1_120);
    let attachment_operation_id = signed.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![signed], vec![object])
        .unwrap();
    assert!(
        report.admitted.contains(&attachment_operation_id),
        "the attachment origin itself must be a legitimately admitted \
         operation, not one this test accidentally built as rejected: {report:?}"
    );

    // Genuine admission, re-derived fresh from durable state through the
    // reducer's own accessor -- never trusted from the transient import
    // report alone.
    let state = authoring::fetch_channel_content_state(&owner.app, room_id, channel_id).unwrap();
    assert!(
        state.attachment_origin(attachment_operation_id).is_some(),
        "the reducer must have genuinely folded this as an admitted attachment origin"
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
        .expect("an admitted attachment origin must not fail the whole page");
    assert_eq!(page.messages.len(), 2, "{page:?}");
    assert!(
        page.messages
            .iter()
            .all(|message| message.author_account_id == foreign.account_id())
    );
    let listed_ids: Vec<_> = page
        .messages
        .iter()
        .map(|message| message.create_operation_id)
        .collect();
    assert!(listed_ids.contains(&first.operation_id));
    assert!(listed_ids.contains(&second.operation_id));
    assert!(!listed_ids.contains(&attachment_operation_id));

    let channels = owner.app.scoped_rooms().channels(room_id).unwrap();
    let summary = channels
        .into_iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("channel is listed");
    assert_eq!(
        summary.unread_count, 2,
        "channel_unread_count must not badge the attachment origin as an unread message"
    );
}

/// ADR 0055 plan slice S7b1a: a message cursor survives the byte form the
/// desktop carries across IPC, and nothing but that exact length decodes.
#[test]
fn message_cursor_bytes_round_trip_and_reject_other_lengths() {
    let cursor = ScopedMessageCursor::new(
        0x0102_0304_0506_0708,
        RoomOperationId::from_bytes([0xab; 32]),
    );
    let encoded = cursor.encode();
    assert_eq!(encoded.len(), ScopedMessageCursor::ENCODED_BYTES);
    assert_eq!(encoded[..8], [1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(ScopedMessageCursor::decode(&encoded), Some(cursor));
    assert_eq!(ScopedMessageCursor::decode(&encoded[1..]), None);
    let mut longer = encoded.to_vec();
    longer.push(0);
    assert_eq!(ScopedMessageCursor::decode(&longer), None);
}

/// B5/P2: the after cursor carries the message position and the channel's change counter.
#[test]
fn message_after_cursor_bytes_round_trip_and_reject_other_lengths() {
    let cursor = ScopedMessageAfterCursor::new(
        ScopedMessageCursor::new(
            0x0102_0304_0506_0708,
            RoomOperationId::from_bytes([0xab; 32]),
        ),
        0x0d0e_0f10_1112_1314,
    );
    let encoded = cursor.encode();
    assert_eq!(encoded.len(), ScopedMessageAfterCursor::ENCODED_BYTES);
    assert_eq!(
        &encoded[40..],
        &[0x0d, 0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13, 0x14]
    );
    assert_eq!(ScopedMessageAfterCursor::decode(&encoded), Some(cursor));
    assert_eq!(ScopedMessageAfterCursor::decode(&encoded[1..]), None);
    let mut longer = encoded.to_vec();
    longer.push(0);
    assert_eq!(ScopedMessageAfterCursor::decode(&longer), None);
}

/// ADR 0055 plan slice S7b1a: a private channel (plan slice S34d) created
/// after a member joined reaches that member through
/// `grant_channel_access_to_members` -- exactly once, however often the
/// owner calls it.
#[test]
fn channel_created_after_a_join_is_granted_to_every_member_once() {
    let owner = TestAccount::create("s7b1a-owner");
    let member = TestAccount::create("s7b1a-member");
    let (room_id, membership_operation_id) = setup_space_membership(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room_id, "later", &[], 1_100)
        .unwrap();
    let member_lane = || {
        governance::state(&owner.app, room_id)
            .unwrap()
            .channel_lane_basis(channel_id, member.account_id())
    };
    assert_eq!(
        member_lane(),
        None,
        "a private channel reaches only its own author"
    );

    let granted = owner
        .app
        .scoped_rooms()
        .grant_channel_access_to_members(owner.device(), room_id, channel_id, 1_200)
        .unwrap();
    assert_eq!(granted.len(), 1, "exactly the one member lacked access");
    // ADR 0055 plan slice S34b: the member now writes in the lane of the
    // incarnation its join founded.
    assert_eq!(member_lane(), Some(membership_operation_id));

    let again = owner
        .app
        .scoped_rooms()
        .grant_channel_access_to_members(owner.device(), room_id, channel_id, 1_300)
        .unwrap();
    assert!(again.is_empty(), "a second call finds every member granted");
}

/// ADR 0055 plan slice S46e (design section 3.7, M8; review round 1, M1): the
/// first catch-up on a channel with no read marker yet writes one at the
/// newest listed row, so a device that *synced* a long-lived Space from a
/// sibling starts with a bounded badge rather than every retained message
/// counting as unread -- but only there: `RoomScopedRoomOrigin::Synced`
/// gates it, since a Space this account created here has no such backlog to
/// bound. A create stored only after that catch-up, but whose own position
/// still sorts before the marker (a `TopicPull` or a digest exchange can
/// deliver one late), is exactly the case the old floor-by-author-clock/
/// revision logic missed -- it counts unread here, once, and clears on
/// mark-read like any other.
///
/// Drives `note_channel_caught_up_on_exchange` (the equal-digest trigger
/// `super::sync`'s own `note_topic_exchange` calls, and what a completed
/// `TopicPull` also calls) on the device that created the Space, where the
/// gate must hold; the marker then comes from an explicit read. The Synced
/// side runs end to end over real sessions in `pull_tests` (by digest and by
/// pull) and `same_account_tests` (a sibling device).
#[test]
fn first_catch_up_bounds_the_badge_and_a_late_arrival_counts_once() {
    let owner = TestAccount::create("s46e-m8-owner");
    let foreign = TestAccount::create(
        "c10-foreign-first_catch_up_bounds_the_badge_and_a_late_arrival_counts_once",
    );
    // A burst past the rate limit on purpose; the pacing rules have tests of their own.
    for account in [&owner, &foreign] {
        account.app.scoped_room_runtime.index_knobs().pace_freely();
    }
    let (room_id, channel_id) = setup_shared_channel(&owner, &foreign, 1_000);
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let owner_rooms = owner.app.scoped_rooms();
    let mut newest = None;
    for index in 0..20_u64 {
        let sent = foreign
            .app
            .scoped_rooms()
            .send_text(
                foreign.device(),
                room_id,
                channel_id,
                &format!("message {index}"),
                2_000 + index * 10,
            )
            .unwrap();
        newest = Some(sent.operation_id);
    }
    import_foreign_unread_fixture(&owner, &foreign, room_id, channel_id);
    let newest = newest.expect("twenty messages sent");
    let unread_count = || -> u32 {
        owner_rooms
            .channels(room_id)
            .unwrap()
            .into_iter()
            .find(|summary| summary.channel_id == channel_id)
            .expect("channel listed")
            .unread_count
    };

    // M1: this Space was created on this device, never synced from a
    // sibling, so an equal digest on it leaves its marker alone and every
    // retained message still counts.
    owner_rooms
        .note_channel_caught_up_on_exchange(room_id, topic, true)
        .unwrap();
    assert_eq!(
        owner_rooms
            .channel_read_marker(room_id, channel_id)
            .unwrap(),
        None,
        "a created Space is never auto-caught-up"
    );
    assert_eq!(unread_count(), 20);

    // The marker, here from an explicit read of the newest message. A
    // synced device's first catch-up writes one through real sessions in
    // `same_account_tests` and `pull_tests`.
    owner_rooms
        .mark_channel_read(room_id, channel_id, newest)
        .unwrap();
    let marker = owner_rooms
        .channel_read_marker(room_id, channel_id)
        .unwrap()
        .expect("marking read writes a marker");
    assert_eq!(unread_count(), 0);

    // An equal digest leaves an existing marker where it is.
    owner_rooms
        .note_channel_caught_up_on_exchange(room_id, topic, true)
        .unwrap();
    assert_eq!(
        owner_rooms
            .channel_read_marker(room_id, channel_id)
            .unwrap(),
        Some(marker)
    );

    // A late arrival: created well before the marker's position, but stored
    // only now, as gossip or a topic pull might deliver one after this
    // device already read the channel.
    let late = foreign
        .app
        .scoped_rooms()
        .send_text(
            foreign.device(),
            room_id,
            channel_id,
            "a late arrival",
            2_005,
        )
        .unwrap();
    import_foreign_unread_fixture(&owner, &foreign, room_id, channel_id);
    assert!(
        (2_005_u64, late.operation_id) < (marker.created_at_ms(), marker.operation_id()),
        "the fixture's late create must sort before the marker"
    );
    assert_eq!(
        unread_count(),
        1,
        "the late arrival counts once, though it sorts before the marker"
    );

    owner_rooms
        .mark_channel_read(room_id, channel_id, marker.operation_id())
        .unwrap();
    assert_eq!(
        unread_count(),
        0,
        "marking read clears the late arrival too"
    );
}
