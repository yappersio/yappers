//! In-process tests for ADR 0055 plan slice S42c and #51: reactions -- what
//! counts, for whom, in which order, what a device cannot decrypt and what a
//! deletion hides -- and pins. Accounts exchange operations with
//! [`super::ScopedRoomUseCases::import_operations`] and reaction states with
//! [`super::ScopedRoomUseCases::receive_reaction_states`], so every admission
//! step is explicit; no session or runtime runs, so every test authors
//! against small constants. `TestAccount` and the fixtures are trimmed copies of
//! `history_tests.rs`' own, per its doc comment about copying rather than
//! sharing helpers across sibling test modules. Since ADR 0055 plan slice
//! S46f reactions count once this device's decrypt worker derives them
//! (`super::derived`); the tests at the end cover the worker itself.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    channel_message_payload::ChannelMessageBody,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    channel_reaction::ChannelReactionError,
    content::ContentFileName,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomHistoryEntitlement,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_writer::decode_room_scoped_writer_keys_sealed,
    wire::{ContentKeyCiphertext, ContentType},
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, OsEntropy, VaultPassword};
use hub_net::FilesystemBlobStore;
use hub_room::ScopedRejectReason;
use hub_store::{LocalIdentity, RoomScopedIndexTable};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    MAX_SCOPED_PINNED_PAGE_MESSAGES, ScopedAdmissionReport, ScopedMessageContent,
    ScopedMessagePageRequest, ScopedMessageView, ScopedOutgoingAttachment, ScopedPurgeWindow,
    ScopedReactionSummary, ScopedRoomError, authoring, derived, epoch_rotation, governance, index,
    reaction_states, reaction_sync,
};

const THUMBS_UP: &str = "\u{1f44d}";
const HEART: &str = "\u{2764}\u{fe0f}";

/// A text long enough that its message's payload could name an attachment.
const LONG_TEXT: &str = "a message long enough that its payload could name an attachment, \
                         so the decrypt worker is handed its revision to derive references";

/// One locally created account plus its data directory, closed over its own
/// `HubApp`.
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

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, requires nothing to be rejected and returns the
/// report.
fn import_scope(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    scope: RoomScopeIdBody,
) -> ScopedAdmissionReport {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let mut objects = Vec::new();
    for operation in &operations {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication = decode_scoped_channel_publication(operation).expect("decode publication");
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object id");
        if let Some(object) = from
            .app
            .store()
            .room_scoped_object(object_id)
            .expect("read channel object")
        {
            objects.push(object);
        }
    }
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    report
}

/// Registers each of `first` and `second`'s account authority for `room_id`
/// with the other, as a session handshake would.
fn register_each_other(first: &TestAccount, second: &TestAccount, room_id: RoomId) {
    for (a, b) in [(first, second), (second, first)] {
        a.app.scoped_rooms().register_account_authority(
            b.app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("peer local authority"),
        );
    }
}

/// `member` joins `room_id` through an invite by `owner`, whose open
/// channels' keys nobody seals to it. Consumes `at_ms ..= at_ms + 20`.
fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    let ticket = owner_rooms
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite the member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let request = member_rooms
        .request_join(member.device(), &ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(member.device(), &ticket, request, at_ms + 20)
        .expect("the member accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("the owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
}

/// Imports into `to` everything `from` holds of `channel_id`: the Space
/// scope, the channel's authority scope and every writer lane of it.
fn catch_up(from: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let lanes = authoring::channel_writer_scopes(&from.app, room_id, channel_id)
        .expect("list the channel's writer lanes");
    for lane in lanes {
        import_scope(from, to, room_id, lane);
    }
    move_states(from, to, room_id, channel_id);
}

/// #51: hands `to` every reaction state `from` holds of `channel_id`, as a
/// session's `ReactionStates` frames would.
fn move_states(from: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let records = reaction_states::channel_records(from.app.store(), topic)
        .expect("read the source's states");
    to.app
        .scoped_rooms()
        .receive_reaction_states(room_id, records)
        .expect("take the states");
}

/// A Space `owner` created with `member` in it and then one open channel,
/// whose key reached both. Consumes `at_ms ..= at_ms + 40`.
fn room_with_member(
    owner: &TestAccount,
    member: &TestAccount,
    at_ms: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    register_each_other(owner, member, room_id);
    join(owner, member, room_id, at_ms + 10);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", at_ms + 40)
        .expect("create channel");
    (room_id, channel_id)
}

/// One message of one channel, as a test names it.
#[derive(Clone, Copy)]
struct Message {
    room_id: RoomId,
    channel_id: RoomChannelId,
    message_id: RoomMessageId,
    create_operation_id: RoomOperationId,
}

/// Sends `text` in `channel_id` as `author`, opening its writer lane first.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    now_ms: u64,
) -> Message {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    let sent = scoped
        .send_text(author.device(), room_id, channel_id, text, now_ms)
        .expect("send a message");
    Message {
        room_id,
        channel_id,
        message_id: sent.message_id,
        create_operation_id: sent.operation_id,
    }
}

/// `author` reacts to `message` with `emoji`, or withdraws that reaction.
fn react(author: &TestAccount, message: Message, emoji: &str, present: bool, now_ms: u64) {
    author
        .app
        .scoped_rooms()
        .set_reaction(
            author.device(),
            message.room_id,
            message.channel_id,
            message.message_id,
            emoji,
            present,
            now_ms,
        )
        .expect("react");
}

/// `account`'s view of `message`.
fn view_of(account: &TestAccount, message: Message) -> ScopedMessageView {
    let Message {
        room_id,
        channel_id,
        message_id,
        ..
    } = message;
    super::test_support::finish_deferred_index(&account.app, room_id);
    let page = ScopedMessagePageRequest {
        before: None,
        limit: 50,
    };
    account
        .app
        .scoped_rooms()
        .messages(account.device(), room_id, channel_id, page)
        .expect("read the channel's messages")
        .messages
        .into_iter()
        .find(|view| view.message_id == message_id)
        .expect("the message is listed")
}

fn chip(emoji: &str, count: u32, reacted_by_me: bool) -> ScopedReactionSummary {
    ScopedReactionSummary {
        emoji: emoji.to_owned(),
        count,
        reacted_by_me,
    }
}

/// `account`'s pinned count of `channel_id`.
fn pinned_count(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> u32 {
    account
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the channels")
        .into_iter()
        .find(|channel| channel.channel_id == channel_id)
        .expect("the channel is listed")
        .pinned_count
}

#[test]
fn reactions_of_two_accounts_converge_and_a_withdrawal_stops_counting() {
    let owner = TestAccount::create("s42c-converge-owner");
    let member = TestAccount::create("s42c-converge-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "react to me", 1_100);
    catch_up(&owner, &member, room_id, channel_id);

    react(&member, message, THUMBS_UP, true, 1_200);
    assert_eq!(
        view_of(&member, message).reactions,
        vec![chip(THUMBS_UP, 1, true)]
    );
    // The member's state names a message the owner holds; it needs no lane.
    move_states(&member, &owner, room_id, channel_id);
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![chip(THUMBS_UP, 1, false)]
    );

    react(&owner, message, HEART, true, 1_300);
    react(&owner, message, THUMBS_UP, true, 1_310);
    catch_up(&owner, &member, room_id, channel_id);
    assert_eq!(
        view_of(&member, message).reactions,
        vec![chip(THUMBS_UP, 2, true), chip(HEART, 1, false)]
    );
    let reactors = member
        .app
        .scoped_rooms()
        .message_reactors(
            member.device(),
            room_id,
            channel_id,
            message.message_id,
            THUMBS_UP,
            10,
        )
        .expect("list the reactors");
    assert_eq!(reactors, vec![member.account_id(), owner.account_id()]);

    // Withdrawn, the member's reaction no longer counts, so the thumbs-up
    // chip now dates from the owner's own, after the heart.
    react(&member, message, THUMBS_UP, false, 1_400);
    catch_up(&member, &owner, room_id, channel_id);
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![chip(HEART, 1, true), chip(THUMBS_UP, 1, true)]
    );
    assert_eq!(
        view_of(&member, message).reactions,
        vec![chip(HEART, 1, false), chip(THUMBS_UP, 1, false)]
    );
}

#[test]
fn the_latest_toggle_wins_even_when_the_clock_goes_back() {
    let owner = TestAccount::create("s42c-clock-owner");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");
    let message = send(&owner, room_id, channel_id, "toggle", 1_020);

    react(&owner, message, THUMBS_UP, true, 5_000);
    react(&owner, message, THUMBS_UP, false, 4_000);
    assert!(view_of(&owner, message).reactions.is_empty());
    react(&owner, message, THUMBS_UP, true, 3_000);
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![chip(THUMBS_UP, 1, true)]
    );
}

#[test]
fn a_read_only_reader_reacts_but_does_not_post() {
    let owner = TestAccount::create("s42c-read-only-owner");
    let member = TestAccount::create("s42c-read-only-member");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    register_each_other(&owner, &member, room_id);
    join(&owner, &member, room_id, 1_010);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "announcements",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_ONLY,
            )],
            1_100,
        )
        .expect("create an announcement channel");
    let message = send(&owner, room_id, channel_id, "news", 1_110);
    catch_up(&owner, &member, room_id, channel_id);

    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .send_text(member.device(), room_id, channel_id, "reply", 1_200),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::ChannelReadOnly
        ))
    ));
    react(&member, message, HEART, true, 1_210);
    assert_eq!(
        view_of(&member, message).reactions,
        vec![chip(HEART, 1, true)]
    );
}

#[test]
fn a_reaction_this_device_cannot_decrypt_is_not_counted_until_it_can() {
    let owner = TestAccount::create("s42c-key-pending-owner");
    let late = TestAccount::create("s42c-key-pending-late");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    register_each_other(&owner, &late, room_id);
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");
    let message = send(&owner, room_id, channel_id, "before you", 1_020);
    react(&owner, message, THUMBS_UP, true, 1_030);
    // Nothing seals the channel's key to `late` at its join.
    join(&owner, &late, room_id, 1_100);
    catch_up(&owner, &late, room_id, channel_id);
    let view = view_of(&late, message);
    assert_eq!(view.content, ScopedMessageContent::KeyPending);
    assert!(view.reactions.is_empty());

    rooms
        .seal_open_channels(owner.device(), room_id, late.account_id(), 1_200)
        .expect("seal the channel's key to the late member");
    catch_up(&owner, &late, room_id, channel_id);
    assert_eq!(
        view_of(&late, message).reactions,
        vec![chip(THUMBS_UP, 1, false)]
    );
}

