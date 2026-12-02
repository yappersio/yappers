//! In-process tests for threads and forum channels (docs/design/threads.md):
//! thread messages leave the main timeline and fill the thread panel in any
//! arrival order, the summary and unread counts, follow and personal hide,
//! thread permissions and moderator archive/lock/hide, standalone threads and
//! forum posts with tags, and a late joiner. Accounts exchange operations
//! with [`super::ScopedRoomUseCases::import_operations`]; the helpers are
//! trimmed copies of `replies_tests.rs`' own.

use std::sync::Arc;

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permission_controls::RoomPermissionOverrideTarget,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedAdmissionReport, ScopedForumTag, ScopedForumTags, ScopedMessagePageRequest,
    ScopedRoomError, ScopedSendPace, ScopedThreadUpdate, authoring,
};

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

/// Every operation and channel object of `scope` that `from` holds.
fn scope_contents(
    from: &TestAccount,
    scope: RoomScopeIdBody,
) -> (
    Vec<hub_core::room_scoped_operation::SignedRoomScopedOperation>,
    Vec<hub_store::RoomScopedAdmissionObject>,
) {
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
    (operations, objects)
}

fn import_scope(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    scope: RoomScopeIdBody,
) -> ScopedAdmissionReport {
    let (operations, objects) = scope_contents(from, scope);
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    report
}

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

/// The channel's authority scope and writer lanes `from` holds, into `to`.
fn catch_up(from: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    for lane in authoring::channel_writer_scopes(&from.app, room_id, channel_id)
        .expect("list the channel's writer lanes")
    {
        import_scope(from, to, room_id, lane);
    }
}

fn space_with_member(owner: &TestAccount, member: &TestAccount, at_ms: u64) -> RoomId {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    register_each_other(owner, member, room_id);
    join(owner, member, room_id, at_ms + 10);
    room_id
}

fn channel_of(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_type: RoomChannelType,
    at_ms: u64,
) -> RoomChannelId {
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_of_type(
            owner.device(),
            room_id,
            "general",
            channel_type,
            None,
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            at_ms,
        )
        .expect("create channel");
    catch_up(owner, member, room_id, channel_id);
    channel_id
}

fn room_with_member(
    owner: &TestAccount,
    member: &TestAccount,
    at_ms: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = space_with_member(owner, member, at_ms);
    let channel_id = channel_of(owner, member, room_id, RoomChannelType::TEXT, at_ms + 40);
    (room_id, channel_id)
}

/// Sends `text` as `author`, into the thread `thread` names when given,
/// answering `reply_to` when given.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    reply_to: Option<RoomOperationId>,
    thread: Option<RoomOperationId>,
    now_ms: u64,
) -> Result<RoomOperationId, ScopedRoomError> {
    let scoped = author.app.scoped_rooms();
    scoped.ensure_writer_lane(author.device(), room_id, channel_id, now_ms)?;
    Ok(scoped
        .author_text(
            author.device(),
            room_id,
            channel_id,
            text,
            &[],
            reply_to,
            None,
            now_ms,
            None,
            thread,
        )?
        .operation_id)
}

