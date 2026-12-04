//! In-process tests of the word filter between accounts (test round 1,
//! T34): who writes the rule and how it reaches every member, masking old
//! and new messages, holding from the rule's point on, approval and
//! deletion, blocking at an honest sender and holding at every receiver
//! what a sender that does not enforce the rule sent, held messages gone
//! after the hold days, and the built-in lists. Accounts exchange
//! operations with [`super::super::ScopedRoomUseCases::import_operations`];
//! no session runs. Everything is authored against the real clock minus an
//! hour, since a held message is gone by the filter's own clock.
//! `TestAccount` and the fixtures are trimmed copies of
//! `reactions_tests.rs`' own.

use std::sync::Arc;

use hub_core::{
    bounded::BoundedString,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomAutoModAction, RoomAutoModLinkMode, RoomChannelAccessGrantee, RoomChannelAccessMode,
        RoomChannelType, RoomWordFilterAction, RoomWordFilterEntry, RoomWordFilterMatch,
        RoomWordFilterPreset, RoomWordFilterPresetList,
    },
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::LocalIdentity;

use super::super::automod::{ScopedAutoModReason, ScopedAutoModRule};
use super::super::{
    ScopedAdmissionReport, ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageView,
    ScopedRoleLook, ScopedRoomError, ScopedRoomUseCases, authoring,
};
use super::{DAY_MS, ScopedWordFilterRule};
use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

const MINUTE_MS: u64 = 60_000;

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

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

    fn rooms(&self) -> ScopedRoomUseCases {
        self.app.scoped_rooms()
    }

    /// The newest page of `channel_id`, newest first.
    fn page(&self, room_id: RoomId, channel_id: RoomChannelId) -> Vec<ScopedMessageView> {
        self.rooms()
            .messages(
                self.device(),
                room_id,
                channel_id,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50,
                },
            )
            .expect("read the channel")
            .messages
    }

    /// The texts of [`Self::page`], newest first.
    fn texts(&self, room_id: RoomId, channel_id: RoomChannelId) -> Vec<String> {
        self.page(room_id, channel_id).iter().map(text_of).collect()
    }

    /// Closes this account's app and opens it again from its data
    /// directory, unlocked with `password`: a restart.
    fn restart(&mut self, password: &str) {
        // The data directory is locked while its app lives: close it first.
        let spare = tempfile::tempdir().expect("create a spare directory");
        let placeholder = Arc::new(HubApp::open(Some(spare.path())).expect("open a spare app"));
        drop(std::mem::replace(&mut self.app, placeholder));
        self.app = Arc::new(HubApp::open(Some(self._dir.path())).expect("reopen app"));
        self.unlocked = self
            .app
            .unlock_local_device_password(&VaultPassword::new(password), 1)
            .expect("unlock device again");
    }

    /// The word filter reads `now_ms` as the time from now on.
    fn set_filter_clock(&self, now_ms: u64) {
        self.app
            .scoped_room_runtime
            .word_filters()
            .set_clock(now_ms);
    }
}

fn text_of(view: &ScopedMessageView) -> String {
    match &view.content {
        ScopedMessageContent::Available { text, .. } => text.clone().unwrap_or_default(),
        other => panic!("the message shows no text: {other:?}"),
    }
}

/// The view of the message `create_operation_id` creates on `account`'s
/// page, if it shows.
fn view_of(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> Option<ScopedMessageView> {
    account
        .page(room_id, channel_id)
        .into_iter()
        .find(|view| view.create_operation_id == create_operation_id)
}

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, and requires nothing to be rejected.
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
        .rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    report
}

/// Imports into `to` everything `from` holds of the Space and of
/// `channel_id`: the Space scope, the channel's authority scope and every
/// writer lane of it.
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

