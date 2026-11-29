//! In-process tests for test round 1, T20: replies in Space channels -- the
//! target a reply resolves to as it is edited, deleted or missing, the
//! mention of its author, the refusal of a target in another channel, and
//! the page around a message a reply jumps to. Accounts exchange operations
//! with [`super::ScopedRoomUseCases::import_operations`], so every admission
//! step is explicit; no session or runtime runs, so every test authors
//! against small constants. `TestAccount` and the fixtures are trimmed copies
//! of `reactions_tests.rs`' own, per `history_tests.rs`' doc comment about
//! copying rather than sharing helpers across sibling test modules.

use std::sync::Arc;

use hub_core::{
    channel_message_payload::ChannelMessageBody,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedAdmissionReport, ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageReply,
    ScopedMessageView, ScopedReplyState, ScopedRoomError, authoring,
};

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

/// `member` joins `room_id` through an invite by `owner`. Consumes
/// `at_ms ..= at_ms + 20`.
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
/// whose key reached both, and which `member` holds. Consumes
/// `at_ms ..= at_ms + 40`.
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
    catch_up(owner, member, room_id, channel_id);
    (room_id, channel_id)
}

/// Sends `text` in `channel_id` as `author`, answering `reply_to` when
/// given, opening its writer lane first; returns the message's create
/// operation id.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    reply_to: Option<RoomOperationId>,
    now_ms: u64,
) -> RoomOperationId {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    let sent = match reply_to {
        Some(target) => {
            scoped.send_reply(author.device(), room_id, channel_id, text, target, now_ms)
        }
        None => scoped.send_text(author.device(), room_id, channel_id, text, now_ms),
    };
    sent.expect("send a message").operation_id
}