#[test]
fn a_deleted_message_shows_no_reactions_and_no_pin() {
    let owner = TestAccount::create("s42c-deleted-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(device, room_id, "general", 1_010)
        .expect("create channel");
    let message = send(&owner, room_id, channel_id, "short-lived", 1_020);
    let message_id = message.message_id;
    react(&owner, message, HEART, true, 1_030);
    rooms
        .pin_message(device, room_id, channel_id, message_id, 1_040)
        .expect("pin the message");
    let view = view_of(&owner, message);
    assert!(view.pinned);
    assert_eq!(pinned_count(&owner, room_id, channel_id), 1);
    let store = owner.app.store();
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    assert_eq!(
        derived::message_rows(store, topic, view.create_operation_id)
            .expect("count the message's derived rows"),
        3,
        "the reaction's state, chip and ordered entry"
    );

    rooms
        .delete_message(device, room_id, channel_id, view.create_operation_id, 1_050)
        .expect("delete the message");
    let view = view_of(&owner, message);
    assert_eq!(view.content, ScopedMessageContent::Deleted);
    assert!(view.reactions.is_empty());
    assert!(!view.pinned);
    assert_eq!(pinned_count(&owner, room_id, channel_id), 0);
    assert!(
        rooms
            .pinned_messages(device, room_id, channel_id, None)
            .expect("list the pinned messages")
            .messages
            .is_empty()
    );
    assert!(
        rooms
            .message_reactors(device, room_id, channel_id, message_id, HEART, 10)
            .expect("list the reactors")
            .is_empty()
    );
    assert!(matches!(
        rooms.set_reaction(device, room_id, channel_id, message_id, HEART, false, 1_060),
        Err(ScopedRoomError::MessageAlreadyDeleted { .. })
    ));
    assert!(matches!(
        rooms.pin_message(device, room_id, channel_id, message_id, 1_070),
        Err(ScopedRoomError::MessageAlreadyDeleted { .. })
    ));
    let unpins = rooms
        .unpin_message(device, room_id, channel_id, message_id, 1_080)
        .expect("a deleted message's pin can still be ended");
    assert_eq!(unpins.len(), 1);
    for _ in 0..8 {
        rooms.run_decrypt_chunk(device, room_id).unwrap();
        if derived::message_rows(store, topic, view.create_operation_id).unwrap() == 1 {
            break;
        }
    }
    assert_eq!(
        derived::message_rows(store, topic, view.create_operation_id).unwrap(),
        1,
        "bounded cleanup retains the signed state, uncounted (C3-06)"
    );
}

#[test]
fn pins_list_newest_first_and_an_unpin_ends_the_messages_pin() {
    let owner = TestAccount::create("s42c-pins-owner");
    let member = TestAccount::create("s42c-pins-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let first = send(&owner, room_id, channel_id, "first", 1_100).message_id;
    let second = send(&owner, room_id, channel_id, "second", 1_110).message_id;

    rooms
        .pin_message(device, room_id, channel_id, first, 1_200)
        .expect("pin the first message");
    rooms
        .pin_message(device, room_id, channel_id, second, 1_210)
        .expect("pin the second message");
    let pinned: Vec<RoomMessageId> = rooms
        .pinned_messages(device, room_id, channel_id, None)
        .expect("list the pinned messages")
        .messages
        .into_iter()
        .map(|view| view.message_id)
        .collect();
    assert_eq!(pinned, vec![second, first]);
    assert_eq!(pinned_count(&owner, room_id, channel_id), 2);
    assert!(matches!(
        rooms.pin_message(device, room_id, channel_id, first, 1_220),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PinAlreadyLive
        ))
    ));

    let unpins = rooms
        .unpin_message(device, room_id, channel_id, first, 1_300)
        .expect("unpin the first message");
    assert_eq!(unpins.len(), 1);
    assert_eq!(pinned_count(&owner, room_id, channel_id), 1);
    assert!(matches!(
        rooms.unpin_message(device, room_id, channel_id, first, 1_310),
        Err(ScopedRoomError::MessageNotPinned { .. })
    ));

    catch_up(&owner, &member, room_id, channel_id);
    assert_eq!(pinned_count(&member, room_id, channel_id), 1);
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .pin_message(member.device(), room_id, channel_id, first, 1_400),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PinPermissionDenied
        ))
    ));
}

/// Past one page of live pins every pin still lists, newest first, the
/// oldest on the next page, and `shown_pin_count` counts them all: both
/// rank by the same newest-pin-first order, never by an arbitrary target id.
#[test]
fn every_pin_lists_over_pages_and_the_count_counts_them_all() {
    let owner = TestAccount::create("s42c-pins-cap-owner");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");

    let total = MAX_SCOPED_PINNED_PAGE_MESSAGES + 1;
    let mut message_ids = Vec::with_capacity(total);
    for index in 0..total {
        let now_ms = 2_000 + (index as u64) * 10;
        let message = send(
            &owner,
            room_id,
            channel_id,
            &format!("message {index}"),
            now_ms,
        );
        rooms
            .pin_message(
                owner.device(),
                room_id,
                channel_id,
                message.message_id,
                now_ms + 1,
            )
            .expect("pin the message");
        message_ids.push(message.message_id);
    }

    let count = pinned_count(&owner, room_id, channel_id);
    assert_eq!(count as usize, total, "the count counts every pin");
    let first = rooms
        .pinned_messages(owner.device(), room_id, channel_id, None)
        .expect("list the pinned messages");
    assert_eq!(first.messages.len(), MAX_SCOPED_PINNED_PAGE_MESSAGES);
    let next = first.next_cursor.expect("an older pin remains");
    let second = rooms
        .pinned_messages(owner.device(), room_id, channel_id, Some(next))
        .expect("list the older pinned messages");
    assert_eq!(second.next_cursor, None, "nothing older remains");
    let listed: Vec<RoomMessageId> = first
        .messages
        .into_iter()
        .chain(second.messages)
        .map(|view| view.message_id)
        .collect();
    let mut expected = message_ids;
    expected.reverse();
    assert_eq!(listed, expected, "every pin, newest first, none twice");
}

#[test]
fn thousands_of_pins_keep_count_and_refresh_work_bounded() {
    let owner = TestAccount::create("limits-pin-index");
    let rooms = owner.app.scoped_rooms();
    let room = rooms
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let channel = rooms
        .create_channel(owner.device(), room, "general", 1_010)
        .unwrap();
    let cap = 3_000;
    let after_population = 2_000 + cap as u64 * 10;
    let mut messages = Vec::new();
    for n in 0..cap {
        let message = send(
            &owner,
            room,
            channel,
            &format!("pin {n}"),
            2_000 + n as u64 * 10,
        );
        rooms
            .pin_message(
                owner.device(),
                room,
                channel,
                message.message_id,
                2_001 + n as u64 * 10,
            )
            .unwrap();
        messages.push(message);
    }
    // Execute the former count path once for a directly comparable measured baseline.
    let state = governance::state(&owner.app, room).unwrap();
    let start = std::time::Instant::now();
    let mut old = Vec::new();
    for (pin, target) in state.live_pins(channel) {
        let message = rooms
            .resolve_message(room, channel, target)
            .unwrap()
            .unwrap();
        let pin = authoring::find_scope_operation(
            owner.app.store(),
            authoring::channel_scope(room, channel),
            pin,
        )
        .unwrap()
        .unwrap();
        if !message.deleted && message.current.is_some() {
            old.push((
                pin.unsigned.id_body.created_at_ms,
                pin.unsigned.operation_id,
            ));
        }
    }
    old.sort_by(|a, b| b.cmp(a));
    let before = start.elapsed();
    assert_eq!(old.len(), cap);
    // Cold and visibility work is bounded per batch; a synchronous caller can resume it.
    loop {
        let previous = owner
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap()
            .resolutions;
        let previous_pin_reads = owner
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap()
            .pin_reads;
        let result = rooms.pin_window(room, channel, None, 0);
        let current = owner
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap()
            .resolutions;
        assert!(current - previous <= 64);
        assert!(
            owner
                .app
                .scoped_room_runtime
                .pin_projection
                .lock()
                .unwrap()
                .pin_reads
                - previous_pin_reads
                <= 64
        );
        match result {
            Ok((count, _)) => {
                assert_eq!(count, cap);
                break;
            }
            Err(ScopedRoomError::Pending { .. }) => {}
            Err(error) => panic!("pin reconciliation: {error:?}"),
        }
    }
    let previous = owner
        .app
        .scoped_room_runtime
        .pin_projection
        .lock()
        .unwrap()
        .resolutions;
    let start = std::time::Instant::now();
    assert_eq!(pinned_count(&owner, room, channel) as usize, cap);
    let after = start.elapsed();
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap()
            .pin_reads,
        cap
    );
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap()
            .resolutions,
        previous
    );
    let page = rooms
        .pinned_messages(owner.device(), room, channel, None)
        .unwrap();
    assert_eq!(page.messages.len(), 50);
    assert!(page.next_cursor.is_some());
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap()
            .resolutions,
        previous
    );
    send(
        &owner,
        room,
        channel,
        "ordinary refresh",
        after_population + 10,
    );
    assert_eq!(pinned_count(&owner, room, channel) as usize, cap);
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap()
            .resolutions,
        previous
    );
    rooms
        .delete_message(
            owner.device(),
            room,
            channel,
            messages[0].create_operation_id,
            after_population + 20,
        )
        .unwrap();
    assert_eq!(pinned_count(&owner, room, channel) as usize, cap - 1);
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .pin_projection
            .lock()
            .unwrap()
            .resolutions,
        previous + 1
    );
    eprintln!(
        "LIMIT-03 pins={cap} old_target_resolutions={cap} old_pin_reads={cap} old_sort_rows={cap} new_count_target_resolutions=0 page_materializations=51 before={before:?} after={after:?}"
    );
}

#[test]
fn a_reaction_is_refused_for_a_bad_emoji_an_unknown_message_and_a_voice_channel() {
    let owner = TestAccount::create("s42c-refused-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(device, room_id, "general", 1_010)
        .expect("create channel");
    let lounge = rooms
        .create_voice_channel(
            device,
            room_id,
            "lounge",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            1_020,
        )
        .expect("create a voice channel");
    let message_id = send(&owner, room_id, channel_id, "hello", 1_030).message_id;
    let react_with = |channel_id, message_id, emoji: &str, at_ms| {
        rooms.set_reaction(device, room_id, channel_id, message_id, emoji, true, at_ms)
    };

    for emoji in ["", "ab", "\u{1f44d}\u{1f44d}", " \u{1f44d}"] {
        assert!(
            matches!(
                react_with(channel_id, message_id, emoji, 1_040),
                Err(ScopedRoomError::Reaction(
                    ChannelReactionError::InvalidEmoji
                ))
            ),
            "{emoji:?}"
        );
    }
    assert!(matches!(
        react_with(channel_id, message_id, &"a".repeat(65), 1_050),
        Err(ScopedRoomError::Limit(_))
    ));
    let unknown = RoomMessageId::from_bytes([7; 32]);
    assert!(matches!(
        react_with(channel_id, unknown, THUMBS_UP, 1_060),
        Err(ScopedRoomError::MessageIdNotFound { message_id, .. }) if message_id == unknown
    ));
    assert!(matches!(
        react_with(lounge, message_id, THUMBS_UP, 1_070),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::VoiceChannelContent
        ))
    ));
}