/// A Space `owner` created at `at_ms` with `member` in it and then one open
/// channel whose key reached both. Consumes `at_ms ..= at_ms + 40`.
fn room_with_member(
    owner: &TestAccount,
    member: &TestAccount,
    at_ms: u64,
) -> (RoomId, RoomChannelId) {
    let owner_rooms = owner.rooms();
    let member_rooms = member.rooms();
    let room_id = owner_rooms
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    for (a, b) in [(owner, member), (member, owner)] {
        a.rooms().register_account_authority(
            b.rooms()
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
    let channel_id = owner_rooms
        .create_channel(owner.device(), room_id, "general", at_ms + 40)
        .expect("create channel");
    catch_up(owner, member, room_id, channel_id);
    (room_id, channel_id)
}

/// Sends `text` in `channel_id` as `author`, opening its writer lane first,
/// and returns the message's create operation id.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    now_ms: u64,
) -> RoomOperationId {
    let rooms = author.rooms();
    rooms
        .ensure_writer_lane(author.device(), room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    rooms
        .send_text(author.device(), room_id, channel_id, text, now_ms)
        .expect("send a message")
        .operation_id
}

fn entry(
    text: &str,
    match_mode: RoomWordFilterMatch,
    action: RoomWordFilterAction,
) -> RoomWordFilterEntry {
    RoomWordFilterEntry {
        text: BoundedString::new(text.to_owned()).expect("an entry within its bound"),
        match_mode,
        action,
    }
}

/// A rule of `entries` alone, with the default hold days.
fn entries_rule(entries: Vec<RoomWordFilterEntry>) -> ScopedWordFilterRule {
    ScopedWordFilterRule {
        entries,
        presets: Vec::new(),
        hold_days: 7,
    }
}

/// `presets` alone, held messages kept `hold_days`.
fn presets_rule(presets: Vec<RoomWordFilterPreset>, hold_days: u8) -> ScopedWordFilterRule {
    ScopedWordFilterRule {
        entries: Vec::new(),
        presets,
        hold_days,
    }
}

/// An hour ago: every test authors from here, so nothing it sends is gone
/// by the filter's clock before the test moves it.
fn base_ms() -> u64 {
    test_now_ms() - 60 * MINUTE_MS
}

#[test]
fn only_a_moderator_writes_the_word_filter_and_it_reaches_every_member() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, _channel_id) = room_with_member(&owner, &member, base);
    let rule = entries_rule(vec![entry(
        "spam",
        RoomWordFilterMatch::WORD,
        RoomWordFilterAction::HOLD,
    )]);

    // A member without `moderate_messages` is refused before anything is
    // signed.
    let refused = member
        .rooms()
        .set_word_filter(member.device(), room_id, &rule, base + MINUTE_MS);
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::WordFilterPermissionDenied
            ))
        ),
        "{refused:?}"
    );
    let too_many = entries_rule(
        (0..1_001)
            .map(|index| {
                entry(
                    &format!("word{index}"),
                    RoomWordFilterMatch::WORD,
                    RoomWordFilterAction::MASK,
                )
            })
            .collect(),
    );
    assert!(matches!(
        owner
            .rooms()
            .set_word_filter(owner.device(), room_id, &too_many, base + MINUTE_MS),
        Err(ScopedRoomError::WordFilterEntriesExceeded {
            max: 1_000,
            actual: 1_001
        })
    ));
    for hold_days in [0, hub_core::limits::ROOM_WORD_FILTER_MAX_HOLD_DAYS + 1] {
        let mut invalid = entries_rule(Vec::new());
        invalid.hold_days = hold_days;
        assert!(matches!(
            owner
                .rooms()
                .set_word_filter(owner.device(), room_id, &invalid, base + MINUTE_MS),
            Err(ScopedRoomError::Limit(
                hub_core::bounded::LimitError::Items { .. }
            ))
        ));
    }

    // The owner's rule is one page, the default settings unwritten; the
    // same rule again writes nothing.
    let written = owner
        .rooms()
        .set_word_filter(owner.device(), room_id, &rule, base + 2 * MINUTE_MS)
        .expect("the owner sets the word filter");
    assert_eq!(written.len(), 1);
    let again = owner
        .rooms()
        .set_word_filter(owner.device(), room_id, &rule, base + 3 * MINUTE_MS)
        .expect("the same rule again");
    assert!(again.is_empty());

    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let seen = member
        .rooms()
        .word_filter(room_id)
        .expect("read the filter");
    assert_eq!(seen.entries, rule.entries);
    assert_eq!(seen.hold_days, 7);
    assert!(seen.presets.is_empty());
    assert!(!seen.can_moderate);
    assert!(owner.rooms().word_filter(room_id).unwrap().can_moderate);

    // A role that grants `moderate_messages` lets the member write it.
    let role_id = owner
        .rooms()
        .define_role(
            owner.device(),
            room_id,
            "Moderators",
            RoomPermissions::MODERATE_MESSAGES,
            ScopedRoleLook {
                color: None,
                badge: None,
                hoist: false,
            },
            base + 4 * MINUTE_MS,
        )
        .expect("define the role");
    owner
        .rooms()
        .assign_role(
            owner.device(),
            room_id,
            role_id,
            member.account_id(),
            base + 5 * MINUTE_MS,
        )
        .expect("assign the role");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let grown = ScopedWordFilterRule {
        presets: vec![RoomWordFilterPreset {
            list: RoomWordFilterPresetList::ENGLISH,
            action: RoomWordFilterAction::MASK,
        }],
        hold_days: 3,
        ..rule
    };
    let written = member
        .rooms()
        .set_word_filter(member.device(), room_id, &grown, base + 6 * MINUTE_MS)
        .expect("the moderator member sets the word filter");
    assert_eq!(written.len(), 1, "only the settings change");
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    let seen = owner.rooms().word_filter(room_id).expect("read the filter");
    assert_eq!(seen.presets, grown.presets);
    assert_eq!(seen.hold_days, 3);
    assert_eq!(seen.entries, grown.entries);
}

#[test]
fn a_mask_shows_as_stars_in_old_and_new_messages_for_everyone() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    send(
        &member,
        room_id,
        channel_id,
        "you are a SALAK friend",
        base + MINUTE_MS,
    );

    let rule = entries_rule(vec![entry(
        "salak",
        RoomWordFilterMatch::PREFIX,
        RoomWordFilterAction::MASK,
    )]);
    owner
        .rooms()
        .set_word_filter(owner.device(), room_id, &rule, base + 10 * MINUTE_MS)
        .expect("set the word filter");
    catch_up(&owner, &member, room_id, channel_id);
    send(
        &member,
        room_id,
        channel_id,
        "5@laklar everywhere",
        base + 11 * MINUTE_MS,
    );
    catch_up(&member, &owner, room_id, channel_id);

    for account in [&owner, &member] {
        assert_eq!(
            account.texts(room_id, channel_id),
            ["***lar everywhere", "you are a *** friend"]
        );
    }
    // A mask holds nothing back.
    assert!(
        owner
            .page(room_id, channel_id)
            .iter()
            .all(|view| view.review.is_none())
    );
}