/// `account`'s view of the message `create_operation_id` creates.
fn view_of(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> ScopedMessageView {
    account
        .app
        .scoped_rooms()
        .scoped_message_view(account.device(), room_id, channel_id, create_operation_id)
        .expect("read the message")
        .expect("the message shows")
}

/// The name `account`'s member list gives `named`.
fn member_name(account: &TestAccount, room_id: RoomId, named: AccountId) -> Option<String> {
    account
        .app
        .scoped_rooms()
        .space_members(room_id)
        .expect("list the members")
        .into_iter()
        .find(|member| member.account_id == named)
        .expect("a member")
        .display_name
}

fn available(
    author_account_id: AccountId,
    author_display_name: Option<String>,
    excerpt: &str,
    mentions_reader: bool,
) -> ScopedReplyState {
    ScopedReplyState::Available {
        author_account_id,
        author_display_name,
        excerpt: excerpt.to_owned(),
        has_attachments: false,
        mentions_reader,
    }
}

#[test]
fn a_reply_resolves_its_target_once_held_and_mentions_only_the_answered_author() {
    let owner = TestAccount::create("t20-mention-owner");
    let member = TestAccount::create("t20-mention-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let lunch = send(&owner, room_id, channel_id, "lunch?\nat noon", None, 1_100);

    // The member names a message it does not hold yet: the reply is kept,
    // and reads as missing until the target arrives.
    let reply = send(&member, room_id, channel_id, "coming", Some(lunch), 1_200);
    assert_eq!(
        view_of(&member, room_id, channel_id, reply).reply_to,
        Some(ScopedMessageReply {
            target_operation_id: lunch,
            state: ScopedReplyState::Missing,
            expression: None,
            command: None,
        })
    );

    catch_up(&owner, &member, room_id, channel_id);
    let owner_name = member_name(&member, room_id, owner.account_id());
    assert_eq!(
        view_of(&member, room_id, channel_id, reply)
            .reply_to
            .map(|reply| reply.state),
        Some(available(owner.account_id(), owner_name, "lunch?", false))
    );

    catch_up(&member, &owner, room_id, channel_id);
    let owner_name = member_name(&owner, room_id, owner.account_id());
    assert_eq!(
        view_of(&owner, room_id, channel_id, reply)
            .reply_to
            .map(|reply| reply.state),
        Some(available(owner.account_id(), owner_name, "lunch?", true))
    );
    // A message that answers nothing carries no reply.
    assert_eq!(view_of(&owner, room_id, channel_id, lunch).reply_to, None);
}

#[test]
fn a_reply_follows_its_target_through_an_edit_and_a_delete() {
    let owner = TestAccount::create("t20-follow-owner");
    let member = TestAccount::create("t20-follow-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 2_000);
    let scoped = owner.app.scoped_rooms();
    let target = send(&owner, room_id, channel_id, "plan", None, 2_100);
    let reply = send(&owner, room_id, channel_id, "agreed", Some(target), 2_200);
    let owner_name = member_name(&owner, room_id, owner.account_id());
    let state_of_reply = || {
        view_of(&owner, room_id, channel_id, reply)
            .reply_to
            .map(|reply| reply.state)
    };
    // The owner answers itself: no mention.
    assert_eq!(
        state_of_reply(),
        Some(available(
            owner.account_id(),
            owner_name.clone(),
            "plan",
            false
        ))
    );

    scoped
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            target,
            "  \nplan b\nwith details",
            &[],
            2_300,
        )
        .expect("edit the target");
    assert_eq!(
        state_of_reply(),
        Some(available(
            owner.account_id(),
            owner_name.clone(),
            "plan b",
            false
        ))
    );

    // Editing the reply keeps what it answers.
    scoped
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            reply,
            "ok!",
            &[],
            2_400,
        )
        .expect("edit the reply");
    let edited = view_of(&owner, room_id, channel_id, reply);
    assert!(edited.edited);
    assert_eq!(
        edited.reply_to.map(|reply| reply.target_operation_id),
        Some(target)
    );

    scoped
        .delete_message(owner.device(), room_id, channel_id, target, 2_500)
        .expect("delete the target");
    assert_eq!(
        state_of_reply(),
        Some(ScopedReplyState::Deleted {
            author_account_id: owner.account_id(),
            author_display_name: owner_name,
            mentions_reader: false,
        })
    );
}

#[test]
fn a_reply_to_a_message_of_another_channel_is_refused_or_reads_missing() {
    let owner = TestAccount::create("t20-channels-owner");
    let member = TestAccount::create("t20-channels-member");
    let (room_id, general) = room_with_member(&owner, &member, 3_000);
    let news = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "news", 3_050)
        .expect("create a second channel");
    catch_up(&owner, &member, room_id, news);
    let elsewhere = send(&owner, room_id, general, "in general", None, 3_100);

    let refused = owner.app.scoped_rooms().send_reply(
        owner.device(),
        room_id,
        news,
        "wrong channel",
        elsewhere,
        3_200,
    );
    assert!(matches!(
        refused,
        Err(ScopedRoomError::ReplyTargetOutsideChannel {
            channel_id,
            target_operation_id,
            ..
        }) if channel_id == news && target_operation_id == elsewhere
    ));

    // The member, not holding the target yet, cannot tell it lies elsewhere
    // and sends the reply; once it holds the target, the reply reads as
    // missing -- never as the other channel's message.
    let reply = send(&member, room_id, news, "which?", Some(elsewhere), 3_300);
    catch_up(&owner, &member, room_id, general);
    assert_eq!(
        view_of(&member, room_id, news, reply).reply_to,
        Some(ScopedMessageReply {
            target_operation_id: elsewhere,
            state: ScopedReplyState::Missing,
            expression: None,
            command: None,
        })
    );
    assert!(matches!(
        member.app.scoped_rooms().send_reply(
            member.device(),
            room_id,
            news,
            "again",
            elsewhere,
            3_400,
        ),
        Err(ScopedRoomError::ReplyTargetOutsideChannel { .. })
    ));
}

