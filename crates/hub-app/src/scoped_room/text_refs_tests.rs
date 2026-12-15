//! #220: stable `#channel`, `@person` and `@role` references
//! (`super::text_refs`). Two accounts exchange operations with
//! [`super::ScopedRoomUseCases::import_operations`]; no session runs.
//! `TestAccount` and the fixtures are trimmed copies of `replies_tests.rs`'
//! own, per `history_tests.rs`' doc comment about copying rather than
//! sharing helpers across sibling test modules.

use std::sync::Arc;

use hub_core::{
    channel_message_payload::{CHANNEL_REF_NEUTRAL, TextRef, TextRefTarget},
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::RoomChannelType,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedMessageContent, ScopedMessageView, ScopedTextReference, ScopedTextReferenceTarget,
    authoring,
    text_refs::{ShownRef, compose},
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

/// A Space with `member` in it and the open channels "general" and
/// "random", which `member` holds, and the private channel "staff" only the
/// owner reads. Consumes `at_ms ..= at_ms + 80`.
fn space(
    owner: &TestAccount,
    member: &TestAccount,
    at_ms: u64,
) -> (RoomId, RoomChannelId, RoomChannelId, RoomChannelId) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    register_each_other(owner, member, room_id);
    join(owner, member, room_id, at_ms + 10);
    let general = rooms
        .create_channel(owner.device(), room_id, "general", at_ms + 40)
        .expect("create general");
    let random = rooms
        .create_channel(owner.device(), room_id, "random", at_ms + 50)
        .expect("create random");
    let staff = rooms
        .create_channel_with_access(owner.device(), room_id, "staff", &[], at_ms + 60)
        .expect("create the private staff channel");
    catch_up(owner, member, room_id, general);
    catch_up(owner, member, room_id, random);
    (room_id, general, random, staff)
}

/// Authors `text` with `refs` in `channel_id` as `author`, through the one
/// text authoring every send uses; returns the create operation id.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    refs: &[TextRef],
    now_ms: u64,
) -> RoomOperationId {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    scoped
        .author_text(
            author.device(),
            room_id,
            channel_id,
            text,
            refs,
            None,
            None,
            now_ms,
            None,
            None,
        )
        .expect("send a message")
        .operation_id
}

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

fn text_of(view: &ScopedMessageView) -> &str {
    match &view.content {
        ScopedMessageContent::Available {
            text: Some(text), ..
        } => text,
        other => panic!("no text: {other:?}"),
    }
}

/// The text the author wrote into the message, as every reader decrypts it.
fn wire_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> String {
    account
        .app
        .scoped_rooms()
        .shown_message_body(account.device(), room_id, channel_id, create_operation_id)
        .expect("open the message")
        .expect("the message opens")
        .payload
        .text
        .expect("text")
        .into_inner()
}

fn channel(start: usize, end: usize, channel_id: RoomChannelId) -> TextRef {
    TextRef {
        start,
        end,
        target: TextRefTarget::Channel(channel_id),
    }
}

fn shown(start: usize, end: usize, target: ScopedTextReferenceTarget) -> ScopedTextReference {
    ScopedTextReference { start, end, target }
}

fn text_channel(channel_id: RoomChannelId) -> ScopedTextReferenceTarget {
    ScopedTextReferenceTarget::Channel {
        channel_id,
        channel_type: RoomChannelType::TEXT,
    }
}