#[test]
fn a_hold_covers_messages_from_the_rule_on_until_approved_or_deleted() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let early = send(
        &owner,
        room_id,
        channel_id,
        "cheap pills here",
        base + MINUTE_MS,
    );
    catch_up(&owner, &member, room_id, channel_id);

    let rule = entries_rule(vec![entry(
        "pills",
        RoomWordFilterMatch::WORD,
        RoomWordFilterAction::HOLD,
    )]);
    owner
        .rooms()
        .set_word_filter(owner.device(), room_id, &rule, base + 10 * MINUTE_MS)
        .expect("set the word filter");
    // A hold never blocks, so the owner's own client sends it.
    let held = send(
        &owner,
        room_id,
        channel_id,
        "more PILLS now",
        base + 11 * MINUTE_MS,
    );
    catch_up(&owner, &member, room_id, channel_id);

    // The member reads what came before the rule, not the held message.
    assert_eq!(member.texts(room_id, channel_id), ["cheap pills here"]);
    assert!(
        view_of(&owner, room_id, channel_id, early)
            .unwrap()
            .review
            .is_none()
    );
    let review = view_of(&owner, room_id, channel_id, held)
        .expect("its author and a moderator read it")
        .review
        .expect("it waits for review");
    assert_eq!(review.entries, ["pills"]);
    assert_eq!(review.revision_operation_id, held);
    assert_eq!(review.expires_at_ms, base + 11 * MINUTE_MS + 7 * DAY_MS);
    assert!(matches!(
        member.rooms().held_messages(member.device(), room_id),
        Err(super::super::ScopedProjectionError::Room(
            ScopedRoomError::Rejected(ScopedRejectReason::MessageApprovalPermissionDenied)
        ))
    ));

    // The member's own held message shows to it, waiting, and joins the
    // queue once it reaches the owner.
    let members = send(
        &member,
        room_id,
        channel_id,
        "pills for you",
        base + 12 * MINUTE_MS,
    );
    assert!(
        view_of(&member, room_id, channel_id, members)
            .expect("its author reads it")
            .review
            .is_some()
    );
    catch_up(&member, &owner, room_id, channel_id);
    let queue = owner
        .rooms()
        .held_messages(owner.device(), room_id)
        .expect("read the queue");
    let queued: Vec<RoomOperationId> = queue
        .iter()
        .map(|item| item.message.create_operation_id)
        .collect();
    assert_eq!(queued, [members, held]);
    assert!(queue.iter().all(|item| item.channel_id == channel_id));

    // Leave a durable permission reconciliation marker, as an interrupted change does.
    let mut marker = room_id.as_bytes().to_vec();
    marker.push(0x71);
    let mut delta = hub_store::RoomScopedIndexDelta::default();
    delta.put(
        hub_store::RoomScopedIndexTable::IndexMeta,
        &marker,
        &1_u64.to_be_bytes(),
    );
    owner.app.store().commit_room_scoped_index(&delta).unwrap();
    assert!(
        super::super::index::permission_target_dirty(owner.app.store(), room_id, None).unwrap()
    );

    // An approval shows the message to everyone once it arrives; a second
    // one is refused.
    owner
        .rooms()
        .approve_message(
            owner.device(),
            room_id,
            channel_id,
            held,
            held,
            base + 13 * MINUTE_MS,
        )
        .expect("approve the message");
    assert!(matches!(
        owner.rooms().approve_message(
            owner.device(),
            room_id,
            channel_id,
            held,
            held,
            base + 14 * MINUTE_MS,
        ),
        Err(ScopedRoomError::HeldMessageNotFound { .. })
    ));
    catch_up(&owner, &member, room_id, channel_id);
    assert_eq!(
        member.texts(room_id, channel_id),
        ["pills for you", "more PILLS now", "cheap pills here"]
    );

    // An edit of the approved message is judged again, as its own revision.
    let edit = owner
        .rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            held,
            "pills again",
            &[],
            base + 15 * MINUTE_MS,
        )
        .expect("edit the message")
        .operation_id;
    let review = view_of(&owner, room_id, channel_id, held)
        .unwrap()
        .review
        .expect("the edit waits for review");
    assert_eq!(review.revision_operation_id, edit);

    // A moderator deletes the member's held message with the delete it has.
    owner
        .rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            members,
            base + 16 * MINUTE_MS,
        )
        .expect("delete the held message");
    // An approval of a message deleted meanwhile is refused.
    assert!(matches!(
        owner.rooms().approve_message(
            owner.device(),
            room_id,
            channel_id,
            members,
            members,
            base + 17 * MINUTE_MS,
        ),
        Err(ScopedRoomError::HeldMessageNotFound { .. })
    ));
    let queued: Vec<RoomOperationId> = owner
        .rooms()
        .held_messages(owner.device(), room_id)
        .expect("read the queue")
        .iter()
        .map(|item| item.message.create_operation_id)
        .collect();
    assert_eq!(queued, [held]);
}

#[test]
fn a_block_is_refused_by_an_honest_sender_and_held_by_every_receiver() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms() - 3 * DAY_MS;
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let rule = entries_rule(vec![entry(
        "scam",
        RoomWordFilterMatch::WORD,
        RoomWordFilterAction::BLOCK,
    )]);
    owner
        .rooms()
        .set_word_filter(owner.device(), room_id, &rule, base + 10 * MINUTE_MS)
        .expect("set the word filter");

    // A sender that does not enforce the rule -- here one that has not
    // received it -- sends after it anyway.
    let unenforced = send(
        &member,
        room_id,
        channel_id,
        "a sc4m link",
        base + DAY_MS + 16 * MINUTE_MS,
    );
    catch_up(&member, &owner, room_id, channel_id);
    let review = view_of(&owner, room_id, channel_id, unenforced)
        .expect("a moderator reads it")
        .review
        .expect("every honest receiver holds it");
    assert_eq!(review.entries, ["scam"]);
    assert_eq!(
        owner
            .rooms()
            .held_messages(owner.device(), room_id)
            .expect("read the queue")
            .len(),
        1
    );

    // Once the rule reaches the member, its client names the entry and
    // refuses to send or edit the text.
    catch_up(&owner, &member, room_id, channel_id);
    let check = member
        .rooms()
        .check_outgoing_text(room_id, "a big SCAM, no pills", &[])
        .expect("check the text");
    assert_eq!(check.blocked, ["scam"]);
    assert!(check.held.is_empty());
    let refused = member.rooms().send_text(
        member.device(),
        room_id,
        channel_id,
        "a big scam",
        base + DAY_MS + 22 * MINUTE_MS,
    );
    assert!(
        matches!(
            &refused,
            Err(ScopedRoomError::WordFilterBlocked { entries, .. }) if entries == &["scam"]
        ),
        "{refused:?}"
    );
    let clean = send(
        &member,
        room_id,
        channel_id,
        "all good",
        base + DAY_MS + 23 * MINUTE_MS,
    );
    assert!(matches!(
        member.rooms().edit_text(
            member.device(),
            room_id,
            channel_id,
            clean,
            "scam after all",
            &[],
            base + DAY_MS + 24 * MINUTE_MS,
        ),
        Err(ScopedRoomError::WordFilterBlocked { .. })
    ));
    // Once governance arrives, its old causal claim exceeds the same signed bound.
    assert!(
        view_of(&member, room_id, channel_id, unenforced)
            .unwrap()
            .review
            .is_some()
    );
}