/// A toggle that changes nothing writes nothing: adding a reaction the
/// local account's state holds, or withdrawing one it does not hold,
/// answers the state's own id at its revision, and withdrawing on a message
/// the account never reacted to is refused.
#[test]
fn a_toggle_that_changes_nothing_authors_nothing() {
    let owner = TestAccount::create("s42c-unchanged-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(device, room_id, "general", 1_010)
        .expect("create channel");
    let message = send(&owner, room_id, channel_id, "toggle", 1_020);
    let untouched = send(&owner, room_id, channel_id, "untouched", 1_030);
    let toggle = |message: Message, emoji: &str, present, at_ms| {
        rooms.set_reaction(
            device,
            room_id,
            channel_id,
            message.message_id,
            emoji,
            present,
            at_ms,
        )
    };
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let revision = || {
        reaction_states::stored(
            owner.app.store(),
            topic,
            message.create_operation_id,
            owner.account_id(),
        )
        .expect("read the state")
        .map(|state| state.record.unsigned.revision)
    };

    let added = toggle(message, THUMBS_UP, true, 1_100).expect("add the reaction");
    assert_eq!(revision(), Some(1));
    let again = toggle(message, THUMBS_UP, true, 1_110).expect("add it again");
    assert_eq!(again, added);
    assert_eq!(revision(), Some(1));

    let withdrawn = toggle(message, THUMBS_UP, false, 1_120).expect("withdraw the reaction");
    assert_ne!(withdrawn, added);
    assert_eq!(revision(), Some(2));
    assert_eq!(
        toggle(message, THUMBS_UP, false, 1_130).expect("withdraw it again"),
        withdrawn
    );
    assert_eq!(
        toggle(message, HEART, false, 1_140).expect("withdraw one never made"),
        withdrawn
    );
    assert_eq!(revision(), Some(2));
    assert!(matches!(
        toggle(untouched, HEART, false, 1_150),
        Err(ScopedRoomError::ReactionNotFound { .. })
    ));
    assert!(view_of(&owner, message).reactions.is_empty());
}

/// A reaction opens no writer lane (#51): refused or taken, it is a state
/// outside every lane.
#[test]
fn a_refused_reaction_opens_no_writer_lane() {
    let owner = TestAccount::create("s42c-no-lane-owner");
    let member = TestAccount::create("s42c-no-lane-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let kept = send(&owner, room_id, channel_id, "kept", 1_100);
    let doomed = send(&owner, room_id, channel_id, "doomed", 1_110);
    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            view_of(&owner, doomed).create_operation_id,
            1_120,
        )
        .expect("delete a message");
    catch_up(&owner, &member, room_id, channel_id);
    let member_lanes = || {
        authoring::channel_writer_scopes(&member.app, room_id, channel_id)
            .expect("list the channel's lanes")
            .into_iter()
            .filter(|lane| lane.subject_account_id == Some(member.account_id()))
            .count()
    };
    let rooms = member.app.scoped_rooms();
    let device = member.device();

    let unknown = RoomMessageId::from_bytes([7; 32]);
    assert!(matches!(
        rooms.set_reaction(device, room_id, channel_id, unknown, HEART, true, 1_200),
        Err(ScopedRoomError::MessageIdNotFound { .. })
    ));
    assert!(matches!(
        rooms.set_reaction(
            device,
            room_id,
            channel_id,
            doomed.message_id,
            HEART,
            true,
            1_210,
        ),
        Err(ScopedRoomError::MessageAlreadyDeleted { .. })
    ));
    assert_eq!(member_lanes(), 0);

    react(&member, kept, HEART, true, 1_220);
    assert_eq!(member_lanes(), 0);
    assert_eq!(view_of(&member, kept).reactions, vec![chip(HEART, 1, true)]);
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S46f: the decrypt worker (`super::derived`).
// ---------------------------------------------------------------------------

/// The state byte of each of `account`'s decrypt queue rows of `room_id`:
/// 0 queued, 1 waiting for its key, 2 an epoch's release marker, 3 a
/// reaction state queued.
fn queue_states(account: &TestAccount, room_id: RoomId) -> Vec<u8> {
    derived::queue_rows(account.app.store(), room_id)
        .expect("read the decrypt queue")
        .into_iter()
        .map(|(state, _, _)| state)
        .collect()
}

/// Runs `account`'s decrypt worker until its queue of `room_id` is empty.
/// Since threads, the local account's own sends are queued too -- a thread
/// id is only in the plaintext -- so a test that sends to open the channel's
/// key drains them first, and the queue then shows only what a later
/// admission leaves to the worker.
fn drain_queue(account: &TestAccount, room_id: RoomId) {
    for _ in 0..16 {
        if queue_states(account, room_id).is_empty() {
            return;
        }
        account
            .app
            .scoped_rooms()
            .run_decrypt_chunk(account.device(), room_id)
            .expect("run the decrypt worker");
    }
    assert!(
        queue_states(account, room_id).is_empty(),
        "the queue drains"
    );
}

/// The operations `account`'s decrypt queue of `room_id` names.
fn queued_operations(account: &TestAccount, room_id: RoomId) -> Vec<RoomOperationId> {
    derived::queue_rows(account.app.store(), room_id)
        .expect("read the decrypt queue")
        .into_iter()
        .map(|(_, _, operation_id)| operation_id)
        .collect()
}

/// A Space `owner` created with one open channel, a message in it that
/// `owner` reacted to, and `late` joined after both, holding everything but
/// the channel's key. Consumes `1_000 ..= 1_120`.
fn reaction_before_a_late_join(owner: &TestAccount, late: &TestAccount) -> (RoomId, Message) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    register_each_other(owner, late, room_id);
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");
    let message = send(owner, room_id, channel_id, LONG_TEXT, 1_020);
    react(owner, message, THUMBS_UP, true, 1_030);
    // Nothing seals the channel's key to `late` at its join.
    join(owner, late, room_id, 1_100);
    catch_up(owner, late, room_id, channel_id);
    (room_id, message)
}

/// Design section 3.7: a reaction state whose message's epoch key this
/// device cannot open waits under the epoch with the message -- read once,
/// never again -- until a key sealed for the epoch is stored with effect
/// (ADR 0055 plan slice S46a); that admission releases the epoch, and the
/// next read counts the reaction.
#[test]
fn a_reaction_whose_key_arrives_later_counts_once_its_grant_is_effective() {
    let owner = TestAccount::create("s46f-key-later-owner");
    let late = TestAccount::create("s46f-key-later-late");
    let (room_id, message) = reaction_before_a_late_join(&owner, &late);
    assert_eq!(
        queue_states(&late, room_id),
        [0, 3],
        "the create and the reaction state"
    );

    assert!(view_of(&late, message).reactions.is_empty());
    assert_eq!(
        queue_states(&late, room_id),
        [1],
        "both wait for the key, in the message's row"
    );
    assert!(view_of(&late, message).reactions.is_empty());
    assert_eq!(
        queue_states(&late, room_id),
        [1],
        "a read leaves them waiting"
    );

    owner
        .app
        .scoped_rooms()
        .seal_open_channels(owner.device(), room_id, late.account_id(), 1_200)
        .expect("seal the channel's key to the late member");
    catch_up(&owner, &late, room_id, message.channel_id);
    assert_eq!(
        queue_states(&late, room_id),
        [1, 2],
        "the sealed key releases the epoch"
    );
    assert_eq!(
        view_of(&late, message).reactions,
        vec![chip(THUMBS_UP, 1, false)]
    );
    assert!(queue_states(&late, room_id).is_empty());
}

/// The `KEYS_SEALED` in `sealer_account_id`'s lane of `channel_id`, as
/// `holder` stores it, carrying a grant to `device_id`: its operation id and
/// that grant, as a sealed key to carry again.
fn seal_to(
    holder: &TestAccount,
    sealer_account_id: AccountId,
    room_id: RoomId,
    channel_id: RoomChannelId,
    device_id: DeviceId,
) -> (RoomOperationId, authoring::SealedEpochKey) {
    let membership = governance::state(&holder.app, room_id)
        .expect("read the holder's governance")
        .channel_lane_basis(channel_id, sealer_account_id)
        .expect("the sealer reads the channel");
    let lane = authoring::writer_scope(room_id, channel_id, sealer_account_id, membership);
    authoring::fetch_scope_operations(holder.app.store(), lane)
        .expect("read the sealer's lane")
        .into_iter()
        .find_map(|operation| {
            let action = decode_room_scoped_writer_keys_sealed(&operation).ok()?;
            let (group, device) = action
                .groups
                .as_slice()
                .iter()
                .find_map(|group| Some((group, group.device(device_id)?.clone())))?;
            let key = authoring::SealedEpochKey {
                epoch_id: action.epoch_id,
                entry: hub_core::key_bundle::KeyBundleEntry {
                    target_account_id: group.target_account_id,
                    recipient_membership_operation_id: group.recipient_membership_operation_id,
                    target_manifest_id: group.target_manifest_id,
                    device,
                },
            };
            Some((operation.unsigned.operation_id, key))
        })
        .expect("a seal to the device")
}

/// The key of `channel_id`'s current epoch sealed by `owner` to `recipient` and
/// committed in `owner`'s lane, the seal's operation id in the upper half of
/// the id space: [`seal_sorting_before`] then finds a seal sorting before it
/// with even odds at every attempt, whatever the ids the run draws. Tries one
/// creation time after another from `at_ms`, each giving another id.
fn seal_key_sorting_high(
    owner: &TestAccount,
    recipient: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    at_ms: u64,
) {
    let rooms = owner.app.scoped_rooms();
    let state = governance::state(&owner.app, room_id).expect("read the owner's governance");
    let epoch_id = state
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id;
    let key = rooms
        .resolve_channel_epoch_key(room_id, channel_id, owner.device(), epoch_id)
        .expect("resolve the owner's key")
        .expect("the owner holds the key");
    let author = rooms
        .local_account_authority(room_id)
        .expect("the owner's authority");
    let recipient_authority = recipient
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the recipient's authority");
    let membership = state
        .channel_lane_basis(channel_id, recipient.account_id())
        .expect("the recipient reads the channel");
    let grants = epoch_rotation::seal_epoch_to_account(
        owner.device(),
        &author,
        epoch_id,
        &key,
        &recipient_authority,
        membership,
    )
    .expect("seal the key");
    let sealed = (0..64_u64)
        .find_map(|attempt| {
            let sealed = authoring::author_keys_sealed_operations(
                &owner.app,
                owner.device(),
                &author,
                &state,
                channel_id,
                &[],
                grants.clone(),
                at_ms + attempt,
            )
            .expect("seal the grants");
            let seal = sealed.last().expect("a seal");
            (seal.unsigned.operation_id.as_bytes()[0] >= 0x80).then_some(sealed)
        })
        .expect("a seal sorting high");
    let report = rooms
        .import_operations(room_id, sealed, Vec::new())
        .expect("the owner admits its seal");
    assert!(report.rejected.is_empty(), "{report:?}");
}

/// `grants`, sealed by `sealer` as `KEYS_SEALED` in its lane of `channel_id`
/// against its own store and not committed there, the seal's operation id
/// sorting before `before`: the lane's new operations -- its `OPENED` first
/// when it had none -- the seal last. Tries one creation time after another
/// from `at_ms`, each giving other operation ids.
fn seal_sorting_before(
    sealer: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    grants: &[authoring::SealedEpochKey],
    before: RoomOperationId,
    at_ms: u64,
) -> Vec<SignedRoomScopedOperation> {
    let rooms = sealer.app.scoped_rooms();
    let author = rooms
        .local_account_authority(room_id)
        .expect("the sealer's authority");
    let state = governance::state(&sealer.app, room_id).expect("read the sealer's governance");
    (0..64_u64)
        .find_map(|attempt| {
            let sealed = authoring::author_keys_sealed_operations(
                &sealer.app,
                sealer.device(),
                &author,
                &state,
                channel_id,
                &[],
                grants.to_vec(),
                at_ms + attempt,
            )
            .expect("seal the grants");
            let seal = sealed.last().expect("a seal");
            (seal.unsigned.operation_id < before).then_some(sealed)
        })
        .expect("a seal sorting before the other")
}

/// The wrapped key of `counted`, a compact grant.
fn wrapped_key(counted: &index::CountedKeyGrant) -> ContentKeyCiphertext {
    counted.grant.device.wrapped_key
}

/// Design section 3.7 (and the S46 review's M5): a key grant that fails to
/// open is skipped for the next one sealed to the device for the epoch, in
/// operation-id order (ADR 0055 plan slice S46a). The owner seals the late
/// member's key twice, the second time with a broken wrapped key under a
/// smaller operation id, which the late member then tries first.
#[test]
fn a_grant_that_fails_to_open_is_skipped_for_the_next() {
    let owner = TestAccount::create("s46f-bad-grant-owner");
    let late = TestAccount::create("s46f-bad-grant-late");
    let (room_id, message) = reaction_before_a_late_join(&owner, &late);
    let channel_id = message.channel_id;
    assert!(view_of(&late, message).reactions.is_empty());

    let rooms = owner.app.scoped_rooms();
    seal_key_sorting_high(&owner, &late, room_id, channel_id, 1_200);
    let late_device = late.device().device_id();
    let (good_id, good) = seal_to(&owner, owner.account_id(), room_id, channel_id, late_device);
    let mut broken = good.clone();
    let mut wrapped = *good.entry.device.wrapped_key.as_bytes();
    wrapped[0] ^= 1;
    broken.entry.device.wrapped_key = ContentKeyCiphertext::from_bytes(wrapped);

    let bad = seal_sorting_before(
        &owner,
        room_id,
        channel_id,
        std::slice::from_ref(&broken),
        good_id,
        1_210,
    );
    let report = rooms
        .import_operations(room_id, bad, Vec::new())
        .expect("the owner admits the broken seal");
    assert!(report.rejected.is_empty(), "{report:?}");
    catch_up(&owner, &late, room_id, channel_id);

    let state = governance::state(&late.app, room_id).expect("read the late member's governance");
    let epoch_id = good.epoch_id;
    let counted = index::counted_key_grants(late.app.store(), &state, epoch_id, Some(late_device))
        .expect("read the late member's sealed keys");
    assert_eq!(
        counted.iter().map(wrapped_key).collect::<Vec<_>>(),
        [
            broken.entry.device.wrapped_key,
            good.entry.device.wrapped_key
        ],
        "the broken grant is tried first"
    );
    assert_eq!(
        view_of(&late, message).reactions,
        vec![chip(THUMBS_UP, 1, false)]
    );
    assert_eq!(
        view_of(&late, message).content,
        ScopedMessageContent::Available {
            text: Some(LONG_TEXT.to_owned()),
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
        }
    );
}

/// ADR 0055 plan slice S46a (owner rule: honesty and security first): a
/// grant that opens to a key other than the one the epoch's announcement
/// commits to is skipped and never used. The owner seals the late member a
/// second, well-formed grant of a garbage key under a smaller operation id;
/// the late member opens it first, finds it does not match the commitment,
/// and reads with the next.
#[test]
fn a_grant_whose_key_misses_the_commitment_is_skipped_for_the_next() {
    let owner = TestAccount::create("s46a-garbage-owner");
    let late = TestAccount::create("s46a-garbage-late");
    let (room_id, message) = reaction_before_a_late_join(&owner, &late);
    let channel_id = message.channel_id;

    let rooms = owner.app.scoped_rooms();
    seal_key_sorting_high(&owner, &late, room_id, channel_id, 1_200);
    let late_device = late.device().device_id();
    let (good_id, good) = seal_to(&owner, owner.account_id(), room_id, channel_id, late_device);
    let epoch_id = good.epoch_id;
    let garbage = ChannelEpochKey::generate(&mut OsEntropy).expect("a garbage key");
    let author = rooms
        .local_account_authority(room_id)
        .expect("the owner's authority");
    let late_authority = late
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the late member's authority");
    let grants = epoch_rotation::seal_epoch_to_account(
        owner.device(),
        &author,
        epoch_id,
        &garbage,
        &late_authority,
        good.entry.recipient_membership_operation_id,
    )
    .expect("seal the garbage key");
    let bad = seal_sorting_before(&owner, room_id, channel_id, &grants, good_id, 1_210);
    let report = rooms
        .import_operations(room_id, bad, Vec::new())
        .expect("the owner admits the garbage seal");
    assert!(report.rejected.is_empty(), "{report:?}");
    catch_up(&owner, &late, room_id, channel_id);

    let state = governance::state(&late.app, room_id).expect("read the late member's governance");
    let counted = index::counted_key_grants(late.app.store(), &state, epoch_id, Some(late_device))
        .expect("read the late member's sealed keys");
    assert_eq!(counted.len(), 2, "both grants count");
    assert_ne!(
        wrapped_key(&counted[0]),
        good.entry.device.wrapped_key,
        "the garbage grant is tried first"
    );
    let key = late
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, channel_id, late.device(), epoch_id)
        .expect("resolve the late member's key")
        .expect("the good grant gives the key");
    let announced = state
        .channel_key_epoch_by_id(channel_id, epoch_id)
        .expect("the epoch is announced")
        .key_commitment;
    assert_eq!(
        hub_crypto::derive_channel_epoch_key_commitment(&key),
        announced
    );
    assert_eq!(
        view_of(&late, message).reactions,
        vec![chip(THUMBS_UP, 1, false)]
    );
}