fn main_timeline(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<RoomOperationId> {
    account
        .app
        .scoped_rooms()
        .messages(
            account.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .expect("read the channel")
        .messages
        .into_iter()
        .map(|view| view.create_operation_id)
        .collect()
}

fn thread_timeline(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    anchor: RoomOperationId,
) -> Vec<RoomOperationId> {
    account
        .app
        .scoped_rooms()
        .thread_messages(account.device(), room_id, channel_id, anchor, None, 50)
        .expect("read the thread")
        .messages
        .into_iter()
        .map(|view| view.create_operation_id)
        .collect()
}

fn unread(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> u32 {
    account
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list channels")
        .into_iter()
        .find(|channel| channel.channel_id == channel_id)
        .expect("the channel")
        .unread_count
}

#[test]
fn a_reply_stays_in_the_main_timeline_and_a_thread_message_moves_to_its_thread() {
    let owner = TestAccount::create("threads-main-owner");
    let member = TestAccount::create("threads-main-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let scoped = owner.app.scoped_rooms();
    let anchor = send(&owner, room_id, channel_id, "plan", None, None, 1_100).unwrap();
    let thread_id = scoped
        .create_thread(
            owner.device(),
            room_id,
            channel_id,
            anchor,
            "Plan talk",
            1_150,
        )
        .unwrap();
    // A second start on the same anchor answers the same thread.
    assert_eq!(
        scoped
            .create_thread(owner.device(), room_id, channel_id, anchor, "Again", 1_160)
            .unwrap(),
        thread_id
    );
    let reply = send(
        &owner,
        room_id,
        channel_id,
        "inline",
        Some(anchor),
        None,
        1_200,
    )
    .unwrap();
    let in_thread = send(
        &owner,
        room_id,
        channel_id,
        "deep",
        None,
        Some(anchor),
        1_300,
    )
    .unwrap();
    // A reply inside the thread stays in the thread.
    let thread_reply = send(
        &owner,
        room_id,
        channel_id,
        "deeper",
        Some(in_thread),
        Some(anchor),
        1_400,
    )
    .unwrap();

    for account in [&owner, &member] {
        if std::ptr::eq(account, &member) {
            catch_up(&owner, &member, room_id, channel_id);
        }
        assert_eq!(
            main_timeline(account, room_id, channel_id),
            vec![reply, anchor],
            "the reply stays inline; the thread's messages leave"
        );
        assert_eq!(
            thread_timeline(account, room_id, channel_id, anchor),
            vec![thread_reply, in_thread]
        );
        let view = account
            .app
            .scoped_rooms()
            .scoped_message_view(account.device(), room_id, channel_id, anchor)
            .unwrap()
            .unwrap();
        let summary = view.thread.expect("the anchor carries its thread");
        assert_eq!(summary.thread_id, thread_id);
        assert_eq!(summary.title, "Plan talk");
        assert_eq!(summary.reply_count, 2);
        let last = summary.last_message.expect("a last reply");
        assert_eq!(last.create_operation_id, thread_reply);
        assert_eq!(last.preview.as_deref(), Some("deeper"));
    }
    // The member's channel badge counts the anchor and the inline reply,
    // never the thread's messages.
    assert_eq!(unread(&member, room_id, channel_id), 2);
}

#[test]
fn thread_messages_land_in_their_thread_in_every_arrival_order() {
    let owner = TestAccount::create("threads-order-owner");
    let member = TestAccount::create("threads-order-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 2_000);
    let anchor = send(&owner, room_id, channel_id, "anchor", None, None, 2_100).unwrap();
    owner
        .app
        .scoped_rooms()
        .create_thread(owner.device(), room_id, channel_id, anchor, "Order", 2_150)
        .unwrap();
    let message = send(
        &owner,
        room_id,
        channel_id,
        "first",
        None,
        Some(anchor),
        2_200,
    )
    .unwrap();

    // The member receives the writer lane (anchor and thread message)
    // before the thread's settings: the message is filed under its thread
    // already and stays out of the main timeline.
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    for lane in authoring::channel_writer_scopes(&owner.app, room_id, channel_id).unwrap() {
        import_scope(&owner, &member, room_id, lane);
    }
    assert_eq!(main_timeline(&member, room_id, channel_id), vec![anchor]);
    assert_eq!(
        thread_timeline(&member, room_id, channel_id, anchor),
        vec![message]
    );
    let view = member
        .app
        .scoped_rooms()
        .scoped_message_view(member.device(), room_id, channel_id, anchor)
        .unwrap()
        .unwrap();
    assert!(view.thread.is_none(), "no settings yet, no summary");

    // Then the settings: the summary appears.
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let view = member
        .app
        .scoped_rooms()
        .scoped_message_view(member.device(), room_id, channel_id, anchor)
        .unwrap()
        .unwrap();
    assert_eq!(view.thread.map(|thread| thread.reply_count), Some(1));
}

#[test]
fn a_deleted_thread_message_never_falls_back_into_the_main_timeline() {
    let owner = TestAccount::create("threads-delete-owner");
    let member = TestAccount::create("threads-delete-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 3_000);
    let scoped = owner.app.scoped_rooms();
    let anchor = send(&owner, room_id, channel_id, "anchor", None, None, 3_100).unwrap();
    scoped
        .create_thread(owner.device(), room_id, channel_id, anchor, "Gone", 3_150)
        .unwrap();
    let message = send(
        &owner,
        room_id,
        channel_id,
        "oops",
        None,
        Some(anchor),
        3_200,
    )
    .unwrap();
    scoped
        .delete_message(owner.device(), room_id, channel_id, message, 3_300)
        .unwrap();
    assert_eq!(main_timeline(&owner, room_id, channel_id), vec![anchor]);
    let view = scoped
        .scoped_message_view(owner.device(), room_id, channel_id, anchor)
        .unwrap()
        .unwrap();
    assert_eq!(view.thread.map(|thread| thread.reply_count), Some(0));
}

#[test]
fn locking_archiving_and_hiding_need_the_right_permission() {
    let owner = TestAccount::create("threads-perm-owner");
    let member = TestAccount::create("threads-perm-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 4_000);
    let anchor = send(&member, room_id, channel_id, "mine", None, None, 4_100).unwrap();
    let member_rooms = member.app.scoped_rooms();
    let thread_id = member_rooms
        .create_thread(
            member.device(),
            room_id,
            channel_id,
            anchor,
            "Member's",
            4_150,
        )
        .unwrap();
    // The creator renames and archives its own thread.
    member_rooms
        .update_thread(
            member.device(),
            room_id,
            channel_id,
            thread_id,
            &ScopedThreadUpdate {
                title: Some("Renamed".to_owned()),
                ..Default::default()
            },
            4_200,
        )
        .unwrap();
    // But never locks it.
    assert!(matches!(
        member_rooms.update_thread(
            member.device(),
            room_id,
            channel_id,
            thread_id,
            &ScopedThreadUpdate {
                locked: Some(true),
                ..Default::default()
            },
            4_250,
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::ThreadPermissionDenied
        ))
    ));
    catch_up(&member, &owner, room_id, channel_id);
    // The owner manages threads: it locks it, and the member's send is
    // refused before anything is signed.
    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .update_thread(
            owner.device(),
            room_id,
            channel_id,
            thread_id,
            &ScopedThreadUpdate {
                locked: Some(true),
                ..Default::default()
            },
            4_300,
        )
        .unwrap();
    catch_up(&owner, &member, room_id, channel_id);
    let state = super::governance::state(&member.app, room_id).unwrap();
    let thread = state.thread(channel_id, thread_id).unwrap();
    assert_eq!(thread.title.as_str(), "Renamed");
    assert!(thread.locked);
    assert!(matches!(
        send(
            &member,
            room_id,
            channel_id,
            "late",
            None,
            Some(anchor),
            4_400
        ),
        Err(ScopedRoomError::ThreadClosed)
    ));
    // Nor may its creator rename or reopen the thread while it is locked.
    for update in [
        ScopedThreadUpdate {
            title: Some("Renamed while locked".to_owned()),
            ..Default::default()
        },
        ScopedThreadUpdate {
            archived: Some(false),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            member_rooms.update_thread(
                member.device(),
                room_id,
                channel_id,
                thread_id,
                &update,
                4_450,
            ),
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::ThreadPermissionDenied
            ))
        ));
    }
    // The moderator may still write there.
    send(
        &owner,
        room_id,
        channel_id,
        "note",
        None,
        Some(anchor),
        4_500,
    )
    .unwrap();

    // A moderator hides it: the member no longer lists it, the owner sees it
    // marked hidden.
    owner_rooms
        .update_thread(
            owner.device(),
            room_id,
            channel_id,
            thread_id,
            &ScopedThreadUpdate {
                hidden: Some(true),
                ..Default::default()
            },
            4_600,
        )
        .unwrap();
    catch_up(&owner, &member, room_id, channel_id);
    assert!(
        member_rooms
            .channel_threads(member.device(), room_id, channel_id, 5_000)
            .unwrap()
            .is_empty()
    );
    let listed = owner_rooms
        .channel_threads(owner.device(), room_id, channel_id, 5_000)
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].hidden && listed[0].can_manage);
}

/// Moderation pack: a timed-out member neither starts a thread on a message
/// nor changes its own thread -- refused before anything is signed, as its
/// sends are.
#[test]
fn a_timed_out_member_neither_starts_nor_changes_a_thread() {
    const HOUR: u64 = 3_600_000;
    // Past the allowed clock skew after the member's messages, which a
    // timeout signed within it would cover.
    const TIMEOUT_AT: u64 = 400_000;
    let owner = TestAccount::create("threads-timeout-owner");
    let member = TestAccount::create("threads-timeout-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 4_000);
    let anchor = send(&member, room_id, channel_id, "mine", None, None, 4_100).unwrap();
    let other = send(&member, room_id, channel_id, "other", None, None, 4_120).unwrap();
    let member_rooms = member.app.scoped_rooms();
    let thread_id = member_rooms
        .create_thread(
            member.device(),
            room_id,
            channel_id,
            anchor,
            "Member's",
            4_150,
        )
        .unwrap();
    catch_up(&member, &owner, room_id, channel_id);
    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            Some(HOUR),
            TIMEOUT_AT,
        )
        .expect("the owner times the member out");
    catch_up(&owner, &member, room_id, channel_id);
    let timed_out = |result: Result<RoomOperationId, ScopedRoomError>| {
        matches!(
            result,
            Err(ScopedRoomError::SendPaced {
                pace: ScopedSendPace::TimedOut,
                retry_at_ms,
                ..
            }) if retry_at_ms == TIMEOUT_AT + HOUR
        )
    };
    assert!(timed_out(member_rooms.create_thread(
        member.device(),
        room_id,
        channel_id,
        other,
        "Late",
        TIMEOUT_AT + 100,
    )));
    assert!(timed_out(member_rooms.update_thread(
        member.device(),
        room_id,
        channel_id,
        thread_id,
        &ScopedThreadUpdate {
            title: Some("Renamed in timeout".to_owned()),
            ..Default::default()
        },
        TIMEOUT_AT + 100,
    )));
    let state = super::governance::state(&member.app, room_id).unwrap();
    assert_eq!(
        state.thread(channel_id, thread_id).unwrap().title.as_str(),
        "Member's"
    );
    assert!(state.thread_of_anchor(channel_id, other).is_none());
}

#[test]
fn a_channel_override_denying_thread_creation_refuses_a_start() {
    let owner = TestAccount::create("threads-override-owner");
    let member = TestAccount::create("threads-override-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 5_000);
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            owner.device(),
            room_id,
            channel_id,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::CREATE_THREADS,
            5_100,
        )
        .unwrap();
    catch_up(&owner, &member, room_id, channel_id);
    let anchor = send(&member, room_id, channel_id, "idea", None, None, 5_200).unwrap();
    assert!(matches!(
        member.app.scoped_rooms().create_thread(
            member.device(),
            room_id,
            channel_id,
            anchor,
            "No",
            5_300
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::ThreadPermissionDenied
        ))
    ));
}