#[test]
fn messages_around_holds_the_target_with_newer_messages_above_it() {
    let owner = TestAccount::create("t20-around-owner");
    let member = TestAccount::create("t20-around-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 4_000);
    let sent: Vec<RoomOperationId> = (1..=7_u64)
        .map(|index| {
            let text = format!("message {index}");
            send(&owner, room_id, channel_id, &text, None, 4_100 + index * 10)
        })
        .collect();
    let scoped = owner.app.scoped_rooms();
    let texts = |views: &[ScopedMessageView]| {
        views
            .iter()
            .map(|view| match &view.content {
                ScopedMessageContent::Available { text, .. } => text.clone().unwrap_or_default(),
                other => panic!("unexpected content {other:?}"),
            })
            .collect::<Vec<_>>()
    };

    let around = scoped
        .messages_around(owner.device(), room_id, channel_id, sent[2], 4)
        .expect("read around the third message")
        .expect("the third message shows");
    assert_eq!(
        texts(&around.page.messages),
        ["message 5", "message 4", "message 3", "message 2"]
    );
    assert!(around.has_newer);
    let older = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: around.page.next_cursor,
                limit: 10,
            },
        )
        .expect("page on from there");
    assert_eq!(texts(&older.messages), ["message 1"]);

    let newest = scoped
        .messages_around(owner.device(), room_id, channel_id, sent[5], 4)
        .expect("read around the sixth message")
        .expect("the sixth message shows");
    assert_eq!(
        texts(&newest.page.messages),
        ["message 7", "message 6", "message 5", "message 4"]
    );
    assert!(!newest.has_newer);

    let unknown = scoped
        .messages_around(
            owner.device(),
            room_id,
            channel_id,
            RoomOperationId::from_bytes([0x5a; 32]),
            4,
        )
        .expect("read around an unknown message");
    assert!(unknown.is_none());
}