/// ADR 0055 plan slice S46a, griefing: a member that reads the channel seals
/// garbage keys to another member's device, each under a smaller operation
/// id than the owner's honest seal. The seals are admitted -- sealing needs
/// read access alone -- but the reader skips every grant that misses the
/// announcement's commitment and still decrypts everything.
#[test]
fn a_member_sealing_garbage_keys_to_others_holds_no_reader_back() {
    let owner = TestAccount::create("s46a-grief-owner");
    let griefer = TestAccount::create("s46a-grief-griefer");
    let reader = TestAccount::create("s46a-grief-reader");
    let (room_id, message) = reaction_before_a_late_join(&owner, &griefer);
    let channel_id = message.channel_id;
    for (a, b) in [(&owner, &reader), (&griefer, &reader)] {
        register_each_other(a, b, room_id);
    }
    join(&owner, &reader, room_id, 1_150);
    for member in [&griefer, &reader] {
        seal_key_sorting_high(&owner, member, room_id, channel_id, 1_200);
    }
    catch_up(&owner, &griefer, room_id, channel_id);

    let reader_device = reader.device().device_id();
    let (good_id, good) = seal_to(
        &owner,
        owner.account_id(),
        room_id,
        channel_id,
        reader_device,
    );
    let epoch_id = good.epoch_id;
    let garbage = ChannelEpochKey::generate(&mut OsEntropy).expect("a garbage key");
    let griefer_authority = griefer
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the griefer's authority");
    let reader_authority = reader
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the reader's authority");
    let grants = epoch_rotation::seal_epoch_to_account(
        griefer.device(),
        &griefer_authority,
        epoch_id,
        &garbage,
        &reader_authority,
        good.entry.recipient_membership_operation_id,
    )
    .expect("seal the garbage key");
    let griefing = seal_sorting_before(&griefer, room_id, channel_id, &grants, good_id, 1_300);
    catch_up(&owner, &reader, room_id, channel_id);
    let report = reader
        .app
        .scoped_rooms()
        .import_operations(room_id, griefing, Vec::new())
        .expect("offer the griefer's seals");
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");

    let state = governance::state(&reader.app, room_id).expect("read the reader's governance");
    let counted = index::counted_key_grants(reader.app.store(), &state, epoch_id, None)
        .expect("read the reader's sealed keys");
    assert!(
        counted
            .iter()
            .any(|counted| counted.grant.grantor_account_id() == griefer.account_id()),
        "the griefer's seal is admitted and counts"
    );
    assert_eq!(
        view_of(&reader, message).reactions,
        vec![chip(THUMBS_UP, 1, false)]
    );
    assert_eq!(
        view_of(&reader, message).content,
        ScopedMessageContent::Available {
            text: Some(LONG_TEXT.to_owned()),
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
        }
    );
}

/// Design section 3.7, O3: a reader whose history of the channel starts at
/// its join (`FROM_GRANT`) never queues content created before it; what
/// follows its join is queued. Both messages are long enough to be queued
/// otherwise (PERF1).
#[test]
fn a_from_grant_reader_queues_nothing_before_its_anchor() {
    let owner = TestAccount::create("s46f-anchor-owner");
    let member = TestAccount::create("s46f-anchor-member");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    register_each_other(&owner, &member, room_id);
    rooms
        .set_history_policy(
            owner.device(),
            room_id,
            RoomHistoryEntitlement::FROM_GRANT,
            1_010,
        )
        .expect("show new members only what follows their join");
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_020)
        .expect("create channel");
    let before = send(&owner, room_id, channel_id, LONG_TEXT, 1_100);
    react(&owner, before, THUMBS_UP, true, 1_110);
    // Past the clock-skew margin after the earlier message (HUNT-sync-3/4).
    join(&owner, &member, room_id, 401_200);
    let after = send(&owner, room_id, channel_id, LONG_TEXT, 401_300);
    catch_up(&owner, &member, room_id, channel_id);

    assert_eq!(
        queued_operations(&member, room_id),
        vec![after.create_operation_id]
    );
}