/// Plan slice S1: an app room's writer lanes carry messages like a text
/// channel's, so its held revisions join the review queue too.
#[test]
fn held_messages_include_app_rooms() {
    let owner = TestAccount::create("owner-app-hold");
    let member = TestAccount::create("member-app-hold");
    let base = base_ms();
    let (room_id, _text) = room_with_member(&owner, &member, base);
    let channel_id = owner
        .rooms()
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
            base + 1_000,
        )
        .expect("create the app room");
    catch_up(&owner, &member, room_id, channel_id);
    let rule = entries_rule(vec![entry(
        "pills",
        RoomWordFilterMatch::WORD,
        RoomWordFilterAction::HOLD,
    )]);
    owner
        .rooms()
        .set_word_filter(owner.device(), room_id, &rule, base + 10 * MINUTE_MS)
        .expect("set the word filter");
    let held = send(
        &owner,
        room_id,
        channel_id,
        "more PILLS now",
        base + 11 * MINUTE_MS,
    );
    catch_up(&owner, &member, room_id, channel_id);
    let queue = owner
        .rooms()
        .held_messages(owner.device(), room_id)
        .expect("read the queue");
    assert!(
        queue.iter().any(|item| {
            item.channel_id == channel_id && item.message.create_operation_id == held
        }),
        "the app room's held revision is in the queue"
    );
}

#[test]
fn a_held_message_is_gone_for_everyone_after_the_hold_days() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let rule = ScopedWordFilterRule {
        hold_days: 2,
        ..entries_rule(vec![entry(
            "pills",
            RoomWordFilterMatch::WORD,
            RoomWordFilterAction::HOLD,
        )])
    };
    owner
        .rooms()
        .set_word_filter(owner.device(), room_id, &rule, base + 10 * MINUTE_MS)
        .expect("set the word filter");
    catch_up(&owner, &member, room_id, channel_id);
    let sent_at = base + 11 * MINUTE_MS;
    let held = send(&member, room_id, channel_id, "more pills", sent_at);
    catch_up(&member, &owner, room_id, channel_id);
    let expires_at = sent_at + 2 * DAY_MS;

    owner.set_filter_clock(expires_at - 1);
    member.set_filter_clock(expires_at - 1);
    assert!(view_of(&member, room_id, channel_id, held).is_some());
    assert!(
        owner
            .rooms()
            .held_messages(owner.device(), room_id)
            .expect("read the queue")
            .iter()
            .any(|item| item.message.create_operation_id == held)
    );

    owner.set_filter_clock(expires_at);
    member.set_filter_clock(expires_at);
    assert!(view_of(&member, room_id, channel_id, held).is_none());
    assert!(view_of(&owner, room_id, channel_id, held).is_none());
    assert!(
        owner
            .rooms()
            .held_messages(owner.device(), room_id)
            .expect("read the queue")
            .is_empty()
    );
    assert!(matches!(
        owner.rooms().approve_message(
            owner.device(),
            room_id,
            channel_id,
            held,
            held,
            base + 20 * MINUTE_MS,
        ),
        Err(ScopedRoomError::HeldMessageNotFound { .. })
    ));
}

#[test]
fn the_built_in_lists_switch_on_and_off() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let english = RoomWordFilterPreset {
        list: RoomWordFilterPresetList::ENGLISH,
        action: RoomWordFilterAction::MASK,
    };
    owner
        .rooms()
        .set_word_filter(
            owner.device(),
            room_id,
            &presets_rule(vec![english], 7),
            base + 10 * MINUTE_MS,
        )
        .expect("switch the English list on");
    send(
        &owner,
        room_id,
        channel_id,
        "what bullshit",
        base + 11 * MINUTE_MS,
    );
    assert_eq!(owner.texts(room_id, channel_id), ["what ***"]);

    owner
        .rooms()
        .set_word_filter(
            owner.device(),
            room_id,
            &presets_rule(Vec::new(), 7),
            base + 12 * MINUTE_MS,
        )
        .expect("switch it off");
    assert_eq!(owner.texts(room_id, channel_id), ["what bullshit"]);

    let turkish = RoomWordFilterPreset {
        list: RoomWordFilterPresetList::TURKISH,
        action: RoomWordFilterAction::HOLD,
    };
    owner
        .rooms()
        .set_word_filter(
            owner.device(),
            room_id,
            &presets_rule(vec![turkish], 7),
            base + 13 * MINUTE_MS,
        )
        .expect("switch the Turkish list on");
    let held = send(
        &owner,
        room_id,
        channel_id,
        "sen bir SALAKSIN, salak",
        base + 14 * MINUTE_MS,
    );
    catch_up(&owner, &member, room_id, channel_id);
    let review = view_of(&owner, room_id, channel_id, held)
        .expect("its author reads it")
        .review
        .expect("the list holds it");
    assert_eq!(review.entries, ["salak"]);
    assert!(view_of(&member, room_id, channel_id, held).is_none());
    // The earlier message is no list's: it shows to the member as sent.
    assert_eq!(member.texts(room_id, channel_id), ["what bullshit"]);
}