#[test]
fn following_counts_unread_and_personal_hide_and_read_stay_local() {
    let owner = TestAccount::create("threads-follow-owner");
    let member = TestAccount::create("threads-follow-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 6_000);
    let anchor = send(&owner, room_id, channel_id, "topic", None, None, 6_100).unwrap();
    owner
        .app
        .scoped_rooms()
        .create_thread(owner.device(), room_id, channel_id, anchor, "Follow", 6_150)
        .unwrap();
    send(
        &owner,
        room_id,
        channel_id,
        "one",
        None,
        Some(anchor),
        6_200,
    )
    .unwrap();
    catch_up(&owner, &member, room_id, channel_id);
    let member_rooms = member.app.scoped_rooms();
    let summary = |now| {
        member_rooms
            .channel_threads(member.device(), room_id, channel_id, now)
            .unwrap()
            .remove(0)
    };
    // Not followed yet: no unread.
    let first = summary(6_300);
    assert!(!first.following);
    assert_eq!(first.unread, 0);
    // Posting follows it and reads it.
    send(
        &member,
        room_id,
        channel_id,
        "two",
        None,
        Some(anchor),
        6_400,
    )
    .unwrap();
    assert!(summary(6_500).following);
    assert_eq!(summary(6_500).unread, 0);
    catch_up(&member, &owner, room_id, channel_id);
    send(
        &owner,
        room_id,
        channel_id,
        "three",
        None,
        Some(anchor),
        6_600,
    )
    .unwrap();
    catch_up(&owner, &member, room_id, channel_id);
    assert_eq!(summary(6_700).unread, 1);
    member_rooms
        .mark_thread_read(room_id, channel_id, anchor)
        .unwrap();
    assert_eq!(summary(6_700).unread, 0);
    // Leaving stops counting.
    member_rooms
        .set_thread_following(room_id, anchor, false)
        .unwrap();
    assert!(!summary(6_800).following);

    // The sidebar lists the active thread; a personal hide drops it there
    // and only for the member.
    let sidebar = member_rooms.sidebar_threads(room_id, 6_900).unwrap();
    assert_eq!(sidebar.len(), 1);
    assert_eq!(sidebar[0].threads.len(), 1);
    member_rooms
        .set_thread_hidden_for_me(room_id, anchor, true)
        .unwrap();
    assert!(
        member_rooms
            .sidebar_threads(room_id, 6_900)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .sidebar_threads(room_id, 6_900)
            .unwrap()[0]
            .threads
            .len(),
        1
    );
    // A day of silence archives it by itself: the sidebar lets it go.
    assert!(
        owner
            .app
            .scoped_rooms()
            .sidebar_threads(room_id, 6_600 + 25 * 60 * 60 * 1_000)
            .unwrap()
            .iter()
            .all(|row| row.threads.is_empty())
    );
}

#[test]
fn a_forum_post_is_a_standalone_thread_with_tags_and_the_top_level_takes_no_message() {
    let owner = TestAccount::create("threads-forum-owner");
    let member = TestAccount::create("threads-forum-member");
    let room_id = space_with_member(&owner, &member, 7_000);
    let forum = channel_of(&owner, &member, room_id, RoomChannelType::FORUM, 7_040);
    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .set_forum_tags(
            owner.device(),
            room_id,
            forum,
            &ScopedForumTags {
                tags: vec![
                    ScopedForumTag {
                        id: 1,
                        name: "Bug".to_owned(),
                        emoji: None,
                    },
                    ScopedForumTag {
                        id: 2,
                        name: "Idea".to_owned(),
                        emoji: Some("\u{1f4a1}".to_owned()),
                    },
                ],
                require_tag: true,
            },
            7_100,
        )
        .unwrap();
    catch_up(&owner, &member, room_id, forum);
    let member_rooms = member.app.scoped_rooms();
    assert_eq!(
        member_rooms.forum_tags(room_id, forum).unwrap().tags.len(),
        2
    );
    // A tag is required.
    member_rooms
        .ensure_writer_lane(member.device(), room_id, forum, 7_150)
        .unwrap();
    assert!(matches!(
        member_rooms.start_thread(
            member.device(),
            room_id,
            forum,
            "Crash",
            "it crashes",
            &[],
            &[],
            7_200
        ),
        Err(ScopedRoomError::ForumTagRequired)
    ));
    let post = member_rooms
        .start_thread(
            member.device(),
            room_id,
            forum,
            "Crash",
            "it crashes",
            &[],
            &[1],
            7_200,
        )
        .unwrap();
    // The top level holds posts only.
    assert!(matches!(
        send(&member, room_id, forum, "loose", None, None, 7_300),
        Err(ScopedRoomError::ThreadNotFound)
    ));
    send(
        &member,
        room_id,
        forum,
        "more info",
        None,
        Some(post.anchor),
        7_400,
    )
    .unwrap();
    catch_up(&member, &owner, room_id, forum);
    let posts = owner_rooms
        .channel_threads(owner.device(), room_id, forum, 7_500)
        .unwrap();
    assert_eq!(posts.len(), 1);
    let listed = &posts[0];
    assert!(listed.standalone);
    assert_eq!(listed.title, "Crash");
    assert_eq!(listed.tags, vec![1]);
    assert_eq!(listed.reply_count, 1);
    assert_eq!(listed.creator, member.account_id());
    // The post's first message is the one line the channel itself keeps.
    assert_eq!(main_timeline(&owner, room_id, forum), vec![post.anchor]);
    assert_eq!(
        thread_timeline(&owner, room_id, forum, post.anchor).len(),
        2,
        "the post's first message and its reply"
    );
}

#[test]
fn a_late_joiner_receives_threads_and_their_messages() {
    let owner = TestAccount::create("threads-late-owner");
    let member = TestAccount::create("threads-late-member");
    let late = TestAccount::create("threads-late-joiner");
    let (room_id, channel_id) = room_with_member(&owner, &member, 8_000);
    let anchor = send(&owner, room_id, channel_id, "history", None, None, 8_100).unwrap();
    owner
        .app
        .scoped_rooms()
        .create_thread(owner.device(), room_id, channel_id, anchor, "Old", 8_150)
        .unwrap();
    let message = send(
        &owner,
        room_id,
        channel_id,
        "kept",
        None,
        Some(anchor),
        8_200,
    )
    .unwrap();
    register_each_other(&owner, &late, room_id);
    register_each_other(&member, &late, room_id);
    join(&owner, &late, room_id, 8_300);
    // The owner's next send seals the channel's key to the joiner.
    let welcome = send(&owner, room_id, channel_id, "welcome", None, None, 8_350).unwrap();
    catch_up(&owner, &late, room_id, channel_id);
    assert_eq!(
        main_timeline(&late, room_id, channel_id),
        vec![welcome, anchor]
    );
    assert_eq!(
        thread_timeline(&late, room_id, channel_id, anchor),
        vec![message]
    );
    let threads = late
        .app
        .scoped_rooms()
        .channel_threads(late.device(), room_id, channel_id, 8_450)
        .unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].title, "Old");
}