/// A public mention shows the channel's current name to every reader; a
/// private channel's name is never written into the message, and a mention
/// of it from another channel carries no id to anyone; a rename shows in old
/// messages, and a deletion leaves a neutral, id-less reference.
#[test]
fn channel_references_resolve_per_reader_and_never_write_a_private_name() {
    let owner = TestAccount::create("r220-channels-owner");
    let member = TestAccount::create("r220-channels-member");
    let (room_id, general, random, staff) = space(&owner, &member, 1_000);
    let text = "see #random and #staff";
    let message = send(
        &owner,
        room_id,
        general,
        text,
        &[channel(4, 11, random), channel(16, 22, staff)],
        1_200,
    );
    // The private name never reaches the wire, and a private channel's
    // reference from another channel carries no id in the extension either.
    let wire = wire_text(&owner, room_id, general, message);
    assert_eq!(wire, format!("see #random and {CHANNEL_REF_NEUTRAL}"));
    let body = owner
        .app
        .scoped_rooms()
        .shown_message_body(owner.device(), room_id, general, message)
        .expect("open the message")
        .expect("the message opens");
    let channel_refs = body
        .payload
        .ext
        .channel_refs
        .as_ref()
        .map(hub_core::bounded::BoundedVec::as_slice)
        .unwrap_or_default();
    assert_eq!(channel_refs.len(), 1, "{channel_refs:?}");
    assert_eq!(channel_refs[0].channel_id, random);

    // Its own reader sees the neutral text too: the id is not in the body,
    // so nobody resolves it; the member, who does not read it, sees the same.
    let owner_view = view_of(&owner, room_id, general, message);
    assert_eq!(text_of(&owner_view), wire);
    assert_eq!(
        owner_view.references,
        vec![shown(4, 11, text_channel(random))]
    );
    catch_up(&owner, &member, room_id, general);
    let member_view = view_of(&member, room_id, general, message);
    assert_eq!(text_of(&member_view), wire);
    assert_eq!(
        member_view.references,
        vec![shown(4, 11, text_channel(random))]
    );

    // A rename shows in the old message, for both.
    owner
        .app
        .scoped_rooms()
        .update_channel(
            owner.device(),
            room_id,
            random,
            Some("lounge"),
            None,
            None,
            1_300,
        )
        .expect("rename random");
    catch_up(&owner, &member, room_id, random);
    let member_view = view_of(&member, room_id, general, message);
    assert_eq!(
        text_of(&member_view),
        format!("see #lounge and {CHANNEL_REF_NEUTRAL}")
    );
    assert_eq!(
        member_view.references[0],
        shown(4, 11, text_channel(random))
    );

    // A deleted channel reads as unknown, and its id is withheld.
    owner
        .app
        .scoped_rooms()
        .archive_channel(owner.device(), room_id, random, 1_400)
        .expect("delete random");
    catch_up(&owner, &member, room_id, random);
    let member_view = view_of(&member, room_id, general, message);
    assert_eq!(
        text_of(&member_view),
        format!("see {CHANNEL_REF_NEUTRAL} and {CHANNEL_REF_NEUTRAL}")
    );
    assert!(
        member_view
            .references
            .iter()
            .all(|reference| reference.target == ScopedTextReferenceTarget::UnknownChannel)
    );
}

#[test]
fn a_private_pick_still_hides_its_name_if_archived_while_queued() {
    let owner = TestAccount::create("r220-queued-owner");
    let member = TestAccount::create("r220-queued-member");
    let (room_id, general, _, staff) = space(&owner, &member, 1_000);
    owner
        .app
        .scoped_rooms()
        .archive_channel(owner.device(), room_id, staff, 1_200)
        .expect("archive staff");
    let message = send(
        &owner,
        room_id,
        general,
        "see #staff",
        &[channel(4, 10, staff)],
        1_300,
    );
    assert_eq!(
        wire_text(&owner, room_id, general, message),
        format!("see {CHANNEL_REF_NEUTRAL}")
    );
}

/// A private channel's mention in its own channel keeps its reference: every
/// reader of the message already reads the channel.
#[test]
fn a_private_channels_mention_in_its_own_channel_keeps_its_reference() {
    let owner = TestAccount::create("r220-self-channel-owner");
    let member = TestAccount::create("r220-self-channel-member");
    let (room_id, _general, _random, staff) = space(&owner, &member, 1_000);
    let message = send(
        &owner,
        room_id,
        staff,
        "see #staff",
        &[channel(4, 10, staff)],
        1_200,
    );
    let body = owner
        .app
        .scoped_rooms()
        .shown_message_body(owner.device(), room_id, staff, message)
        .expect("open the message")
        .expect("the message opens");
    let expected = format!("see {CHANNEL_REF_NEUTRAL}");
    assert_eq!(
        body.payload.text.as_ref().map(|text| text.as_str()),
        Some(expected.as_str())
    );
    let channel_refs = body
        .payload
        .ext
        .channel_refs
        .as_ref()
        .map(hub_core::bounded::BoundedVec::as_slice)
        .unwrap_or_default();
    assert_eq!(channel_refs.len(), 1);
    assert_eq!(channel_refs[0].channel_id, staff);
    assert_eq!(
        text_of(&view_of(&owner, room_id, staff, message)),
        "see #staff"
    );
}

/// The author keeps only what it may name: a span not at `#`, a channel of
/// no Space it knows, an account that is no member and a role that does not
/// stand are dropped, and their text stays as typed.
#[test]
fn an_author_drops_references_it_may_not_make() {
    let owner = TestAccount::create("r220-drop-owner");
    let member = TestAccount::create("r220-drop-member");
    let (room_id, general, random, _) = space(&owner, &member, 1_000);
    let text = "see #random @nobody @ghost";
    let refs = [
        channel(0, 3, random),
        channel(4, 11, RoomChannelId::from_bytes([9; 32])),
        TextRef {
            start: 12,
            end: 19,
            target: TextRefTarget::Member(AccountId::from_bytes([8; 32])),
        },
        TextRef {
            start: 20,
            end: 26,
            target: TextRefTarget::Role(RoomOperationId::from_bytes([7; 32])),
        },
    ];
    let message = send(&owner, room_id, general, text, &refs, 1_200);
    let body = owner
        .app
        .scoped_rooms()
        .shown_message_body(owner.device(), room_id, general, message)
        .expect("open")
        .expect("opens");
    assert_eq!(body.payload.text.unwrap().as_str(), text);
    assert_eq!(body.payload.ext, Default::default());
    assert!(
        view_of(&owner, room_id, general, message)
            .references
            .is_empty()
    );
}