#[test]
fn causal_verdicts_converge_and_an_early_moderator_can_approve() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room, channel) = room_with_member(&owner, &member, base);
    owner
        .rooms()
        .appoint_admin(owner.device(), room, member.account_id(), base + 50)
        .unwrap();
    catch_up(&owner, &member, room, channel);
    let early = send(&owner, room, channel, "scam before", base + MINUTE_MS);
    // The owner has higher conflict precedence, but the Admin's later page supersedes it.
    owner
        .rooms()
        .set_word_filter(
            owner.device(),
            room,
            &entries_rule(vec![entry(
                "scam",
                RoomWordFilterMatch::WORD,
                RoomWordFilterAction::HOLD,
            )]),
            base + 2 * MINUTE_MS,
        )
        .unwrap();
    catch_up(&owner, &member, room, channel);
    member
        .rooms()
        .set_word_filter(
            member.device(),
            room,
            &entries_rule(vec![
                entry(
                    "scam",
                    RoomWordFilterMatch::WORD,
                    RoomWordFilterAction::HOLD,
                ),
                entry(
                    "piyango",
                    RoomWordFilterMatch::WORD,
                    RoomWordFilterAction::HOLD,
                ),
            ]),
            base + 10 * MINUTE_MS,
        )
        .unwrap();
    let held = send(
        &member,
        room,
        channel,
        "p\u{200b}iy\u{ad}ango after",
        base + 11 * MINUTE_MS,
    );
    // This moderator receives the revision before the rule it is anchored under.
    let lane = authoring::channel_writer_scopes(&member.app, room, channel).unwrap();
    for scope in lane {
        import_scope(&member, &owner, room, scope);
    }
    catch_up(&member, &owner, room, channel);
    for device in [&owner, &member] {
        assert!(
            view_of(device, room, channel, early)
                .unwrap()
                .review
                .is_none()
        );
        assert_eq!(
            view_of(device, room, channel, held)
                .unwrap()
                .review
                .unwrap()
                .entries,
            ["piyango"]
        );
        assert!(
            device
                .rooms()
                .held_messages(device.device(), room)
                .unwrap()
                .iter()
                .any(|item| item.message.create_operation_id == held)
        );
    }
    owner
        .rooms()
        .approve_message(
            owner.device(),
            room,
            channel,
            held,
            held,
            base + 12 * MINUTE_MS,
        )
        .unwrap();
    catch_up(&owner, &member, room, channel);
    for device in [&owner, &member] {
        assert!(
            view_of(device, room, channel, held)
                .unwrap()
                .review
                .is_none()
        );
    }
}

#[test]
fn backdating_beyond_the_signed_anchor_bound_uses_current_rules() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms() - 3 * DAY_MS;
    let (room, channel) = room_with_member(&owner, &member, base);
    let revision = send(
        &member,
        room,
        channel,
        "scam",
        base + DAY_MS + 16 * MINUTE_MS,
    );
    catch_up(&member, &owner, room, channel);
    assert!(
        view_of(&owner, room, channel, revision)
            .unwrap()
            .review
            .is_none()
    );
    // Later governance places the claimed position outside the signed freshness bound.
    owner
        .rooms()
        .set_word_filter(
            owner.device(),
            room,
            &entries_rule(vec![entry(
                "scam",
                RoomWordFilterMatch::WORD,
                RoomWordFilterAction::HOLD,
            )]),
            base + 10 * MINUTE_MS,
        )
        .unwrap();
    catch_up(&owner, &member, room, channel);
    for device in [&owner, &member] {
        assert_eq!(
            view_of(device, room, channel, revision)
                .unwrap()
                .review
                .unwrap()
                .entries,
            ["scam"]
        );
    }
    assert!(
        owner
            .rooms()
            .held_messages(owner.device(), room)
            .unwrap()
            .iter()
            .any(|item| item.message.create_operation_id == revision)
    );
    owner
        .rooms()
        .approve_message(
            owner.device(),
            room,
            channel,
            revision,
            revision,
            base + DAY_MS + 17 * MINUTE_MS,
        )
        .unwrap();
    catch_up(&owner, &member, room, channel);
    for device in [&owner, &member] {
        assert!(
            view_of(device, room, channel, revision)
                .unwrap()
                .review
                .is_none()
        );
    }
}

/// A GIF whose title is `title`.
fn gif_titled(title: &str) -> hub_core::giphy::GiphyGif {
    use hub_core::giphy::{GiphyGif, GiphyGifId, GiphyMediaUrl, GiphyTitle};
    GiphyGif {
        id: GiphyGifId::parse("abc123").expect("a GIF id"),
        title: GiphyTitle::sanitized(title),
        animated_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy.gif")
            .expect("an animated URL"),
        still_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy_s.gif")
            .expect("a still URL"),
        width: 480,
        height: 270,
    }
}

/// The title of the GIF message `create_operation_id` as `account` reads it.
fn gif_title_of(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> String {
    match view_of(account, room_id, channel_id, create_operation_id)
        .expect("the GIF shows")
        .content
    {
        ScopedMessageContent::Available { gif: Some(gif), .. } => gif.gif.title.as_str().to_owned(),
        other => panic!("the message is no GIF: {other:?}"),
    }
}

/// Review M9: a GIF title is the sender's own text: every reader masks it
/// like message text, and an honest sender refuses a blocked one.
#[test]
fn a_gif_title_is_masked_and_a_blocked_one_refused() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let rule = entries_rule(vec![
        entry(
            "salak",
            RoomWordFilterMatch::PREFIX,
            RoomWordFilterAction::MASK,
        ),
        entry(
            "scam",
            RoomWordFilterMatch::WORD,
            RoomWordFilterAction::BLOCK,
        ),
    ]);
    owner
        .rooms()
        .set_word_filter(owner.device(), room_id, &rule, base + MINUTE_MS)
        .expect("set the word filter");
    catch_up(&owner, &member, room_id, channel_id);
    let rooms = member.rooms();
    rooms
        .ensure_writer_lane(member.device(), room_id, channel_id, base + 2 * MINUTE_MS)
        .expect("open the member's writer lane");
    let sent = rooms
        .send_gif(
            member.device(),
            room_id,
            channel_id,
            gif_titled("you are a SALAK friend"),
            None,
            None,
            base + 2 * MINUTE_MS,
        )
        .expect("send a GIF")
        .operation_id;
    catch_up(&member, &owner, room_id, channel_id);
    for account in [&owner, &member] {
        assert_eq!(
            gif_title_of(account, room_id, channel_id, sent),
            "you are a *** friend"
        );
    }
    let refused = rooms.send_gif(
        member.device(),
        room_id,
        channel_id,
        gif_titled("a scam link"),
        None,
        None,
        base + 3 * MINUTE_MS,
    );
    assert!(
        matches!(refused, Err(ScopedRoomError::WordFilterBlocked { .. })),
        "{refused:?}"
    );
}

