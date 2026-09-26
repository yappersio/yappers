//! In-process tests for ADR 0055 plan slice S42c: reactions -- what counts,
//! for whom, in which order, what a device cannot decrypt and what a
//! deletion hides -- and pins. Accounts exchange operations with
//! [`super::ScopedRoomUseCases::import_operations`], so every admission step
//! is explicit; no session or runtime runs, so every test authors against
//! small constants. `TestAccount` and the fixtures are trimmed copies of
//! `history_tests.rs`' own, per its doc comment about copying rather than
//! sharing helpers across sibling test modules.

use std::sync::Arc;

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    channel_reaction::ChannelReactionError,
    ids::{AccountId, RoomChannelId, RoomId, RoomMessageId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedImportReport, ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageView,
    ScopedReactionSummary, ScopedRoomError, authoring,
};

const THUMBS_UP: &str = "\u{1f44d}";
const HEART: &str = "\u{2764}\u{fe0f}";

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
) -> ScopedImportReport {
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
    } = message;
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
    // The member's reaction names a message in the owner's lane, which the
    // owner admitted in an earlier batch.
    let member_lanes = authoring::channel_writer_scopes(&member.app, room_id, channel_id)
        .expect("list the member's lanes");
    for lane in member_lanes {
        let report = import_scope(&member, &owner, room_id, lane);
        assert!(report.pending.is_empty(), "{report:?}");
    }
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
            .pinned_messages(device, room_id, channel_id)
            .expect("list the pinned messages")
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
        .pinned_messages(device, room_id, channel_id)
        .expect("list the pinned messages")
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

/// A toggle that changes nothing authors nothing: adding a reaction that
/// already counts, or withdrawing one that already does not, returns the
/// deciding reaction's own operation id, and withdrawing a reaction never
/// made is refused.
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
    let toggle = |emoji: &str, present, at_ms| {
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
    let written = || {
        authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
            .expect("list the channel's lanes")
            .into_iter()
            .map(|lane| {
                authoring::fetch_scope_operations(owner.app.store(), lane)
                    .expect("read the lane")
                    .len()
            })
            .sum::<usize>()
    };

    let added = toggle(THUMBS_UP, true, 1_100).expect("add the reaction");
    let before = written();
    let again = toggle(THUMBS_UP, true, 1_110).expect("add it again");
    assert_eq!(again, added);
    assert_eq!(written(), before);

    let withdrawn = toggle(THUMBS_UP, false, 1_120).expect("withdraw the reaction");
    assert_ne!(withdrawn, added);
    let before = written();
    assert_eq!(
        toggle(THUMBS_UP, false, 1_130).expect("withdraw it again"),
        withdrawn
    );
    assert!(matches!(
        toggle(HEART, false, 1_140),
        Err(ScopedRoomError::ReactionNotFound { .. })
    ));
    assert_eq!(written(), before);
    assert!(view_of(&owner, message).reactions.is_empty());
}

/// A reaction refused for its message opens no writer lane: every refusal
/// is decided against the channel's content fold before anything is
/// written.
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
    assert_eq!(member_lanes(), 1);
}
