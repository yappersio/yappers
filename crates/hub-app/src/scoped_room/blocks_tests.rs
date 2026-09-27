//! In-process tests for plan slice S40: the local account's blocks as the
//! message views read them (`super::blocks`). Accounts exchange operations
//! with [`super::ScopedRoomUseCases::import_operations`]; no session or
//! runtime runs, so every test authors against small constants. A real block
//! needs a contact relationship first, so the tests set the blocked set with
//! `blocks::set_blocked_for_test`, which announces it as a real block is.
//! `TestAccount` and the fixtures are trimmed copies of `reactions_tests.rs`'
//! own, per the convention of copying rather than sharing helpers across
//! sibling test modules. The session runtime's and the voice links' blocks
//! are tested in `session_runtime_tests.rs` and `voice_links_tests.rs`.

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, FriendRequestId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    view::ContactView,
    wire::{ContactState, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageView, authoring, blocks};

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
/// every message in it, and requires nothing to be rejected.
fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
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
}

/// A Space `owner` created with `member` in it and then one open channel,
/// whose key reached both. Consumes `at_ms ..= at_ms + 40`.
fn room_with_member(
    owner: &TestAccount,
    member: &TestAccount,
    at_ms: u64,
) -> (RoomId, RoomChannelId) {
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    let room_id = owner_rooms
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    for (a, b) in [(owner, member), (member, owner)] {
        a.app.scoped_rooms().register_account_authority(
            b.app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("peer local authority"),
        );
    }
    let ticket = owner_rooms
        .invite(owner.device(), room_id, member.account_id(), at_ms + 10)
        .expect("invite the member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let request = member_rooms
        .request_join(member.device(), &ticket, at_ms + 20)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(member.device(), &ticket, request, at_ms + 30)
        .expect("the member accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("the owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let channel_id = owner_rooms
        .create_channel(owner.device(), room_id, "general", at_ms + 40)
        .expect("create channel");
    (room_id, channel_id)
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

/// Sends `text` in `channel_id` as `author`, opening its writer lane first;
/// returns the message id and its create operation's id.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    now_ms: u64,
) -> (RoomMessageId, RoomOperationId) {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    let sent = scoped
        .send_text(author.device(), room_id, channel_id, text, now_ms)
        .expect("send a message");
    (sent.message_id, sent.operation_id)
}

/// Every view `account` reads of the message created by `create`: its
/// page's, its pinned list's and its search result's for `query`.
fn views_of(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create: RoomOperationId,
    query: &str,
) -> [ScopedMessageView; 3] {
    let rooms = account.app.scoped_rooms();
    let page = ScopedMessagePageRequest {
        before: None,
        limit: 50,
    };
    let find = |views: Vec<ScopedMessageView>, what: &str| {
        views
            .into_iter()
            .find(|view| view.create_operation_id == create)
            .unwrap_or_else(|| panic!("the message is not in the {what}"))
    };
    let listed = rooms
        .messages(account.device(), room_id, channel_id, page)
        .expect("read the channel's messages")
        .messages;
    let pinned = rooms
        .pinned_messages(account.device(), room_id, channel_id)
        .expect("read the pinned messages");
    let found = rooms
        .search_messages(account.device(), room_id, channel_id, query, None, 10)
        .expect("search the channel")
        .results;
    [
        find(listed, "page"),
        find(pinned, "pinned list"),
        find(found, "search results"),
    ]
}

/// A contact of `peer_account` in `state`, as an account view holds it.
fn contact(peer_account: AccountId, state: ContactState) -> ContactView {
    ContactView {
        version: WireVersion::new(),
        peer_account,
        state,
        request_id: Some(FriendRequestId::from_bytes([3; 16])),
        requested: None,
        accepted: None,
        private_policy_operation_id: None,
    }
}

/// Plan slice S40: only a contact the account view holds `BLOCKED` is
/// blocked -- never a pending, ignored or accepted one.
#[test]
fn only_blocked_contacts_are_blocked() {
    let account = |byte: u8| AccountId::from_bytes([byte; 32]);
    let contacts = [
        contact(account(1), ContactState::PENDING),
        contact(account(2), ContactState::IGNORED),
        contact(account(3), ContactState::ACCEPTED),
        contact(account(4), ContactState::BLOCKED),
        contact(account(5), ContactState::BLOCKED),
    ];
    assert_eq!(
        blocks::blocked_in(&contacts),
        BTreeSet::from([account(4), account(5)])
    );
    assert!(blocks::blocked_in(&[]).is_empty());
}

/// Plan slice S40: a block announced after the set was read and cached is
/// read at the next check, and so is an unblock.
#[test]
fn a_block_is_read_at_the_next_check() {
    let owner = TestAccount::create("s40-cache-owner");
    let blocked = AccountId::from_bytes([9; 32]);
    assert!(blocks::blocked_accounts(&owner.app).is_empty());
    assert!(!blocks::is_blocked(&owner.app, blocked));

    blocks::set_blocked_for_test(&owner.app, &[blocked]);
    assert!(blocks::is_blocked(&owner.app, blocked));
    assert_eq!(
        *blocks::blocked_accounts(&owner.app),
        BTreeSet::from([blocked])
    );

    blocks::set_blocked_for_test(&owner.app, &[]);
    assert!(!blocks::is_blocked(&owner.app, blocked));
}

/// Plan slice S40: a read that fails never lifts a block -- the set last
/// read stands -- and is never kept: once reads work again, the next check
/// reads the change the failed read missed, with no further invalidation.
#[test]
fn a_failed_read_keeps_the_blocks_and_the_next_check_reads_again() {
    let owner = TestAccount::create("s40-failed-read-owner");
    let first = AccountId::from_bytes([9; 32]);
    let second = AccountId::from_bytes([10; 32]);
    blocks::set_blocked_for_test(&owner.app, &[first]);
    assert!(blocks::is_blocked(&owner.app, first));

    blocks::fail_reads_for_test(&owner.app, true);
    blocks::set_blocked_for_test(&owner.app, &[second]);
    assert!(
        blocks::is_blocked(&owner.app, first),
        "a failed read lifted the block"
    );
    assert!(!blocks::is_blocked(&owner.app, second));

    blocks::fail_reads_for_test(&owner.app, false);
    assert!(
        blocks::is_blocked(&owner.app, second),
        "the failed read was kept"
    );
    assert!(!blocks::is_blocked(&owner.app, first));
}

/// Plan slice S40: a message whose author the local account blocked is
/// flagged in every view of it -- the page, the pinned list and a search
/// result -- with its content still readable, and the flag clears once the
/// block goes; the author's own device, which blocked nobody, never sees it
/// flagged.
#[test]
fn a_blocked_authors_message_is_flagged_while_the_block_stands() {
    let owner = TestAccount::create("s40-flag-owner");
    let member = TestAccount::create("s40-flag-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let (message_id, create) = send(&owner, room_id, channel_id, "hello from the owner", 1_100);
    owner
        .app
        .scoped_rooms()
        .pin_message(owner.device(), room_id, channel_id, message_id, 1_200)
        .expect("pin the message");
    catch_up(&owner, &member, room_id, channel_id);

    for view in views_of(&member, room_id, channel_id, create, "hello") {
        assert!(!view.blocked_author, "flagged before any block: {view:?}");
    }

    blocks::set_blocked_for_test(&member.app, &[owner.account_id()]);
    for view in views_of(&member, room_id, channel_id, create, "hello") {
        assert!(view.blocked_author, "not flagged under the block: {view:?}");
        assert!(
            matches!(
                &view.content,
                ScopedMessageContent::Available { text: Some(text), .. }
                    if text == "hello from the owner"
            ),
            "a blocked author's message stays readable: {view:?}"
        );
    }
    for view in views_of(&owner, room_id, channel_id, create, "hello") {
        assert!(
            !view.blocked_author,
            "the author's own view is flagged: {view:?}"
        );
    }

    blocks::set_blocked_for_test(&member.app, &[]);
    for view in views_of(&member, room_id, channel_id, create, "hello") {
        assert!(
            !view.blocked_author,
            "still flagged after the unblock: {view:?}"
        );
    }
}