/// Every AutoMod rule off, for the tests to change one at a time.
fn automod_rule() -> ScopedAutoModRule {
    ScopedAutoModRule {
        link_mode: RoomAutoModLinkMode::OFF,
        link_action: RoomAutoModAction::HOLD,
        link_exempt_role: None,
        link_domains: Vec::new(),
        mention_limit: 0,
        mention_action: RoomAutoModAction::HOLD,
        repeat_count: 0,
        repeat_window_seconds: 0,
        rate_count: 0,
        exempt_roles: Vec::new(),
    }
}

#[test]
fn automod_holds_links_and_mentions_but_exempts_the_owner_and_a_role() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let rule = ScopedAutoModRule {
        link_mode: RoomAutoModLinkMode::BLOCK_ALL,
        link_action: RoomAutoModAction::HOLD,
        mention_limit: 2,
        ..automod_rule()
    };
    owner
        .rooms()
        .set_automod(owner.device(), room_id, &rule, base + MINUTE_MS)
        .expect("set AutoMod");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let seen = member.rooms().automod(room_id).expect("read AutoMod");
    assert_eq!(seen.link_mode, RoomAutoModLinkMode::BLOCK_ALL);
    assert_eq!(seen.mention_limit, 2);
    assert!(!seen.can_moderate);

    let linked = send(
        &member,
        room_id,
        channel_id,
        "read https://example.com/x",
        base + 2 * MINUTE_MS,
    );
    let mentioned = send(
        &member,
        room_id,
        channel_id,
        "@ada @grace @linus hello",
        base + 2 * MINUTE_MS + 1_000,
    );
    catch_up(&member, &owner, room_id, channel_id);
    let view = view_of(&member, room_id, channel_id, linked).expect("the author sees it");
    assert_eq!(
        view.review.expect("held").reasons,
        [ScopedAutoModReason::Link]
    );
    let view = view_of(&member, room_id, channel_id, mentioned).expect("the author sees it");
    assert_eq!(
        view.review.expect("held").reasons,
        [ScopedAutoModReason::Mentions]
    );
    let check = member
        .rooms()
        .check_outgoing_text(room_id, "https://example.com and @ada @grace @linus", &[])
        .expect("check a send");
    assert_eq!(
        check.held_reasons,
        [ScopedAutoModReason::Link, ScopedAutoModReason::Mentions]
    );

    // The owner is exempt from every rule.
    let owner_link = send(
        &owner,
        room_id,
        channel_id,
        "https://example.com from the owner",
        base + 3 * MINUTE_MS,
    );
    assert!(
        view_of(&owner, room_id, channel_id, owner_link)
            .expect("the owner sees it")
            .review
            .is_none()
    );

    // A configured role exempts the member too.
    let role_id = owner
        .rooms()
        .define_role(
            owner.device(),
            room_id,
            "Trusted",
            RoomPermissions::NONE,
            ScopedRoleLook {
                color: None,
                badge: None,
                hoist: false,
            },
            base + 4 * MINUTE_MS,
        )
        .expect("define the role");
    owner
        .rooms()
        .assign_role(
            owner.device(),
            room_id,
            role_id,
            member.account_id(),
            base + 5 * MINUTE_MS,
        )
        .expect("assign the role");
    let exemption = ScopedAutoModRule {
        exempt_roles: vec![role_id],
        ..rule.clone()
    };
    owner
        .rooms()
        .set_automod(owner.device(), room_id, &exemption, base + 6 * MINUTE_MS)
        .expect("exempt the role");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let exempt_link = send(
        &member,
        room_id,
        channel_id,
        "https://example.com from a trusted member",
        base + 7 * MINUTE_MS,
    );
    assert!(
        view_of(&member, room_id, channel_id, exempt_link)
            .expect("the member sees it")
            .review
            .is_none()
    );
}