#[test]
fn the_main_timeline_reads_past_many_thread_messages_to_fill_a_page() {
    let owner = TestAccount::create("threads-cost-owner");
    let member = TestAccount::create("threads-cost-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 9_000);
    let anchor = send(&owner, room_id, channel_id, "top", None, None, 9_100).unwrap();
    owner
        .app
        .scoped_rooms()
        .create_thread(owner.device(), room_id, channel_id, anchor, "Busy", 9_150)
        .unwrap();
    for at in 0..60 {
        send(
            &owner,
            room_id,
            channel_id,
            "reply",
            None,
            Some(anchor),
            9_200 + at,
        )
        .unwrap();
    }
    let latest = send(&owner, room_id, channel_id, "after", None, None, 9_300).unwrap();
    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 2,
            },
        )
        .unwrap();
    let ids: Vec<_> = page
        .messages
        .iter()
        .map(|view| view.create_operation_id)
        .collect();
    assert_eq!(ids, vec![latest, anchor]);
    // The anchor's reply count is one row, however long the thread.
    assert_eq!(
        page.messages[1]
            .thread
            .as_ref()
            .map(|thread| thread.reply_count),
        Some(60)
    );
}

/// The thread activities `account` publishes as it takes in `from`'s channel
/// and derives it.
fn thread_activity(
    from: &TestAccount,
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<(RoomOperationId, bool)> {
    let mut invalidations = account.app.subscribe_state_invalidations();
    catch_up(from, account, room_id, channel_id);
    let chunk = account
        .app
        .scoped_rooms()
        .run_decrypt_chunk(account.device(), room_id)
        .expect("run a worker transaction");
    super::derived::publish_thread_notices(&account.app, room_id, &chunk.thread_notices);
    let mut seen = Vec::new();
    while let Ok(invalidation) = invalidations.try_recv() {
        for scope in invalidation.scopes.as_ref() {
            if let crate::StateInvalidationScope::SpaceThreadActivity {
                channel_id: activity_channel,
                thread,
                mention,
                ..
            } = *scope
            {
                assert_eq!(activity_channel, channel_id);
                seen.push((thread, mention));
            }
        }
    }
    seen
}

#[test]
fn a_followed_thread_raises_one_activity_per_new_message_and_a_left_one_none() {
    let owner = TestAccount::create("threads-activity-owner");
    let member = TestAccount::create("threads-activity-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 10_000);
    let anchor = send(&owner, room_id, channel_id, "topic", None, None, 10_100).unwrap();
    owner
        .app
        .scoped_rooms()
        .create_thread(owner.device(), room_id, channel_id, anchor, "Watch", 10_150)
        .unwrap();
    catch_up(&owner, &member, room_id, channel_id);
    let member_rooms = member.app.scoped_rooms();
    member_rooms
        .set_thread_following(room_id, anchor, true)
        .unwrap();
    send(
        &owner,
        room_id,
        channel_id,
        "news",
        None,
        Some(anchor),
        10_200,
    )
    .unwrap();
    assert_eq!(
        thread_activity(&owner, &member, room_id, channel_id),
        vec![(anchor, false)]
    );
    // The same message again raises nothing; one the member left raises none.
    assert!(thread_activity(&owner, &member, room_id, channel_id).is_empty());
    member_rooms
        .set_thread_following(room_id, anchor, false)
        .unwrap();
    send(
        &owner,
        room_id,
        channel_id,
        "more",
        None,
        Some(anchor),
        10_300,
    )
    .unwrap();
    assert!(thread_activity(&owner, &member, room_id, channel_id).is_empty());
    // The author's own messages never raise one on its own device.
    let mut own = owner.app.subscribe_state_invalidations();
    let chunk = owner
        .app
        .scoped_rooms()
        .run_decrypt_chunk(owner.device(), room_id)
        .unwrap();
    assert!(chunk.thread_notices.is_empty());
    while let Ok(invalidation) = own.try_recv() {
        assert!(!invalidation.scopes.as_ref().iter().any(|scope| matches!(
            scope,
            crate::StateInvalidationScope::SpaceThreadActivity { .. }
        )));
    }
}

/// AutoMod (2026-11-27) reads an author's own timeline rows and text hashes;
/// a thread's messages are channel messages, so they count exactly as the
/// channel's do: two copies in a thread and a third in the channel make the
/// third one repeat.
#[test]
fn automod_counts_thread_messages_like_channel_messages() {
    use hub_core::room_scoped_control::{RoomAutoModAction, RoomAutoModLinkMode};
    let owner = TestAccount::create("threads-automod-owner");
    let member = TestAccount::create("threads-automod-member");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let base = now - 60 * 60_000;
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let rule = super::ScopedAutoModRule {
        link_mode: RoomAutoModLinkMode::OFF,
        link_action: RoomAutoModAction::HOLD,
        link_exempt_role: None,
        link_domains: Vec::new(),
        mention_limit: 0,
        mention_action: RoomAutoModAction::HOLD,
        repeat_count: 3,
        repeat_window_seconds: 60,
        rate_count: 0,
        exempt_roles: Vec::new(),
    };
    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .set_automod(owner.device(), room_id, &rule, base + 60_000)
        .unwrap();
    let anchor = send(
        &owner,
        room_id,
        channel_id,
        "topic",
        None,
        None,
        base + 90_000,
    )
    .unwrap();
    owner_rooms
        .create_thread(
            owner.device(),
            room_id,
            channel_id,
            anchor,
            "Busy",
            base + 100_000,
        )
        .unwrap();
    catch_up(&owner, &member, room_id, channel_id);
    let at = base + 2 * 60_000;
    for (step, thread) in [Some(anchor), Some(anchor), None].into_iter().enumerate() {
        send(
            &member,
            room_id,
            channel_id,
            "the same text",
            None,
            thread,
            at + step as u64 * 2_000,
        )
        .unwrap();
        catch_up(&member, &owner, room_id, channel_id);
        let _ = thread_timeline(&owner, room_id, channel_id, anchor);
        let _ = main_timeline(&owner, room_id, channel_id);
    }
    let held = owner_rooms.held_messages(owner.device(), room_id).unwrap();
    assert_eq!(held.len(), 1, "the third copy waits");
    assert_eq!(
        held[0].message.review.as_ref().expect("held").reasons,
        [super::ScopedAutoModReason::Repeat]
    );
}

/// External findings 5, B14: a thread's title is Space text the word filter masks for every
/// reader, as it masks a message's.
#[test]
fn a_thread_title_is_masked_by_the_word_filter() {
    use hub_core::{
        bounded::BoundedString,
        room_scoped_control::{RoomWordFilterAction, RoomWordFilterEntry, RoomWordFilterMatch},
    };
    let owner = TestAccount::create("threads-title-filter-owner");
    let member = TestAccount::create("threads-title-filter-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 6_000);
    let rule = super::word_filter::ScopedWordFilterRule {
        entries: vec![RoomWordFilterEntry {
            text: BoundedString::new("salak".to_owned()).expect("an entry"),
            match_mode: RoomWordFilterMatch::PREFIX,
            action: RoomWordFilterAction::MASK,
        }],
        presets: Vec::new(),
        hold_days: 7,
    };
    owner
        .app
        .scoped_rooms()
        .set_word_filter(owner.device(), room_id, &rule, 6_050)
        .expect("set the word filter");
    catch_up(&owner, &member, room_id, channel_id);
    let anchor = send(&member, room_id, channel_id, "topic", None, None, 6_100).unwrap();
    member
        .app
        .scoped_rooms()
        .create_thread(
            member.device(),
            room_id,
            channel_id,
            anchor,
            "salak talk",
            6_150,
        )
        .unwrap();
    catch_up(&member, &owner, room_id, channel_id);
    for account in [&owner, &member] {
        let threads = account
            .app
            .scoped_rooms()
            .channel_threads(account.device(), room_id, channel_id, 6_300)
            .unwrap();
        assert_eq!(threads[0].title, "*** talk");
    }
}