/// A message of `owner`'s carrying one attachment, sent in `channel_id`
/// with a blob store of its own under `dir`. Consumes `now_ms`.
async fn send_attachment(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    dir: &std::path::Path,
    now_ms: u64,
) -> Message {
    let blobs = FilesystemBlobStore::load(dir.join("blobs"))
        .await
        .expect("load blob store");
    let source = dir.join("file.bin");
    std::fs::write(&source, b"an attachment").expect("write the attachment");
    let attachment = ScopedOutgoingAttachment {
        source_path: source,
        file_name: ContentFileName::new("file.bin".to_owned()).expect("file name"),
        media_type: ContentType::new("application/octet-stream".to_owned()).expect("media type"),
    };
    let sent = owner
        .app
        .scoped_rooms()
        .send_with_attachments(
            owner.device(),
            &blobs,
            room_id,
            channel_id,
            "with a file",
            vec![attachment],
            now_ms,
        )
        .await
        .expect("send a message with an attachment");
    Message {
        room_id,
        channel_id,
        message_id: sent.message_id,
        create_operation_id: sent.operation_id,
    }
}

/// Design test 7 for the per-device views: two devices holding the same
/// content, states and keys derive equal reaction states, chips and
/// attachment references, whatever order the states arrived in -- the owner
/// takes the member's states after its own, the observer the member's
/// first.
#[tokio::test]
async fn two_stores_fed_in_different_orders_derive_equal_rows() {
    let owner = TestAccount::create("s46f-order-owner");
    let member = TestAccount::create("s46f-order-member");
    let observer = TestAccount::create("s46f-order-observer");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    register_each_other(&owner, &member, room_id);
    register_each_other(&owner, &observer, room_id);
    join(&owner, &member, room_id, 1_010);
    // The observer admits the member's acceptance with the Space scope, so
    // it needs the member's authority before its own join.
    register_each_other(&member, &observer, room_id);
    join(&owner, &observer, room_id, 1_040);
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create channel");
    let first = send(&owner, room_id, channel_id, "first", 1_200);
    let dir = tempfile::tempdir().expect("create a blob directory");
    let with_file = send_attachment(&owner, room_id, channel_id, dir.path(), 1_210).await;
    react(&owner, first, HEART, true, 1_220);
    catch_up(&owner, &member, room_id, channel_id);
    react(&member, first, THUMBS_UP, true, 1_300);
    react(&member, first, HEART, true, 1_310);
    react(&member, with_file, THUMBS_UP, true, 1_320);
    react(&member, first, THUMBS_UP, false, 1_330);

    move_states(&member, &owner, room_id, channel_id);
    import_scope(&owner, &observer, room_id, authoring::space_scope(room_id));
    import_scope(
        &owner,
        &observer,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    for lane in authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
        .expect("list the channel's lanes")
    {
        import_scope(&owner, &observer, room_id, lane);
    }
    move_states(&member, &observer, room_id, channel_id);
    catch_up(&owner, &observer, room_id, channel_id);

    assert_eq!(
        view_of(&observer, first).reactions,
        vec![chip(HEART, 2, false)]
    );
    assert_eq!(view_of(&owner, first).reactions, vec![chip(HEART, 2, true)]);
    let owner_rows = derived::derived_rows(owner.app.store()).expect("the owner's rows");
    let observer_rows = derived::derived_rows(observer.app.store()).expect("the observer's rows");
    assert_eq!(owner_rows, observer_rows);
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    assert_eq!(
        derived::message_rows(owner.app.store(), topic, with_file.create_operation_id)
            .expect("count the attachment message's rows"),
        4,
        "a reaction's state, chip and ordered entry, and the references"
    );
    assert!(queue_states(&owner, room_id).is_empty());
    assert!(queue_states(&observer, room_id).is_empty());
}

/// Design section 3.7 and the review's M3: a read after a large backlog --
/// a catch-up of many messages and reactions -- runs one worker transaction
/// of at most the chunk's items and returns without draining the rest,
/// which the worker derives in further transactions of the same bound.
#[test]
fn a_read_after_a_backlog_runs_one_chunk_and_leaves_the_rest() {
    let owner = TestAccount::create("s46f-backlog-owner");
    let member = TestAccount::create("s46f-backlog-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let mut last = None;
    for index in 0..5_u64 {
        let message = send(&owner, room_id, channel_id, LONG_TEXT, 1_100 + 10 * index);
        react(&owner, message, THUMBS_UP, true, 1_105 + 10 * index);
        last = Some(message);
    }
    let last = last.expect("five messages");
    catch_up(&owner, &member, room_id, channel_id);
    assert_eq!(
        queue_states(&member, room_id),
        [0, 0, 0, 0, 0, 3, 3, 3, 3, 3]
    );

    let knobs = member.app.scoped_room_runtime.index_knobs();
    knobs.lower_derive_chunk(3);
    let _ = knobs.take_derives();
    let rooms = member.app.scoped_rooms();
    rooms
        .message_reactors(
            member.device(),
            room_id,
            channel_id,
            last.message_id,
            THUMBS_UP,
            10,
        )
        .expect("list the reactors");
    assert_eq!(
        knobs.take_derives(),
        (3, 1),
        "one transaction of three items"
    );
    assert_eq!(
        queue_states(&member, room_id).len(),
        7,
        "the rest stays queued"
    );

    let mut chunks = 0;
    while !rooms
        .run_decrypt_chunk(member.device(), room_id)
        .expect("run a worker transaction")
        .emptied
    {
        chunks += 1;
        assert!(chunks < 10, "the worker makes progress");
    }
    let (largest, derives) = knobs.take_derives();
    assert!(largest <= 3, "a worker transaction took {largest} items");
    assert!(derives >= 3, "seven items took {derives} transactions");
    assert!(queue_states(&member, room_id).is_empty());
    let reactors = rooms
        .message_reactors(
            member.device(),
            room_id,
            channel_id,
            last.message_id,
            THUMBS_UP,
            10,
        )
        .expect("list the reactors");
    assert_eq!(reactors, vec![owner.account_id()]);
}

/// The review's M7: a publication first stored without its object -- here
/// a message whose lane arrives with no objects -- derives nothing; once the
/// objects arrive, the admission storing them queues the content again and
/// invalidates its channel, and the next read counts the reaction.
#[test]
fn an_objects_refill_re_derives_and_invalidates() {
    let owner = TestAccount::create("s46f-refill-owner");
    let member = TestAccount::create("s46f-refill-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, LONG_TEXT, 1_100);
    react(&owner, message, THUMBS_UP, true, 1_110);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let lanes = authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
        .expect("list the channel's lanes");
    let operations: Vec<_> = lanes
        .iter()
        .flat_map(|lane| {
            authoring::fetch_scope_operations(owner.app.store(), *lane).expect("read the lane")
        })
        .collect();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, Vec::new())
        .expect("import the lanes without their objects");
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(view_of(&member, message).reactions.is_empty());
    assert!(queue_states(&member, room_id).is_empty(), "nothing to open");

    let mut invalidations = member.app.subscribe_state_invalidations();
    for lane in lanes {
        import_scope(&owner, &member, room_id, lane);
    }
    assert_eq!(queue_states(&member, room_id).len(), 1, "queued again");
    let mut invalidated = false;
    while let Ok(invalidation) = invalidations.try_recv() {
        invalidated |=
            invalidation
                .scopes
                .as_slice()
                .contains(&crate::StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                });
    }
    assert!(invalidated, "the channel is invalidated");
    move_states(&owner, &member, room_id, channel_id);
    assert_eq!(
        view_of(&member, message).reactions,
        vec![chip(THUMBS_UP, 1, false)]
    );
}

// ---------------------------------------------------------------------------
// S5: the decrypt fold (`super::index`'s `IndexBatch::derive_folded`).
// ---------------------------------------------------------------------------

/// Every row `account` holds that this device's worker files: reaction
/// states and chips, attachment references, and mentions.
fn worker_rows(account: &TestAccount) -> BTreeMap<(RoomScopedIndexTable, Vec<u8>), Vec<u8>> {
    let store = account.app.store();
    let mut rows = derived::derived_rows(store).expect("read the derived rows");
    for (key, value) in store
        .room_scoped_index_range(
            RoomScopedIndexTable::Mentions,
            &[],
            &[u8::MAX; 256],
            usize::MAX,
        )
        .expect("read the mentions")
    {
        rows.insert((RoomScopedIndexTable::Mentions, key), value);
    }
    rows
}

/// The body `account` reads of `message`, opened with the channel key it
/// resolves.
fn message_body_of(account: &TestAccount, message: Message) -> ChannelMessageBody {
    let scoped = account.app.scoped_rooms();
    let resolved = scoped
        .resolve_message(
            message.room_id,
            message.channel_id,
            message.create_operation_id,
        )
        .expect("resolve the message")
        .expect("the message is held");
    let publication = decode_scoped_channel_publication(&resolved.create).expect("publication");
    let object_id =
        derive_channel_object_commitment_digest(&publication.commitment).expect("object id");
    let object = account
        .app
        .store()
        .room_scoped_object(object_id)
        .expect("read the object")
        .expect("the object is held");
    let epoch_key = scoped
        .resolve_channel_epoch_key(
            message.room_id,
            message.channel_id,
            account.device(),
            publication.epoch_id,
        )
        .expect("resolve the epoch key")
        .expect("the epoch key is held");
    let plaintext = hub_crypto::open_channel_object_with_epoch(
        &epoch_key,
        &publication.commitment,
        &object.ciphertext,
    )
    .expect("open the object");
    ChannelMessageBody::decode(&plaintext).expect("a body decodes")
}

/// `author`'s writer lane of `channel_id`, as `holder` holds it.
fn lane_of(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
) -> RoomScopeIdBody {
    authoring::channel_writer_scopes(&holder.app, room_id, channel_id)
        .expect("list the channel's lanes")
        .into_iter()
        .find(|lane| lane.subject_account_id == Some(author))
        .expect("the author's lane")
}

/// S5: a device that opened a channel's key already derives each new create
/// of another account in the admission storing it -- the attachment
/// references and the mention of the local account its worker would file,
/// filed by the worker's own code -- and publishes the channel once. No
/// decrypt queue row is left, and the worker, handed the same creates
/// again, files exactly the same rows and counts the same mention.
#[tokio::test]
async fn a_folded_create_files_what_the_worker_files() {
    let owner = TestAccount::create("s5-fold-owner");
    let member = TestAccount::create("s5-fold-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    catch_up(&owner, &member, room_id, channel_id);
    // Sending its question opens the channel's key on the member's device.
    let question = send(&member, room_id, channel_id, "a question", 1_100);
    drain_queue(&member, room_id);
    import_scope(
        &member,
        &owner,
        room_id,
        lane_of(&member, room_id, channel_id, member.account_id()),
    );
    let plain = send(&owner, room_id, channel_id, "plain", 1_200);
    let dir = tempfile::tempdir().expect("create a blob directory");
    let with_file = send_attachment(&owner, room_id, channel_id, dir.path(), 1_210).await;
    let answer = owner
        .app
        .scoped_rooms()
        .send_reply(
            owner.device(),
            room_id,
            channel_id,
            "an answer",
            question.create_operation_id,
            1_220,
        )
        .expect("answer the question");

    let knobs = member.app.scoped_room_runtime.index_knobs();
    let _ = knobs.take_published_channels();
    import_scope(
        &owner,
        &member,
        room_id,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    assert!(queue_states(&member, room_id).is_empty(), "nothing is left");
    assert_eq!(
        knobs.take_published_channels(),
        vec![BTreeSet::from([channel_id])],
        "the channel is published once"
    );
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    assert_eq!(
        derived::message_rows(member.app.store(), topic, with_file.create_operation_id)
            .expect("count the attachment message's rows"),
        1,
        "its references"
    );
    let folded = worker_rows(&member);
    assert_eq!(
        folded
            .keys()
            .filter(|(table, _)| *table == RoomScopedIndexTable::Mentions)
            .count(),
        1,
        "the answer mentions the member"
    );
    let history = governance::state(&member.app, room_id)
        .expect("read the member's governance")
        .channel_history(member.account_id(), channel_id)
        .expect("the member reads the channel");
    let mentions = || {
        member
            .app
            .scoped_rooms()
            .unread_mentions(room_id, channel_id, member.account_id(), history)
            .expect("count the mentions")
    };
    assert_eq!(mentions(), (1, false));

    // The worker, handed the same creates, derives each and files alike.
    let epoch = governance::state(&member.app, room_id)
        .expect("read the member's governance")
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id;
    let mut batch = index::IndexBatch::new(&member.app, room_id);
    for create in [
        plain.create_operation_id,
        with_file.create_operation_id,
        answer.operation_id,
    ] {
        derived::queue(batch.rows(), room_id, epoch, create).expect("queue the create");
    }
    let delta = batch.into_delta().expect("the queue rows");
    member
        .app
        .store()
        .commit_room_scoped_index_deferred(&delta)
        .expect("commit the queue rows");
    assert_eq!(queue_states(&member, room_id), [0, 0, 0]);
    let _ = knobs.take_derives();
    assert!(
        member
            .app
            .scoped_rooms()
            .run_decrypt_chunk(member.device(), room_id)
            .expect("run a worker transaction")
            .emptied
    );
    assert_eq!(knobs.take_derives(), (3, 1), "the worker derived all three");
    assert_eq!(worker_rows(&member), folded);
    assert_eq!(mentions(), (1, false));
}

/// S5: a device that has not opened a channel's key this run leaves a new
/// create to its worker, as before; once the worker opened the key, the
/// next create derives in the admission storing it.
#[test]
fn a_create_whose_key_is_not_cached_waits_for_the_worker() {
    let owner = TestAccount::create("s5-miss-owner");
    let member = TestAccount::create("s5-miss-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let first = send(&owner, room_id, channel_id, LONG_TEXT, 1_100);
    catch_up(&owner, &member, room_id, channel_id);
    assert_eq!(
        queued_operations(&member, room_id),
        vec![first.create_operation_id]
    );
    let chunk = member
        .app
        .scoped_rooms()
        .run_decrypt_chunk(member.device(), room_id)
        .expect("run a worker transaction");
    assert!(chunk.emptied, "{chunk:?}");
    assert_eq!(chunk.channels, BTreeSet::from([channel_id]));

    let second = send(&owner, room_id, channel_id, LONG_TEXT, 1_200);
    let knobs = member.app.scoped_room_runtime.index_knobs();
    let _ = knobs.take_published_channels();
    catch_up(&owner, &member, room_id, channel_id);
    assert!(
        queue_states(&member, room_id).is_empty(),
        "the second derived in its admission"
    );
    assert_eq!(
        knobs.take_published_channels(),
        vec![BTreeSet::from([channel_id])]
    );
    assert_eq!(view_of(&member, second).message_id, second.message_id);
}

/// S5: what the fold does not take stays the worker's on a device holding
/// the channel's key: an edit, and a create its edit revises in the same
/// admission, are both queued, and the worker derives them as before.
#[test]
fn an_edit_and_the_create_it_revises_stay_queued_with_the_key_held() {
    let owner = TestAccount::create("s5-edit-owner");
    let member = TestAccount::create("s5-edit-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    catch_up(&owner, &member, room_id, channel_id);
    // Sending opens the channel's key on the member's device.
    send(&member, room_id, channel_id, "hello", 1_100);
    drain_queue(&member, room_id);
    let message = send(&owner, room_id, channel_id, LONG_TEXT, 1_200);
    let edit = owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            message.create_operation_id,
            "an edited message",
            &[],
            1_210,
        )
        .expect("edit the message");
    catch_up(&owner, &member, room_id, channel_id);
    let queued: BTreeSet<RoomOperationId> =
        queued_operations(&member, room_id).into_iter().collect();
    assert_eq!(
        queued,
        BTreeSet::from([message.create_operation_id, edit.operation_id])
    );
    assert!(
        member
            .app
            .scoped_rooms()
            .run_decrypt_chunk(member.device(), room_id)
            .expect("run a worker transaction")
            .emptied
    );
    assert!(queue_states(&member, room_id).is_empty());
}

/// S5 review: a fold whose derivation fails writes nothing of it -- no
/// references, no mention -- and leaves it to the worker, and the admission
/// still commits; the worker then files the rows.
#[tokio::test]
async fn a_failed_fold_writes_nothing_and_queues_the_create() {
    let owner = TestAccount::create("s5-failed-owner");
    let member = TestAccount::create("s5-failed-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    catch_up(&owner, &member, room_id, channel_id);
    // Sending opens the channel's key on the member's device.
    send(&member, room_id, channel_id, "hello", 1_100);
    let dir = tempfile::tempdir().expect("create a blob directory");
    let with_file = send_attachment(&owner, room_id, channel_id, dir.path(), 1_200).await;

    let knobs = member.app.scoped_room_runtime.index_knobs();
    knobs.fail_folds(true);
    let report = import_scope(
        &owner,
        &member,
        room_id,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    knobs.fail_folds(false);
    assert!(
        report.admitted.contains(&with_file.create_operation_id),
        "{report:?}"
    );
    assert!(
        queued_operations(&member, room_id).contains(&with_file.create_operation_id),
        "the create waits for the worker"
    );
    assert!(worker_rows(&member).is_empty(), "nothing of it is written");
    assert!(
        member
            .app
            .scoped_rooms()
            .run_decrypt_chunk(member.device(), room_id)
            .expect("run a worker transaction")
            .emptied
    );
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    assert_eq!(
        derived::message_rows(member.app.store(), topic, with_file.create_operation_id)
            .expect("count the attachment message's rows"),
        1,
        "the worker files its references"
    );
}

/// S5 review: the fold matches the local account's name as it is when the
/// create arrives, as the worker matches it when it runs: a rename made
/// before the admission counts. (A Space admission never carries the local
/// account's own profile; it changes on this device alone.)
#[test]
fn a_fold_matches_the_local_accounts_current_name() {
    let owner = TestAccount::create("s5-name-owner");
    let member = TestAccount::create("s5-name-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    catch_up(&owner, &member, room_id, channel_id);
    // Sending opens the channel's key on the member's device.
    send(&member, room_id, channel_id, "hello", 1_100);
    drain_queue(&member, room_id);
    member
        .app
        .profile_authoring()
        .set(
            member.device(),
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Deniz".to_owned())
                    .expect("a display name"),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            500,
        )
        .expect("rename the member");
    member
        .app
        .rebuild_account_view(member.account_id())
        .expect("rebuild the account view");
    send(&owner, room_id, channel_id, "hello @Deniz", 1_200);
    import_scope(
        &owner,
        &member,
        room_id,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    assert!(
        queue_states(&member, room_id).is_empty(),
        "the admission folded it"
    );
    assert_eq!(
        worker_rows(&member)
            .keys()
            .filter(|(table, _)| *table == RoomScopedIndexTable::Mentions)
            .count(),
        1,
        "the new name is mentioned"
    );
}
/// PF-2: a name mention raises the flag only while its `Mentions` row is
/// new; planning the same held message again (an edit, a re-fold or a
/// rebuild) does not. A role mention has no row to compare against, so it
/// raises the flag on every plan.
#[test]
fn a_held_name_mention_does_not_raise_the_flag_again() {
    let owner = TestAccount::create("pf2-mention-owner");
    let member = TestAccount::create("pf2-mention-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    catch_up(&owner, &member, room_id, channel_id);
    member
        .app
        .profile_authoring()
        .set(
            member.device(),
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Deniz".to_owned())
                    .expect("a display name"),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            1_100,
        )
        .expect("rename the member");
    member
        .app
        .rebuild_account_view(member.account_id())
        .expect("rebuild the account view");
    let moderators = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            "Moderators",
            hub_core::room_permissions::RoomPermissions::KICK,
            Default::default(),
            1_200,
        )
        .expect("define the role");
    owner
        .app
        .scoped_rooms()
        .assign_role(
            owner.device(),
            room_id,
            moderators,
            member.account_id(),
            1_210,
        )
        .expect("assign the role");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let named = send(&owner, room_id, channel_id, "hello @Deniz", 1_300);
    let role = send(&owner, room_id, channel_id, "@Moderators please", 1_310);
    import_scope(
        &owner,
        &member,
        room_id,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );

    let mut batch = index::IndexBatch::new(&member.app, room_id);
    let named_item = batch
        .derivable(named.create_operation_id)
        .expect("judge the named message")
        .expect("the named message derives");
    let named_body = message_body_of(&member, named);
    let first = derived::plan_revision(&mut batch, &named_item, Some(&named_body))
        .expect("plan the named mention");
    assert!(
        first.mentions_reader(),
        "the new name mention raises the flag"
    );
    first.apply(batch.rows());
    let again = derived::plan_revision(&mut batch, &named_item, Some(&named_body))
        .expect("plan the held name mention again");
    assert!(
        !again.mentions_reader(),
        "a held name mention does not raise the flag again"
    );

    let role_item = batch
        .derivable(role.create_operation_id)
        .expect("judge the role message")
        .expect("the role message derives");
    let role_body = message_body_of(&member, role);
    for _ in 0..2 {
        let planned = derived::plan_revision(&mut batch, &role_item, Some(&role_body))
            .expect("plan the role mention");
        assert!(
            planned.mentions_reader(),
            "a role mention has no row to compare against, so it raises the flag every time"
        );
        planned.apply(batch.rows());
    }
}

/// PM-1: a message naming a role the local account holds raises the
/// channel's mention flag, so the watcher reads it, and files no `Mentions`
/// row: the mention list keeps its meaning.
#[test]
fn a_role_mention_raises_the_channels_mention_flag_without_a_mention_row() {
    let owner = TestAccount::create("pm1-role-owner");
    let member = TestAccount::create("pm1-role-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let moderators = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            "Moderators",
            hub_core::room_permissions::RoomPermissions::KICK,
            Default::default(),
            1_100,
        )
        .expect("define the role");
    owner
        .app
        .scoped_rooms()
        .assign_role(
            owner.device(),
            room_id,
            moderators,
            member.account_id(),
            1_110,
        )
        .expect("assign the role");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    send(&owner, room_id, channel_id, "@Moderators please", 1_200);
    catch_up(&owner, &member, room_id, channel_id);

    let chunk = member
        .app
        .scoped_rooms()
        .run_decrypt_chunk(member.device(), room_id)
        .expect("run a worker transaction");
    assert!(
        chunk.mentioned.contains(&channel_id),
        "the channel is in the mentioned set"
    );
    let mut invalidations = member.app.subscribe_state_invalidations();
    derived::publish_channels(&member.app, room_id, &chunk.channels, &chunk.mentioned);
    let mut flagged = false;
    while let Ok(invalidation) = invalidations.try_recv() {
        flagged |= invalidation.scopes.as_slice().contains(
            &crate::StateInvalidationScope::SpaceChannelMention {
                room_id,
                channel_id,
            },
        );
    }
    assert!(flagged, "the invalidation names the mention");
    let history = governance::state(&member.app, room_id)
        .expect("read the member's governance")
        .channel_history(member.account_id(), channel_id)
        .expect("the member reads the channel");
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .unread_mentions(room_id, channel_id, member.account_id(), history)
            .expect("count the mentions"),
        (0, false),
        "a role mention files no row"
    );
}

/// PF-3: the fold path raises the role mention's flag too: the member holds
/// the channel key (it sent a message), so the admission folds the owner's
/// "@Moderators" create, leaves no queue row, files no `Mentions` row and
/// publishes the channel with its mention invalidation.
#[test]
fn a_folded_role_mention_raises_the_channels_mention_flag_without_a_mention_row() {
    let owner = TestAccount::create("pf3-role-owner");
    let member = TestAccount::create("pf3-role-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    catch_up(&owner, &member, room_id, channel_id);
    // Sending opens the channel's key on the member's device, so the
    // admission below can fold the owner's create instead of queueing it.
    send(&member, room_id, channel_id, "hello", 1_100);
    drain_queue(&member, room_id);
    let moderators = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            "Moderators",
            hub_core::room_permissions::RoomPermissions::KICK,
            Default::default(),
            1_200,
        )
        .expect("define the role");
    owner
        .app
        .scoped_rooms()
        .assign_role(
            owner.device(),
            room_id,
            moderators,
            member.account_id(),
            1_210,
        )
        .expect("assign the role");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let mut invalidations = member.app.subscribe_state_invalidations();
    send(&owner, room_id, channel_id, "@Moderators please", 1_300);
    import_scope(
        &owner,
        &member,
        room_id,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    assert!(
        queue_states(&member, room_id).is_empty(),
        "the admission folded it"
    );
    let mut flagged = false;
    while let Ok(invalidation) = invalidations.try_recv() {
        flagged |= invalidation.scopes.as_slice().contains(
            &crate::StateInvalidationScope::SpaceChannelMention {
                room_id,
                channel_id,
            },
        );
    }
    assert!(
        flagged,
        "the admission's invalidation names the role mention"
    );
    assert_eq!(
        worker_rows(&member)
            .keys()
            .filter(|(table, _)| *table == RoomScopedIndexTable::Mentions)
            .count(),
        0,
        "a role mention files no row"
    );
}

// ---------------------------------------------------------------------------
// #51: latest-state reaction records (`super::reaction_states`).
// ---------------------------------------------------------------------------

/// Every state `account` holds of `channel_id`, as records.
fn records(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<hub_core::room_scoped_reaction::RoomScopedReactionState> {
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    reaction_states::channel_records(account.app.store(), topic).expect("read the states")
}

/// Ten toggles leave one state per (message, reactor), and two readers fed
/// its revisions in opposite orders hold the same latest one: the greater
/// `(revision, device)` wins, never the clock, and an older one is not
/// taken once a newer is held.
#[test]
fn toggles_keep_one_state_and_readers_converge_in_any_order() {
    let owner = TestAccount::create("r51-converge-owner");
    let first = TestAccount::create("r51-converge-first");
    let second = TestAccount::create("r51-converge-second");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    register_each_other(&owner, &first, room_id);
    register_each_other(&owner, &second, room_id);
    join(&owner, &first, room_id, 1_010);
    register_each_other(&first, &second, room_id);
    join(&owner, &second, room_id, 1_040);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create channel");
    let message = send(&owner, room_id, channel_id, "toggle me", 1_200);
    catch_up(&owner, &first, room_id, channel_id);
    catch_up(&owner, &second, room_id, channel_id);

    let lane_operations = || {
        authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
            .expect("list the lanes")
            .into_iter()
            .map(|lane| {
                authoring::fetch_scope_operations(owner.app.store(), lane)
                    .expect("read the lane")
                    .len()
            })
            .sum::<usize>()
    };
    let before = lane_operations();
    let mut revisions = Vec::new();
    for toggle in 0..10_u64 {
        // The clock runs backwards: the revision alone decides.
        react(
            &owner,
            message,
            THUMBS_UP,
            toggle.is_multiple_of(2),
            9_000 - toggle,
        );
        revisions.extend(records(&owner, room_id, channel_id));
    }
    react(&owner, message, HEART, true, 8_000);
    revisions.extend(records(&owner, room_id, channel_id));
    assert_eq!(records(&owner, room_id, channel_id).len(), 1, "one state");
    assert_eq!(
        lane_operations(),
        before,
        "the toggles wrote no lane operation"
    );

    let rooms = |account: &TestAccount| account.app.scoped_rooms();
    for record in revisions.iter().cloned() {
        rooms(&first)
            .receive_reaction_states(room_id, vec![record])
            .expect("the first reader takes the states in order");
    }
    for record in revisions.iter().rev().cloned() {
        let taken = rooms(&second)
            .receive_reaction_states(room_id, vec![record])
            .expect("the second reader takes the newest first");
        assert!(taken.len() <= 1);
    }
    assert_eq!(
        records(&first, room_id, channel_id),
        records(&second, room_id, channel_id)
    );
    assert_eq!(
        records(&first, room_id, channel_id)[0].unsigned.revision,
        11
    );
    for reader in [&first, &second] {
        assert_eq!(
            view_of(reader, message).reactions,
            vec![chip(HEART, 1, false)]
        );
    }
    assert_eq!(
        derived::derived_rows(first.app.store()).expect("the first reader's rows"),
        derived::derived_rows(second.app.store()).expect("the second reader's rows")
    );
}

/// A kicked reactor's reactions stop counting at once: the kick's loss
/// queues a recount of that reactor's states alone, and a state it signs
/// later is not taken.
#[test]
fn a_kicked_reactor_stops_counting() {
    let owner = TestAccount::create("r51-kick-owner");
    let member = TestAccount::create("r51-kick-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "react", 1_100);
    let other = send(&owner, room_id, channel_id, "and here", 1_110);
    catch_up(&owner, &member, room_id, channel_id);
    react(&member, message, THUMBS_UP, true, 1_200);
    react(&member, other, HEART, true, 1_210);
    react(&owner, message, THUMBS_UP, true, 1_220);
    move_states(&member, &owner, room_id, channel_id);
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![chip(THUMBS_UP, 2, true)]
    );
    assert_eq!(
        view_of(&owner, other).reactions,
        vec![chip(HEART, 1, false)]
    );

    owner
        .app
        .scoped_rooms()
        .kick_member(owner.device(), room_id, member.account_id(), 1_300)
        .expect("kick the member");
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![chip(THUMBS_UP, 1, true)]
    );
    assert!(view_of(&owner, other).reactions.is_empty());

    react(&member, message, HEART, true, 1_400);
    let late = records(&member, room_id, channel_id);
    assert!(
        owner
            .app
            .scoped_rooms()
            .receive_reaction_states(room_id, late)
            .expect("offer the late states")
            .is_empty(),
        "a non-member's state is not taken"
    );
}

/// A reactor holds at most twenty emoji on a message, and a message shows
/// at most twenty chips: the most counted, then the earliest reacted.
#[test]
fn twenty_emoji_per_state_and_twenty_chips_per_message() {
    let owner = TestAccount::create("r51-cap-owner");
    let member = TestAccount::create("r51-cap-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "many", 1_100);
    catch_up(&owner, &member, room_id, channel_id);
    let emoji: Vec<String> = (0x1F600_u32..0x1F615)
        .map(|point| char::from_u32(point).expect("an emoji").to_string())
        .collect();
    for (index, value) in emoji.iter().take(20).enumerate() {
        react(&owner, message, value, true, 1_200 + index as u64);
    }
    assert!(matches!(
        owner.app.scoped_rooms().set_reaction(
            owner.device(),
            room_id,
            channel_id,
            message.message_id,
            &emoji[20],
            true,
            1_300,
        ),
        Err(ScopedRoomError::Reaction(
            ChannelReactionError::TooManyEmoji
        ))
    ));
    react(&member, message, &emoji[20], true, 1_310);
    react(&member, message, &emoji[0], true, 1_320);
    move_states(&member, &owner, room_id, channel_id);
    let chips = view_of(&owner, message).reactions;
    assert_eq!(chips.len(), 20);
    assert!(chips.iter().all(|chip| chip.emoji != emoji[20]));
    assert_eq!(chips[0], chip(&emoji[0], 2, true));
    // R5-A-01: the emoji past the cap still counts, so a chip leaving
    // shows it, as on any device holding the same states.
    react(&owner, message, &emoji[1], false, 1_330);
    let chips = view_of(&owner, message).reactions;
    assert_eq!(chips.len(), 20);
    assert!(chips.iter().all(|chip| chip.emoji != emoji[1]));
    assert_eq!(chips[19], chip(&emoji[20], 1, false));
}

// ---------------------------------------------------------------------------
// #51 catch-up: reaction states asked for by summary
// (`super::reaction_sync`).
// ---------------------------------------------------------------------------

/// Every frame kind `frames` holds now.
fn drained(
    frames: &mut tokio::sync::mpsc::UnboundedReceiver<super::sync::QueuedFrame>,
) -> Vec<hub_core::room_scoped_session::RoomScopedFrameKind> {
    let mut kinds = Vec::new();
    while let Ok(queued) = frames.try_recv() {
        kinds.push(queued.frame.kind);
    }
    kinds
}

/// `asker`'s session-start wants to `holder`, `holder`'s answer to them and
/// `asker` taking it: what a session's frames carry, run by hand. Returns
/// how many states the answer carried.
fn session_catch_up(asker: &TestAccount, holder: &TestAccount, room_id: RoomId) -> usize {
    use hub_core::room_scoped_session::RoomScopedFrameKind;
    let (queue, mut frames) = super::sync::WriterQueue::new_for_test();
    reaction_sync::session_started(&asker.app, room_id, holder.account_id(), &queue, None);
    let (answer_queue, mut answers) = super::sync::WriterQueue::new_for_test();
    let mut budget = reaction_sync::AnswerBudget::default();
    for kind in drained(&mut frames) {
        let RoomScopedFrameKind::ReactionStatesWant { topic, targets, .. } = kind else {
            panic!("a session start sends wants only");
        };
        let targets: Vec<_> = targets
            .as_slice()
            .iter()
            .map(|summary| (summary.target, Some((summary.count, summary.digest))))
            .collect();
        reaction_sync::serve(
            &holder.app,
            room_id,
            asker.account_id(),
            &answer_queue,
            topic,
            &targets,
            &mut budget,
            None,
        );
    }
    let mut carried = 0;
    for kind in drained(&mut answers) {
        let RoomScopedFrameKind::ReactionStates { states, .. } = kind else {
            panic!("an answer carries states only");
        };
        carried += states.len();
        asker
            .app
            .scoped_rooms()
            .receive_reaction_states(room_id, states.into_inner())
            .expect("take the answer");
    }
    carried
}

/// A member that missed a reaction live -- no session reached it -- gets it
/// once a session with a holder starts: its want names the message with an
/// empty summary, and the holder answers with its state. Asked again with
/// equal summaries, the holder answers nothing, so a steady state sends no
/// states.
#[test]
fn a_session_start_brings_a_missed_state_and_then_sends_none() {
    let owner = TestAccount::create("r51-catch-up-owner");
    let member = TestAccount::create("r51-catch-up-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "react later", 1_100);
    catch_up(&owner, &member, room_id, channel_id);
    // The reaction comes after the catch-up: the member never hears of it.
    react(&owner, message, THUMBS_UP, true, 1_200);
    react(&owner, message, HEART, true, 1_210);
    assert!(view_of(&member, message).reactions.is_empty());
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let summary = |account: &TestAccount| {
        reaction_states::summary(account.app.store(), topic, message.create_operation_id)
            .expect("read the summary")
    };
    assert_eq!(summary(&owner).0, 1, "one state, whatever its revisions");
    assert_eq!(summary(&member).0, 0);

    assert_eq!(session_catch_up(&member, &owner, room_id), 1);
    assert_eq!(summary(&member), summary(&owner));
    assert_eq!(
        view_of(&member, message).reactions,
        vec![chip(THUMBS_UP, 1, false), chip(HEART, 1, false)]
    );
    assert_eq!(
        session_catch_up(&member, &owner, room_id),
        0,
        "equal summaries answer nothing"
    );
}

/// Plan slice S1: an app room's writer lanes carry messages and reactions,
/// so a session start asks for its reaction states like a text channel's.
#[test]
fn a_session_start_catches_up_an_app_rooms_reactions() {
    let owner = TestAccount::create("r51-app-catch-up-owner");
    let member = TestAccount::create("r51-app-catch-up-member");
    let (room_id, _text) = room_with_member(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_of_type(
            owner.device(),
            room_id,
            "app",
            RoomChannelType::APP,
            None,
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            2_000,
        )
        .expect("create the app room");
    catch_up(&owner, &member, room_id, channel_id);
    super::test_support::finish_deferred_index(&member.app, room_id);
    let message = send(&owner, room_id, channel_id, "react later", 2_100);
    catch_up(&owner, &member, room_id, channel_id);
    super::test_support::finish_deferred_index(&member.app, room_id);
    react(&owner, message, THUMBS_UP, true, 2_200);
    assert!(view_of(&member, message).reactions.is_empty());
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    assert_eq!(
        reaction_states::summary(member.app.store(), topic, message.create_operation_id)
            .expect("the member's summary")
            .0,
        0
    );
    assert_eq!(session_catch_up(&member, &owner, room_id), 1);
    assert_eq!(
        reaction_states::summary(member.app.store(), topic, message.create_operation_id)
            .expect("the member's summary"),
        reaction_states::summary(owner.app.store(), topic, message.create_operation_id)
            .expect("the holder's summary")
    );
}

/// A session's answers stop at its budget: a burst, then what the rate
/// refilled, never more.
#[test]
fn a_sessions_answers_stop_at_its_budget() {
    let mut budget = reaction_sync::AnswerBudget::default();
    let start = tokio::time::Instant::now();
    assert_eq!(budget.take(400, start), 400);
    assert_eq!(budget.take(400, start), 112, "the rest of the burst of 512");
    assert_eq!(budget.take(400, start), 0);
    for tenth in 1..10 {
        assert_eq!(
            budget.take(400, start + std::time::Duration::from_millis(tenth * 100)),
            0
        );
    }
    let later = start + std::time::Duration::from_secs(2);
    assert_eq!(budget.take(400, later), 64, "two seconds at 32 a second");
    let much_later = later + std::time::Duration::from_secs(3_600);
    assert_eq!(budget.take(10_000, much_later), 512, "never past the burst");
}

/// Owner decision 2026-10-19: a reactor who leaves or is kicked loses its
/// reactions on every device, in either arrival order -- the owner held the
/// state before the departure and drops it, the observer learns of the
/// departure first and refuses the state -- and both end with equal
/// summaries. Rejoined, its new reaction shows again.
fn a_departed_reactors_reactions_go_everywhere(leave: bool) {
    let name = if leave { "leave" } else { "kick" };
    let owner = TestAccount::create(&format!("r51-{name}-owner"));
    let member = TestAccount::create(&format!("r51-{name}-member"));
    let observer = TestAccount::create(&format!("r51-{name}-observer"));
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    register_each_other(&owner, &member, room_id);
    register_each_other(&owner, &observer, room_id);
    join(&owner, &member, room_id, 1_010);
    register_each_other(&member, &observer, room_id);
    join(&owner, &observer, room_id, 1_040);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create channel");
    let message = send(&owner, room_id, channel_id, "react, then go", 1_200);
    catch_up(&owner, &member, room_id, channel_id);
    catch_up(&owner, &observer, room_id, channel_id);
    react(&member, message, THUMBS_UP, true, 1_300);
    react(&owner, message, THUMBS_UP, true, 1_310);
    move_states(&member, &owner, room_id, channel_id);
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![chip(THUMBS_UP, 2, true)]
    );

    if leave {
        member
            .app
            .scoped_rooms()
            .leave_space(member.device(), room_id, 1_400)
            .expect("the member leaves");
        import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    } else {
        owner
            .app
            .scoped_rooms()
            .kick_member(owner.device(), room_id, member.account_id(), 1_400)
            .expect("kick the member");
    }
    // The observer holds the departure before any state.
    import_scope(&owner, &observer, room_id, authoring::space_scope(room_id));
    move_states(&member, &observer, room_id, channel_id);
    move_states(&owner, &observer, room_id, channel_id);
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let summary = |account: &TestAccount| {
        reaction_states::summary(account.app.store(), topic, message.create_operation_id)
            .expect("read the summary")
    };
    for account in [&owner, &observer] {
        assert_eq!(
            view_of(account, message).reactions,
            vec![chip(
                THUMBS_UP,
                1,
                account.account_id() == owner.account_id()
            )],
            "{name}: the departed reaction is gone and the chip recounted"
        );
        assert!(
            reaction_states::stored(
                account.app.store(),
                topic,
                message.create_operation_id,
                member.account_id(),
            )
            .expect("read the state")
            .is_none()
        );
    }
    assert_eq!(
        summary(&owner),
        summary(&observer),
        "{name}: summaries match"
    );
    assert_eq!(summary(&owner).0, 1);

    // Back through a fresh invite, a new reaction shows again.
    join(&owner, &member, room_id, 1_500);
    import_scope(&owner, &observer, room_id, authoring::space_scope(room_id));
    assert!(
        view_of(&member, message)
            .reactions
            .iter()
            .all(|chip| !chip.reacted_by_me)
    );
    react(&member, message, HEART, true, 1_600);
    move_states(&member, &owner, room_id, channel_id);
    move_states(&member, &observer, room_id, channel_id);
    for account in [&owner, &observer] {
        assert_eq!(
            view_of(account, message).reactions,
            vec![
                chip(THUMBS_UP, 1, account.account_id() == owner.account_id()),
                chip(HEART, 1, false)
            ],
            "{name}: the rejoined member's new reaction shows"
        );
    }
    assert_eq!(summary(&owner), summary(&observer));
}

#[test]
fn a_kicked_reactors_reactions_go_everywhere_and_come_back_after_a_rejoin() {
    a_departed_reactors_reactions_go_everywhere(false);
}

#[test]
fn a_leaving_reactors_reactions_go_everywhere_and_come_back_after_a_rejoin() {
    a_departed_reactors_reactions_go_everywhere(true);
}

#[test]
fn a_backdated_reaction_counts_no_earlier_than_its_target_message() {
    let owner = TestAccount::create("reaction-time-owner");
    let reader = TestAccount::create("reaction-time-reader");
    let (room, channel) = room_with_member(&owner, &reader, 1_000);
    let message = send(&owner, room, channel, "target", 2_000);
    catch_up(&owner, &reader, room, channel);
    react(&owner, message, THUMBS_UP, true, 1);
    let signed = records(&owner, room, channel);
    reader
        .app
        .scoped_rooms()
        .receive_reaction_states(room, signed)
        .unwrap();
    assert_eq!(
        view_of(&reader, message).reactions,
        [chip(THUMBS_UP, 1, false)]
    );
    let topic = index::channel_topic(room, channel).unwrap();
    let stored = reaction_states::stored(
        reader.app.store(),
        topic,
        message.create_operation_id,
        owner.account_id(),
    )
    .unwrap()
    .unwrap();
    let target_time = index::IndexBatch::new(&reader.app, room)
        .reaction_target(message.create_operation_id)
        .unwrap()
        .unwrap()
        .created_at_ms;
    assert!(target_time >= 2_000);
    assert_eq!(stored.set, [(THUMBS_UP.to_owned(), target_time)]);
    assert_eq!(
        reaction_states::stored(
            owner.app.store(),
            topic,
            message.create_operation_id,
            owner.account_id()
        )
        .unwrap()
        .unwrap()
        .set,
        stored.set
    );
}

/// A purge window bounds the messages it covers. It must not drop the subject's reactions
/// or votes on older messages: only the covered targets' own reaction rows go.
#[test]
fn a_windowed_purge_keeps_reactions_on_messages_before_its_window() {
    let owner = TestAccount::create("dataloss-purge-owner");
    let member = TestAccount::create("dataloss-purge-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 9_000_000);
    let message = send(
        &owner,
        room_id,
        channel_id,
        "before the purge window",
        10_000_000,
    );
    catch_up(&owner, &member, room_id, channel_id);
    react(&member, message, THUMBS_UP, true, 10_000_100);
    move_states(&member, &owner, room_id, channel_id);
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![chip(THUMBS_UP, 1, false)]
    );
    owner
        .app
        .scoped_rooms()
        .purge_member_messages(
            owner.device(),
            room_id,
            member.account_id(),
            ScopedPurgeWindow::LastHour,
            10_000_000 + 3_600_001,
        )
        .expect("purge the member's last hour");
    for _ in 0..4 {
        super::purge::continue_moderation_deletion(&owner.app, room_id);
        owner
            .app
            .scoped_rooms()
            .run_decrypt_chunk(owner.device(), room_id)
            .unwrap();
    }
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![chip(THUMBS_UP, 1, false)],
        "a windowed purge dropped a reaction on a message outside its window"
    );
}