/// External findings 5, B10: AutoMod's mention limit counts the people and roles a message's
/// references name, each once, as well as the mentions its text spells: references whose
/// spans read as one name (or as no name at all) still notify everyone they name.
#[test]
fn automod_counts_the_people_and_roles_references_name() {
    use hub_core::channel_message_payload::{TextRef, TextRefTarget};
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let role_id = owner
        .rooms()
        .define_role(
            owner.device(),
            room_id,
            "Crew",
            RoomPermissions::NONE,
            ScopedRoleLook {
                color: None,
                badge: None,
                hoist: false,
            },
            base + MINUTE_MS,
        )
        .expect("define the role");
    let rule = ScopedAutoModRule {
        mention_limit: 2,
        ..automod_rule()
    };
    owner
        .rooms()
        .set_automod(owner.device(), room_id, &rule, base + 2 * MINUTE_MS)
        .expect("set AutoMod");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let text = "@aa @aa @aa hello";
    let refs = [
        TextRef {
            start: 0,
            end: 3,
            target: TextRefTarget::Member(owner.account_id()),
        },
        TextRef {
            start: 4,
            end: 7,
            target: TextRefTarget::Member(member.account_id()),
        },
        TextRef {
            start: 8,
            end: 11,
            target: TextRefTarget::Role(role_id),
        },
    ];
    let rooms = member.rooms();
    // The composer's check counts them as a reader does.
    let check = rooms
        .check_outgoing_text(room_id, text, &refs)
        .expect("check a send");
    assert_eq!(check.held_reasons, [ScopedAutoModReason::Mentions]);
    assert!(
        rooms
            .check_outgoing_text(room_id, text, &[])
            .expect("check a send")
            .held_reasons
            .is_empty()
    );
    // References to accounts that are no members are dropped by the honest send, so no reader
    // counts them, and neither does the composer.
    let strangers: Vec<TextRef> = (0..3_u8)
        .map(|index| TextRef {
            start: usize::from(index) * 4,
            end: usize::from(index) * 4 + 3,
            target: TextRefTarget::Member(AccountId::from_bytes([0x90 + index; 32])),
        })
        .collect();
    assert!(
        rooms
            .check_outgoing_text(room_id, text, &strangers)
            .expect("check a send")
            .held_reasons
            .is_empty()
    );
    rooms
        .ensure_writer_lane(member.device(), room_id, channel_id, base + 3 * MINUTE_MS)
        .expect("open the writer lane");
    let message = rooms
        .send_text_with_refs(
            member.device(),
            room_id,
            channel_id,
            text,
            &refs,
            base + 3 * MINUTE_MS,
            None,
        )
        .expect("send a message")
        .operation_id;
    catch_up(&member, &owner, room_id, channel_id);
    let view = view_of(&member, room_id, channel_id, message).expect("the author sees it");
    assert_eq!(view.references.len(), 3);
    assert_eq!(
        view.review.expect("held").reasons,
        [ScopedAutoModReason::Mentions]
    );
    // Two references naming one person and one spelled name stay within the limit.
    let within = rooms
        .send_text_with_refs(
            member.device(),
            room_id,
            channel_id,
            "@aa @aa @bob",
            &refs[..2]
                .iter()
                .map(|reference| TextRef {
                    target: TextRefTarget::Member(owner.account_id()),
                    ..*reference
                })
                .collect::<Vec<_>>(),
            base + 4 * MINUTE_MS,
            None,
        )
        .expect("send a message")
        .operation_id;
    assert!(
        view_of(&member, room_id, channel_id, within)
            .expect("the author sees it")
            .review
            .is_none()
    );
}

#[test]
fn automod_holds_repeated_text() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let repeat = ScopedAutoModRule {
        repeat_count: 3,
        repeat_window_seconds: 60,
        ..automod_rule()
    };
    owner
        .rooms()
        .set_automod(owner.device(), room_id, &repeat, base + MINUTE_MS)
        .expect("set the repeat rule");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    for step in 0..3 {
        send(
            &member,
            room_id,
            channel_id,
            "the same text",
            base + 2 * MINUTE_MS + step * 2_000,
        );
        catch_up(&member, &owner, room_id, channel_id);
        let _ = owner.page(room_id, channel_id);
    }
    let held = owner
        .rooms()
        .held_messages(owner.device(), room_id)
        .expect("read the queue");
    assert_eq!(held.len(), 1, "the third copy waits");
    assert_eq!(
        held[0].message.review.as_ref().expect("held").reasons,
        [ScopedAutoModReason::Repeat]
    );
}

#[test]
fn automod_holds_the_rate_excess() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let rate = ScopedAutoModRule {
        rate_count: 2,
        ..automod_rule()
    };
    owner
        .rooms()
        .set_automod(owner.device(), room_id, &rate, base + MINUTE_MS)
        .expect("set the rate rule");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    for step in 0..3 {
        send(
            &member,
            room_id,
            channel_id,
            &format!("message {step}"),
            base + 2 * MINUTE_MS + step * 1_000,
        );
        catch_up(&member, &owner, room_id, channel_id);
        let _ = owner.page(room_id, channel_id);
    }
    let held = owner
        .rooms()
        .held_messages(owner.device(), room_id)
        .expect("read the queue");
    assert_eq!(held.len(), 1, "the third message waits");
    assert_eq!(
        held[0].message.review.as_ref().expect("held").reasons,
        [ScopedAutoModReason::Rate]
    );
}

#[test]
fn automod_blocks_a_link_send_for_an_honest_sender() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_member(&owner, &member, base);
    let rule = ScopedAutoModRule {
        link_mode: RoomAutoModLinkMode::BLOCK_ALL,
        link_action: RoomAutoModAction::BLOCK,
        ..automod_rule()
    };
    owner
        .rooms()
        .set_automod(owner.device(), room_id, &rule, base + MINUTE_MS)
        .expect("set AutoMod");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));

    let check = member
        .rooms()
        .check_outgoing_text(room_id, "read https://example.com", &[])
        .expect("check the send");
    assert_eq!(check.blocked_reasons, [ScopedAutoModReason::Link]);
    let refused = member.rooms().send_text(
        member.device(),
        room_id,
        channel_id,
        "read https://example.com",
        base + 2 * MINUTE_MS,
    );
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::WordFilterBlocked { ref entries, .. })
                if entries.as_slice() == ["link"]
        ),
        "{refused:?}"
    );
}