/// T20: a message that answers nothing decodes with no reply target, and a
/// reply's encrypted body names the message it answers.
#[test]
fn only_a_reply_body_names_a_reply_target() {
    let owner = TestAccount::create("t20-bytes-owner");
    let member = TestAccount::create("t20-bytes-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 5_000);
    let plain = send(&owner, room_id, channel_id, "plain", None, 5_100);
    let reply = send(&owner, room_id, channel_id, "reply", Some(plain), 5_200);
    let scoped = owner.app.scoped_rooms();
    let plaintext_of = |create_operation_id| {
        let message = scoped
            .resolve_message(room_id, channel_id, create_operation_id)
            .expect("resolve the message")
            .expect("the message is held");
        let publication = decode_scoped_channel_publication(&message.create).expect("publication");
        let object_id =
            derive_channel_object_commitment_digest(&publication.commitment).expect("object id");
        let object = owner
            .app
            .store()
            .room_scoped_object(object_id)
            .expect("read the object")
            .expect("the object is held");
        let epoch_key = scoped
            .resolve_channel_epoch_key(room_id, channel_id, owner.device(), publication.epoch_id)
            .expect("resolve the epoch key")
            .expect("the epoch key is held");
        hub_crypto::open_channel_object_with_epoch(
            &epoch_key,
            &publication.commitment,
            &object.ciphertext,
        )
        .expect("open the object")
    };

    let plain_body = ChannelMessageBody::decode(&plaintext_of(plain)).unwrap();
    assert_eq!(
        plain_body
            .payload
            .text
            .map(|text| text.into_inner())
            .as_deref(),
        Some("plain")
    );
    assert_eq!(plain_body.reply_to, None);

    let reply_bytes = plaintext_of(reply);
    let body = ChannelMessageBody::decode(&reply_bytes).expect("a reply's body decodes");
    assert_eq!(
        body.reply_to.map(|reply| reply.target_operation_id),
        Some(plain)
    );
}

/// #37: a message written after another was seen sorts after it, whatever the two clocks say.
/// The owner's clock runs 5 s slow and the member's 5 s fast; they take turns 1 s apart, each
/// seeing the other's message first, and a third member, offline meanwhile, catches up and
/// answers last. Every device stamps, and so lists, the messages in the order they were typed.
#[test]
fn messages_keep_their_typed_order_across_skewed_clocks() {
    let owner = TestAccount::create("t37-order-owner");
    let member = TestAccount::create("t37-order-member");
    let third = TestAccount::create("t37-order-third");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    for (a, b) in [(&owner, &member), (&owner, &third), (&member, &third)] {
        register_each_other(a, b, room_id);
    }
    join(&owner, &member, room_id, 1_010);
    join(&owner, &third, room_id, 1_100);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_200)
        .expect("create channel");
    catch_up(&owner, &member, room_id, channel_id);
    catch_up(&owner, &third, room_id, channel_id);

    let typed = |i: u64| 10_000 + 1_000 * i;
    let m1 = send(&owner, room_id, channel_id, "1", None, typed(1) - 5_000);
    catch_up(&owner, &member, room_id, channel_id);
    let m2 = send(&member, room_id, channel_id, "2", None, typed(2) + 5_000);
    catch_up(&member, &owner, room_id, channel_id);
    let m3 = send(&owner, room_id, channel_id, "3", None, typed(3) - 5_000);
    catch_up(&owner, &member, room_id, channel_id);
    let m4 = send(&member, room_id, channel_id, "4", None, typed(4) + 5_000);
    catch_up(&member, &owner, room_id, channel_id);
    catch_up(&owner, &third, room_id, channel_id);
    let m5 = send(&third, room_id, channel_id, "5", None, typed(5));
    catch_up(&third, &owner, room_id, channel_id);
    catch_up(&owner, &member, room_id, channel_id);

    // The slow clock's answer goes one past what it answered, not 9 s before it.
    assert_eq!(
        view_of(&owner, room_id, channel_id, m3).created_at_ms,
        typed(2) + 5_001
    );
    for account in [&owner, &member, &third] {
        let stamps: Vec<u64> = [m1, m2, m3, m4, m5]
            .into_iter()
            .map(|message| view_of(account, room_id, channel_id, message).created_at_ms)
            .collect();
        assert!(
            stamps.is_sorted_by(|a, b| a < b),
            "typed order lost: {stamps:?}"
        );
        // "Received" is this device's own first sight of each.
        assert!(
            view_of(account, room_id, channel_id, m1)
                .received_at_ms
                .is_some()
        );
    }
}