/// People and roles: a member mention names its account for every reader,
/// under the name this device holds when it holds one; a role mention shows
/// the role's current name.
#[test]
fn person_and_role_references_resolve_by_id() {
    let owner = TestAccount::create("r220-people-owner");
    let member = TestAccount::create("r220-people-member");
    let (room_id, general, _, _) = space(&owner, &member, 1_000);
    let role_id = owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            "Crew",
            RoomPermissions::VIEW_CHANNEL,
            Default::default(),
            1_100,
        )
        .expect("define a role");
    let text = "@someone and @team";
    let refs = [
        TextRef {
            start: 0,
            end: 8,
            target: TextRefTarget::Member(member.account_id()),
        },
        TextRef {
            start: 13,
            end: 18,
            target: TextRefTarget::Role(role_id),
        },
    ];
    let message = send(&owner, room_id, general, text, &refs, 1_200);
    catch_up(&owner, &member, room_id, general);
    let view = view_of(&member, room_id, general, message);
    let shown_text = text_of(&view);
    assert!(shown_text.ends_with(" and @Crew"), "{shown_text}");
    assert_eq!(view.references.len(), 2);
    let person = &view.references[0];
    assert!(matches!(
        person.target,
        ScopedTextReferenceTarget::Member { account_id, .. } if account_id == member.account_id()
    ));
    assert!(shown_text[person.start..person.end].starts_with('@'));
    let role = &view.references[1];
    assert_eq!(role.target, ScopedTextReferenceTarget::Role { role_id });
    assert_eq!(&shown_text[role.start..role.end], "@Crew");
}

/// An edit's references replace the message's with its text: a new mention
/// shows, and an edit without one clears them.
#[test]
fn an_edit_replaces_the_references_with_its_text() {
    let owner = TestAccount::create("r220-edit-owner");
    let member = TestAccount::create("r220-edit-member");
    let (room_id, general, random, _) = space(&owner, &member, 1_000);
    let message = send(
        &owner,
        room_id,
        general,
        "see #random",
        &[channel(4, 11, random)],
        1_200,
    );
    let scoped = owner.app.scoped_rooms();
    scoped
        .edit_text(
            owner.device(),
            room_id,
            general,
            message,
            "ping #general",
            &[channel(5, 13, general)],
            1_300,
        )
        .expect("edit with a new mention");
    catch_up(&owner, &member, room_id, general);
    let view = view_of(&member, room_id, general, message);
    assert_eq!(text_of(&view), "ping #general");
    assert_eq!(view.references, vec![shown(5, 13, text_channel(general))]);

    scoped
        .edit_text(
            owner.device(),
            room_id,
            general,
            message,
            "plain now",
            &[],
            1_400,
        )
        .expect("edit without a mention");
    catch_up(&owner, &member, room_id, general);
    let view = view_of(&member, room_id, general, message);
    assert_eq!(text_of(&view), "plain now");
    assert!(view.references.is_empty());
}

/// The shown text: the word filter's mask applies outside the references
/// and every later range shifts by both the masks and the resolved names.
#[test]
fn compose_masks_outside_references_and_shifts_their_ranges() {
    let text = "bad #x and bad";
    let refs = [ShownRef {
        start: 4,
        end: 6,
        replacement: Some("#longer".to_owned()),
        target: ScopedTextReferenceTarget::UnknownChannel,
    }];
    // "bad" masked before and after; a mask over the reference is cut.
    let (shown_text, ranges) = compose(text, &[(0, 3), (4, 6), (11, 14)], &refs);
    assert_eq!(shown_text, "*** #longer and ***");
    assert_eq!(
        ranges,
        vec![shown(4, 11, ScopedTextReferenceTarget::UnknownChannel)]
    );
    // A mask that spans a reference keeps its parts on either side.
    let (shown_text, ranges) = compose(text, &[(0, 10)], &refs);
    assert_eq!(shown_text, "***#longer*** bad");
    assert_eq!((ranges[0].start, ranges[0].end), (3, 10));
    // A reference kept as written.
    let kept = [ShownRef {
        replacement: None,
        ..refs[0].clone()
    }];
    assert_eq!(compose(text, &[], &kept).0, text);
}

/// Review scoped-room-rest: the word filter masks a blocked word inside a
/// member reference whose name this device does not hold; the raw span cannot
/// carry the word through unmasked.
#[test]
fn a_blocked_word_inside_an_unnamed_reference_is_masked() {
    let refs = [ShownRef {
        start: 0,
        end: 5,
        replacement: None,
        target: ScopedTextReferenceTarget::Member {
            account_id: AccountId::from_bytes([7; 32]),
            named: false,
        },
    }];
    let (shown_text, ranges) = compose("@scam", &[(1, 5)], &refs);
    assert_eq!(shown_text, "***");
    assert!(ranges.is_empty(), "a fully masked reference shows no range");
}