/// Every message of `author`'s writer lane in `channel_id`, oldest first,
/// with the channel object of each one `author` holds.
fn lane_operations(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<(
    hub_core::room_scoped_operation::SignedRoomScopedOperation,
    Vec<hub_store::RoomScopedAdmissionObject>,
)> {
    let lanes = authoring::channel_writer_scopes(&author.app, room_id, channel_id)
        .expect("list the channel's writer lanes");
    let mut operations = Vec::new();
    for lane in lanes {
        if lane.subject_account_id != Some(author.account_id()) {
            continue;
        }
        for operation in
            authoring::fetch_scope_operations(author.app.store(), lane).expect("read the lane")
        {
            let mut objects = Vec::new();
            if operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE {
                let publication =
                    decode_scoped_channel_publication(&operation).expect("decode publication");
                let object_id = derive_channel_object_commitment_digest(&publication.commitment)
                    .expect("derive channel object id");
                objects.extend(
                    author
                        .app
                        .store()
                        .room_scoped_object(object_id)
                        .expect("read channel object"),
                );
            }
            operations.push((operation, objects));
        }
    }
    operations.sort_by_key(|(operation, _)| operation.unsigned.id_body.author_seq);
    operations
}

/// The AutoMod reasons `account` holds each of `creates` for, in order.
fn spam_holds(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    creates: &[RoomOperationId],
) -> Vec<Vec<ScopedAutoModReason>> {
    // Every listed create is indexed and every queued revision derived
    // first, so each row and hash the rules read is there.
    super::super::test_support::finish_deferred_index(&account.app, room_id);
    for _ in 0..8 {
        let _ = account.page(room_id, channel_id);
    }
    let page = account.page(room_id, channel_id);
    creates
        .iter()
        .map(|create| {
            page.iter()
                .find(|view| view.create_operation_id == *create)
                .expect("the message shows")
                .review
                .as_ref()
                .map(|review| review.reasons.clone())
                .unwrap_or_default()
        })
        .collect()
}

/// AutoMod's spam verdicts are a function of the stored messages: the
/// author's own device, a member that received them in order and one that
/// received them newest first with a restart in the middle hold exactly the
/// same messages -- the third copy for repeating, the fourth message in ten
/// seconds for the rate -- and a later message that breaks the run, or comes
/// after the window, is held by none.
#[test]
fn automod_spam_holds_agree_across_arrival_orders_and_a_restart() {
    let owner = TestAccount::create("owner-password");
    let member = TestAccount::create("member-password");
    let mut reader = TestAccount::create("reader-password");
    let base = base_ms();
    let (room_id, channel_id) = room_with_two_members(&owner, &member, &reader, base);
    let rule = ScopedAutoModRule {
        repeat_count: 3,
        repeat_window_seconds: 60,
        rate_count: 3,
        ..automod_rule()
    };
    owner
        .rooms()
        .set_automod(owner.device(), room_id, &rule, base + MINUTE_MS)
        .expect("set the spam rules");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    import_scope(&owner, &reader, room_id, authoring::space_scope(room_id));
    let at = base + 2 * MINUTE_MS;
    let creates: Vec<RoomOperationId> = [
        ("spam", 0),
        ("spam", 1_000),
        ("spam", 2_000),
        ("other", 3_000),
        ("spam", 30_000),
    ]
    .into_iter()
    .map(|(text, offset)| send(&member, room_id, channel_id, text, at + offset))
    .collect();
    let expected = vec![
        Vec::new(),
        Vec::new(),
        vec![ScopedAutoModReason::Repeat],
        vec![ScopedAutoModReason::Rate],
        Vec::new(),
    ];
    assert_eq!(spam_holds(&member, room_id, channel_id, &creates), expected);

    // In order.
    catch_up(&member, &owner, room_id, channel_id);
    assert_eq!(spam_holds(&owner, room_id, channel_id, &creates), expected);

    // Newest first, one operation at a time, with a restart halfway.
    let operations = lane_operations(&member, room_id, channel_id);
    let half = operations.len() / 2;
    for (index, (operation, objects)) in operations.into_iter().rev().enumerate() {
        if index == half {
            reader.restart("reader-password");
            for other in [&owner, &member] {
                reader.rooms().register_account_authority(
                    other
                        .rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
        reader
            .rooms()
            .import_operations(room_id, vec![operation], objects)
            .expect("import one operation");
    }
    // What waited in memory for its predecessors is gone with the restart:
    // the sender offers the lane again, as a peer resends what is missing.
    catch_up(&member, &reader, room_id, channel_id);
    // A member who does not moderate is not shown a held message at all.
    super::super::test_support::finish_deferred_index(&reader.app, room_id);
    for _ in 0..8 {
        let _ = reader.page(room_id, channel_id);
    }
    let page = reader.page(room_id, channel_id);
    let shown: Vec<bool> = creates
        .iter()
        .map(|create| page.iter().any(|view| view.create_operation_id == *create))
        .collect();
    let unheld: Vec<bool> = expected.iter().map(Vec::is_empty).collect();
    assert_eq!(shown, unheld);
}

/// A Space `owner` created at `at_ms` with `first` and `second` in it, then
/// one open channel whose key reached all three.
fn room_with_two_members(
    owner: &TestAccount,
    first: &TestAccount,
    second: &TestAccount,
    at_ms: u64,
) -> (RoomId, RoomChannelId) {
    let owner_rooms = owner.rooms();
    let room_id = owner_rooms
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    let everyone = [owner, first, second];
    for a in everyone {
        for b in everyone {
            if a.account_id() != b.account_id() {
                a.rooms().register_account_authority(
                    b.rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
    }
    for (step, member) in [first, second].into_iter().enumerate() {
        let offset = 100 * step as u64;
        let ticket = owner_rooms
            .invite(
                owner.device(),
                room_id,
                member.account_id(),
                at_ms + 10 + offset,
            )
            .expect("invite the member");
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        let request = member
            .rooms()
            .request_join(member.device(), &ticket, at_ms + 20 + offset)
            .expect("build join request");
        let acceptance = member
            .rooms()
            .accept_join(member.device(), &ticket, request, at_ms + 30 + offset)
            .expect("the member accepts the invite");
        owner_rooms
            .import_operations(room_id, vec![acceptance], Vec::new())
            .expect("the owner imports the acceptance");
    }
    let channel_id = owner_rooms
        .create_channel(owner.device(), room_id, "general", at_ms + 300)
        .expect("create channel");
    for member in [first, second] {
        catch_up(owner, member, room_id, channel_id);
    }
    (room_id, channel_id)
}