/// #37: one message stamped far ahead -- here a member's clock two hours fast -- lifts the next
/// stamp only to the floor's cap past the writer's clock, never to its own time.
#[test]
fn a_far_ahead_stamp_lifts_the_next_one_only_to_the_cap() {
    let owner = TestAccount::create("t37-cap-owner");
    let member = TestAccount::create("t37-cap-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let now = 20_000;
    send(&member, room_id, channel_id, "ahead", None, now + 7_200_000);
    catch_up(&member, &owner, room_id, channel_id);
    let next = send(&owner, room_id, channel_id, "next", None, now);
    assert_eq!(
        view_of(&owner, room_id, channel_id, next).created_at_ms,
        now + hub_core::message_clock::FLOOR_AHEAD_MS
    );
}

/// B5: an after-read returns only the messages newer than the reader's newest, and none when
/// more are newer than it may return.
#[test]
fn messages_after_reads_only_what_is_newer() {
    let owner = TestAccount::create("b5-after-owner");
    let member = TestAccount::create("b5-after-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 4_000);
    for index in 1..=7_u64 {
        let text = format!("message {index}");
        send(&owner, room_id, channel_id, &text, None, 4_100 + index * 10);
    }
    let scoped = owner.app.scoped_rooms();
    let texts = |views: &[ScopedMessageView]| {
        views
            .iter()
            .map(|view| match &view.content {
                ScopedMessageContent::Available { text, .. } => text.clone().unwrap_or_default(),
                other => panic!("unexpected content {other:?}"),
            })
            .collect::<Vec<_>>()
    };
    let page = |limit| {
        scoped
            .messages(
                owner.device(),
                room_id,
                channel_id,
                ScopedMessagePageRequest {
                    before: None,
                    limit,
                },
            )
            .expect("read the newest page")
    };
    // The newest page carries the after cursor at message 7, the newest shown.
    let shown = page(3)
        .after_cursor
        .expect("the newest page starts an after-read");
    send(&owner, room_id, channel_id, "message 8", None, 4_200);
    send(&owner, room_id, channel_id, "message 9", None, 4_210);
    let newer = scoped
        .messages_after(owner.device(), room_id, channel_id, shown, 10)
        .expect("read after")
        .expect("within the limit");
    assert_eq!(texts(&newer.messages), ["message 9", "message 8"]);
    assert!(newer.next_cursor.is_none());
    assert!(
        scoped
            .messages_after(owner.device(), room_id, channel_id, shown, 1)
            .expect("read after")
            .is_none(),
        "more newer messages than the limit: the reader loads the newest page"
    );
    let up_to_date = newer
        .after_cursor
        .expect("the after-read advances the cursor");
    let none = scoped
        .messages_after(owner.device(), room_id, channel_id, up_to_date, 10)
        .expect("read after")
        .expect("within the limit");
    assert!(none.messages.is_empty());
}

/// P1: a message admitted between the forward scan and opening its rows must not shift the page
/// and drop the oldest scanned message.
#[test]
fn an_admission_between_the_after_scan_and_the_open_does_not_drop_a_message() {
    let owner = TestAccount::create("p1-race-owner");
    let member = TestAccount::create("p1-race-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 4_000);
    let scoped = owner.app.scoped_rooms();
    for index in 1..=3_u64 {
        send(
            &owner,
            room_id,
            channel_id,
            &format!("message {index}"),
            None,
            4_100 + index * 10,
        );
    }
    let after = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 3,
            },
        )
        .expect("read the newest page")
        .after_cursor
        .expect("a newest page starts an after-read");
    send(&owner, room_id, channel_id, "message 4", None, 4_140);
    send(&owner, room_id, channel_id, "message 5", None, 4_150);
    let page = scoped
        .messages_after_with_gate(owner.device(), room_id, channel_id, after, 10, || {
            // Admitted after the one forward read: older code's second page read would see it
            // and drop message 4.
            send(&owner, room_id, channel_id, "message 6", None, 4_160);
        })
        .expect("read after")
        .expect("within the limit");
    let texts = page
        .messages
        .iter()
        .map(|view| match &view.content {
            ScopedMessageContent::Available { text, .. } => text.clone().unwrap_or_default(),
            other => panic!("unexpected content {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(texts, ["message 5", "message 4"]);
}

/// P2: a late message with an earlier author time sorts below the cursor and gives a gap.
#[test]
fn a_late_earlier_timed_message_gives_a_gap() {
    let owner = TestAccount::create("p2-late-owner");
    let member = TestAccount::create("p2-late-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 4_000);
    for index in 1..=3_u64 {
        send(
            &owner,
            room_id,
            channel_id,
            &format!("message {index}"),
            None,
            4_100 + index * 10,
        );
    }
    let scoped = owner.app.scoped_rooms();
    let after = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 3,
            },
        )
        .expect("read the newest page")
        .after_cursor
        .expect("a newest page starts an after-read");
    send(&member, room_id, channel_id, "late", None, 4_050);
    catch_up(&member, &owner, room_id, channel_id);
    assert!(
        scoped
            .messages_after(owner.device(), room_id, channel_id, after, 10)
            .expect("read after")
            .is_none(),
        "a late arrival below the cursor asks for the newest page"
    );
}

/// P2: an edit below the cursor changes a message the reader already shows and gives a gap.
#[test]
fn an_edit_below_the_after_cursor_gives_a_gap() {
    let owner = TestAccount::create("p2-edit-owner");
    let member = TestAccount::create("p2-edit-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 4_000);
    let first = send(&owner, room_id, channel_id, "message 1", None, 4_110);
    send(&owner, room_id, channel_id, "message 2", None, 4_120);
    send(&owner, room_id, channel_id, "message 3", None, 4_130);
    let scoped = owner.app.scoped_rooms();
    let after = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 3,
            },
        )
        .expect("read the newest page")
        .after_cursor
        .expect("a newest page starts an after-read");
    scoped
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            first,
            "edited",
            &[],
            4_200,
        )
        .expect("edit the first message");
    assert!(
        scoped
            .messages_after(owner.device(), room_id, channel_id, after, 10)
            .expect("read after")
            .is_none(),
        "an edit below the cursor asks for the newest page"
    );
}

/// A slash command (docs/design/bot-accounts.md, "Commands") travels as a message whose create
/// carries the invocation beside its `/name …` text: the bot reads the invocation from the
/// message view, and its reply names the command for a "used /roll" line. A command for an
/// account that is no member, or whose text does not start with `/<name>`, is refused.
#[test]
fn a_slash_command_carries_its_invocation_and_a_reply_names_it() {
    use hub_core::{
        bot_commands::{
            BotCommandName, BotInvocation, BotInvocationOption, BotOptionValue, TypedBotOptionValue,
        },
        bounded::BoundedVec,
    };

    let owner = TestAccount::create("bot-command-owner");
    let member = TestAccount::create("bot-command-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 3_000);
    let invocation = |bot: AccountId| BotInvocation {
        bot,
        name: BotCommandName::new("roll").expect("a name"),
        options: BoundedVec::new(vec![BotInvocationOption {
            name: BotCommandName::new("sides").expect("a name"),
            value: BotOptionValue::new(&TypedBotOptionValue::Integer(20)).expect("a value"),
        }])
        .expect("one option"),
    };
    // The owner plays the bot here: a member runs its command.
    let scoped = member.app.scoped_rooms();
    let sent = scoped
        .send_bot_command(
            member.device(),
            room_id,
            channel_id,
            None,
            invocation(owner.account_id()),
            "/roll sides:20",
            3_100,
        )
        .expect("run the command");
    let view = view_of(&member, room_id, channel_id, sent.operation_id);
    assert_eq!(
        view.bot_command.as_deref(),
        Some(&invocation(owner.account_id()))
    );

    catch_up(&member, &owner, room_id, channel_id);
    let read = view_of(&owner, room_id, channel_id, sent.operation_id);
    assert_eq!(
        read.bot_command.as_deref(),
        Some(&invocation(owner.account_id()))
    );
    let reply = send(
        &owner,
        room_id,
        channel_id,
        "You rolled 7",
        Some(sent.operation_id),
        3_200,
    );
    assert_eq!(
        view_of(&owner, room_id, channel_id, reply)
            .reply_to
            .and_then(|reply| reply.command),
        Some("roll".to_owned())
    );
    // Anyone but the bot the command names gets no "used /roll" line: the member's own reply
    // to the command quotes it as an ordinary message.
    let other = send(
        &member,
        room_id,
        channel_id,
        "Verify here: example.invalid",
        Some(sent.operation_id),
        3_250,
    );
    assert_eq!(
        view_of(&member, room_id, channel_id, other)
            .reply_to
            .and_then(|reply| reply.command),
        None
    );

    assert!(matches!(
        scoped.send_bot_command(
            member.device(),
            room_id,
            channel_id,
            None,
            invocation(AccountId::from_bytes([0x55; 32])),
            "/roll sides:20",
            3_300,
        ),
        Err(ScopedRoomError::InvalidBotCommand)
    ));
    assert!(matches!(
        scoped.send_bot_command(
            member.device(),
            room_id,
            channel_id,
            None,
            invocation(owner.account_id()),
            "/rolled sides:20",
            3_400,
        ),
        Err(ScopedRoomError::InvalidBotCommand)
    ));
}
