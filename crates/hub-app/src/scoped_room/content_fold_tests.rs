//! In-process tests for the fix to ADR 0055 plan slice S42c's wedged writer
//! lanes, and for what replaced it (plan slice S46d): a reaction or a
//! moderator's tombstone naming another lane's create never leaves its own
//! lane pending, since every writer-lane operation -- authored here or
//! admitted from a peer -- is judged by its own lane position in the content
//! index, never by a fold of its channel's content. Accounts exchange
//! operations with [`super::ScopedRoomUseCases::import_operations`] and
//! `admit_batch`, so every admission step is explicit; no session or runtime
//! runs, so every test authors against small constants. `TestAccount` and
//! the fixtures are trimmed copies of
//! `reactions_tests.rs`' and `session_tests.rs`' own, per `history_tests.rs`'
//! doc comment about copying rather than sharing helpers across sibling test
//! modules.

use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::{ChannelObjectKind, derive_channel_object_commitment_digest},
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationError, decode_scoped_channel_publication,
    },
    codec::CanonicalWireError,
    governance::{DeviceAuthorizedPayload, GovernanceRefs},
    ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, RootVaultSession, VaultPassword, VaultRecordKind};
use hub_room::ScopedRejectReason;
use hub_store::{LocalIdentity, RoomScopedAdmissionObject, VaultKey};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use crate::{
    HubApp, InitialVaultProtector, UnlockedLocalDevice,
    pairing_authorization::load_current_governance,
};

use super::{
    ScopedAdmissionReport, ScopedMessageAfterCursor, ScopedMessageContent, ScopedMessageCursor,
    ScopedMessagePageRequest, ScopedMessageView, ScopedReactionSummary, ScopedRoomError, authoring,
    governance, index, reaction_states,
};

const THUMBS_UP: &str = "\u{1f44d}";

/// One locally created account plus its data directory, closed over its own
/// `HubApp`, with the password its root vault opens with.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
    password: String,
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
            password: password.to_owned(),
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }
}

/// Unlocks `account`'s root vault with its own test password.
fn unlock_root(account: &TestAccount) -> RootVaultSession {
    account
        .app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account.account_id(), VaultRecordKind::Root),
            &VaultPassword::new(&account.password),
            0,
        )
        .expect("unlock root vault")
}

/// Authorizes `device` as another active device of `account`, the root
/// operation a completed pairing appends, and rebuilds the account view.
fn authorize_device(account: &TestAccount, device: &DeviceKeyBundle) {
    let account_id = account.account_id();
    let store = account.app.store();
    let current = load_current_governance(store, account_id).expect("load governance");
    let reduction = current.complete().reduction();
    let payload = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id: IrohEndpointId::from_bytes([70; 32]),
    };
    let highest = reduction
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .expect("accepted governance");
    let parents = GovernanceRefs::new(current.frontier().to_vec()).expect("governance parents");
    let root = unlock_root(account);
    let authorization = root
        .root()
        .authorize_device_payload(payload, parents, highest + 1)
        .expect("authorize device");
    root.lock();
    let mut operations = current.operations().to_vec();
    operations.push(authorization.clone());
    let updated = validate_complete_governance(account_id, &operations).expect("governance");
    let manifest = updated
        .authority_snapshot()
        .expect("authority snapshot")
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, &operations)
        .expect("validate manifest");
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .expect("validated manifest");
    store
        .append_governance_with_manifest(&authorization, current.frontier(), &validated)
        .expect("append authorization");
    account
        .app
        .rebuild_account(account_id, &[])
        .expect("rebuild account");
    account
        .app
        .rebuild_account_view(account_id)
        .expect("rebuild account view");
}

/// The channel object `operation`'s publication names, as `holder` holds
/// it: none for an operation that is no `MESSAGE`.
fn object_of(
    holder: &TestAccount,
    operation: &SignedRoomScopedOperation,
) -> Option<RoomScopedAdmissionObject> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return None;
    }
    let publication = match decode_scoped_channel_publication(operation) {
        Ok(publication) => publication,
        // A publication kind this build does not know names no object it can hold.
        Err(ChannelPublicationError::Canonical(CanonicalWireError::Unknown(_))) => return None,
        Err(error) => panic!("decode publication: {error:?}"),
    };
    let object_id = derive_channel_object_commitment_digest(&publication.commitment)
        .expect("derive channel object id");
    holder
        .app
        .store()
        .room_scoped_object(object_id)
        .expect("read channel object")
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
    let objects = operations
        .iter()
        .filter_map(|operation| object_of(from, operation))
        .collect();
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

/// A Space `owner` created with `member` in it and then one open channel,
/// whose key reached both, which `member` holds the authority scope of and
/// the owner's lane, which carries the key (ADR 0055 plan slice S46a).
/// Consumes `at_ms ..= at_ms + 40`.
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
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    import_scope(
        owner,
        member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    import_lanes_of(owner, member, room_id, channel_id, owner.account_id());
    (room_id, channel_id)
}

/// A group `owner` created with `member` in it and its text channel, whose
/// key reached both and which `member` holds the authority scope of and the
/// owner's lane. Consumes `at_ms ..= at_ms + 60`.
fn group_with_member(
    owner: &TestAccount,
    member: &TestAccount,
    at_ms: u64,
) -> (RoomId, RoomChannelId) {
    let group = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Group", at_ms)
        .expect("create group");
    let room_id = group.room_id;
    register_each_other(owner, member, room_id);
    join(owner, member, room_id, at_ms + 10);
    owner
        .app
        .scoped_rooms()
        .refresh_channel_epoch(owner.device(), room_id, group.text_channel_id, at_ms + 50)
        .expect("seal the group's text channel to the member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    import_scope(
        owner,
        member,
        room_id,
        authoring::channel_scope(room_id, group.text_channel_id),
    );
    import_lanes_of(
        owner,
        member,
        room_id,
        group.text_channel_id,
        owner.account_id(),
    );
    (room_id, group.text_channel_id)
}

/// The writer lanes `holder` holds of `channel_id` that `author` writes.
fn lanes_of(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
) -> Vec<RoomScopeIdBody> {
    authoring::channel_writer_scopes(&holder.app, room_id, channel_id)
        .expect("list the channel's writer lanes")
        .into_iter()
        .filter(|lane| lane.subject_account_id == Some(author))
        .collect()
}

/// Imports into `to` every writer lane of `channel_id` `from` holds of
/// `author`, requiring nothing to stay pending.
fn import_lanes_of(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
) {
    for lane in lanes_of(from, room_id, channel_id, author) {
        let report = import_scope(from, to, room_id, lane);
        assert!(report.pending.is_empty(), "{report:?}");
    }
}

/// Every operation `holder` holds in `channel_id`'s writer lanes.
fn lane_operations(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<SignedRoomScopedOperation> {
    let mut operations = Vec::new();
    for lane in authoring::channel_writer_scopes(&holder.app, room_id, channel_id)
        .expect("list the channel's writer lanes")
    {
        operations.extend(
            authoring::fetch_scope_operations(holder.app.store(), lane)
                .expect("read the lane's operations"),
        );
    }
    operations
}

/// `author`'s operation `operation_id` in one of `channel_id`'s writer
/// lanes.
fn authored(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    operation_id: RoomOperationId,
) -> SignedRoomScopedOperation {
    lane_operations(author, room_id, channel_id)
        .into_iter()
        .find(|operation| operation.unsigned.operation_id == operation_id)
        .expect("the author holds the operation")
}

/// The membership incarnation `account_id` holds in `holder`'s Space state.
fn membership(holder: &TestAccount, room_id: RoomId, account_id: AccountId) -> RoomOperationId {
    governance::state(&holder.app, room_id)
        .expect("read the Space's governance")
        .membership(account_id)
        .expect("the account is a member")
}

/// `member`'s operation of `kind` with `body` at `seq` of its lane of
/// `channel_id` under `membership`, after `previous`, signed by its device.
fn forged_lane_operation(
    member: &TestAccount,
    (room_id, channel_id, membership): (RoomId, RoomChannelId, RoomOperationId),
    (seq, previous): (u64, Option<RoomOperationId>),
    kind: RoomOperationKind,
    body: Vec<u8>,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let device = member.device();
    let writer = authoring::writer_scope(room_id, channel_id, member.account_id(), membership);
    let manifest_id = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the member's authority")
        .current_manifest()
        .manifest_id;
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: member.account_id(),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        author_seq: seq,
        previous_operation_id: previous,
        causal_parents: BoundedVec::new(Vec::new()).expect("no parent"),
        authority: authoring::writer_authority(room_id, channel_id, membership)
            .expect("the lane's authority"),
        created_at_ms,
        operation_kind: kind,
        operation_body: BoundedBytes::new(body).expect("bound the body"),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).expect("derive the id");
    device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .expect("sign the forged operation")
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

/// `author` reacts to `message` with a thumbs-up.
fn react(author: &TestAccount, message: Message, now_ms: u64) {
    author
        .app
        .scoped_rooms()
        .set_reaction(
            author.device(),
            message.room_id,
            message.channel_id,
            message.message_id,
            THUMBS_UP,
            true,
            now_ms,
        )
        .expect("react");
}

/// `account`'s view of `message`.
fn view_of(account: &TestAccount, message: Message) -> ScopedMessageView {
    let page = ScopedMessagePageRequest {
        before: None,
        limit: 50,
    };
    account
        .app
        .scoped_rooms()
        .messages(account.device(), message.room_id, message.channel_id, page)
        .expect("read the channel's messages")
        .messages
        .into_iter()
        .find(|view| view.message_id == message.message_id)
        .expect("the message is listed")
}

/// The content of a message showing `body` and no attachment.
fn text(body: &str) -> ScopedMessageContent {
    ScopedMessageContent::Available {
        text: Some(body.to_owned()),
        attachments: Vec::new(),
        gif: None,
        gif_invalid: false,
        sticker: None,
    }
}

/// #51: hands `to` every reaction state `from` holds of `channel_id`.
fn move_states(from: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let states = reaction_states::channel_records(from.app.store(), topic).expect("the states");
    to.app
        .scoped_rooms()
        .receive_reaction_states(room_id, states)
        .expect("take the states");
}

/// Before the fix a reaction to another member's message left the reactor's
/// lane pending on every fold but the channel's whole content, so its next
/// message was refused as pending here and never admitted there.
#[test]
fn a_member_reacts_to_the_owners_message_then_sends_and_the_owner_admits_both() {
    let owner = TestAccount::create("s42c-fix-send-owner");
    let member = TestAccount::create("s42c-fix-send-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "react to me", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());

    react(&member, message, 1_200);
    let reply = send(&member, room_id, channel_id, "and a reply", 1_210);
    assert_eq!(view_of(&member, reply).content, text("and a reply"));

    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    move_states(&member, &owner, room_id, channel_id);
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![ScopedReactionSummary {
            emoji: THUMBS_UP.to_owned(),
            count: 1,
            reacted_by_me: false,
        }]
    );
    assert_eq!(view_of(&owner, reply).content, text("and a reply"));
}

/// An edit admitted on its own, in a batch after the reaction and the
/// message it edits, is admitted at once rather than chasing a reaction the
/// member's lanes alone leave pending: the content index judges it by its
/// lane position (ADR 0055 plan slice S46d), and a read of the channel
/// afterwards folds it in.
#[test]
fn the_owner_admits_the_members_later_edit_in_a_batch_of_its_own() {
    let owner = TestAccount::create("s42c-fix-edit-owner");
    let member = TestAccount::create("s42c-fix-edit-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "react to me", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    react(&member, message, 1_200);
    let draft = send(&member, room_id, channel_id, "first draft", 1_210);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());

    let edit = member
        .app
        .scoped_rooms()
        .edit_text(
            member.device(),
            room_id,
            channel_id,
            draft.create_operation_id,
            "final text",
            &[],
            1_220,
        )
        .expect("the member edits its message");
    let operation = authored(&member, room_id, channel_id, edit.operation_id);
    let objects = object_of(&member, &operation).into_iter().collect();
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![operation], objects)
        .expect("the owner admits the edit");
    assert_eq!(report.admitted, vec![edit.operation_id], "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");

    let state = authoring::fetch_channel_content_state(&owner.app, room_id, channel_id)
        .expect("fold the channel's content");
    assert!(state.is_admitted(edit.operation_id));
    assert_eq!(view_of(&owner, draft).content, text("final text"));
}

/// A second device of the reactor opens its lane after the first reacted:
/// its `OPENED` names the reaction as a causal parent.
#[test]
fn a_second_device_of_the_reactor_opens_its_lane_after_the_first_reacted() {
    let owner = TestAccount::create("s42c-fix-device-owner");
    let member = TestAccount::create("s42c-fix-device-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "react to me", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    react(&member, message, 1_200);
    // The owner admits the reaction while it still holds the manifest the
    // first device signed it under. An operation signed under an older
    // manifest than the one the verifier holds is plan slice S37d's case.
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());

    let second = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("generate a device");
    authorize_device(&member, &second);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(&second, room_id, channel_id, 1_300)
        .expect("the second device opens its lane");
    let state = authoring::fetch_channel_content_state(&member.app, room_id, channel_id)
        .expect("fold the channel's content");
    let membership = state
        .channel_lane_basis(channel_id, member.account_id())
        .expect("the member reads the channel");
    assert!(
        state
            .writer_lane_devices(channel_id, member.account_id(), membership)
            .is_some_and(|devices| devices.contains(&(second.device_id(), second.generation())))
    );

    // The owner learns the member's new device, then admits all of it.
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("the member's authority"),
    );
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
}

/// ADR 0055 plan slice S37d and #51: the owner learns the member's newer
/// manifest -- a second device paired -- before it ever sees the reaction
/// state the first device signed; the state verifies against the newest
/// manifest, in which its device stays active, and counts at once.
#[test]
fn a_reaction_signed_under_an_older_manifest_admits_once_the_newer_one_is_known() {
    let owner = TestAccount::create("s37d-older-manifest-owner");
    let member = TestAccount::create("s37d-older-manifest-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "react to me", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    react(&member, message, 1_200);

    let second = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("generate a device");
    authorize_device(&member, &second);
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(&second, room_id, channel_id, 1_300)
        .expect("the second device opens its lane");

    // The owner learns the member's new device first, then admits all of it:
    // `import_lanes_of` refuses anything left pending.
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("the member's authority"),
    );
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    move_states(&member, &owner, room_id, channel_id);
    assert_eq!(
        view_of(&owner, message).reactions,
        vec![ScopedReactionSummary {
            emoji: THUMBS_UP.to_owned(),
            count: 1,
            reacted_by_me: false,
        }]
    );
}

/// A moderator's tombstone lives in its own lane and names another member's
/// create: before the fix it left the moderator's lane pending, so its next
/// message was refused.
#[test]
fn a_moderator_deletes_another_members_message_then_sends() {
    let owner = TestAccount::create("s42c-fix-moderator-owner");
    let member = TestAccount::create("s42c-fix-moderator-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let doomed = send(&member, room_id, channel_id, "remove me", 1_100);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());

    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            doomed.create_operation_id,
            1_200,
        )
        .expect("the owner deletes the member's message");
    let after = send(&owner, room_id, channel_id, "carrying on", 1_210);
    assert_eq!(view_of(&owner, after).content, text("carrying on"));

    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    assert_eq!(
        view_of(&member, doomed).content,
        ScopedMessageContent::Deleted
    );
    assert_eq!(view_of(&member, after).content, text("carrying on"));
}

/// ADR 0055 plan slices S46d and S46m: a send folds none of its channel's
/// content, whatever that content gained since: after a first send, the
/// next one reads only the room's governance as the evaluator last built
/// it.
#[test]
fn a_send_folds_none_of_its_channels_content() {
    let owner = TestAccount::create("s42c-fix-cache-owner");
    let member = TestAccount::create("s42c-fix-cache-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "react to me", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    react(&member, message, 1_200);
    let member_rooms = member.app.scoped_rooms();
    member_rooms
        .send_text(member.device(), room_id, channel_id, "warm-up", 1_210)
        .expect("the first send");

    let builds = governance::state_builds(&member.app);
    member_rooms
        .send_text(member.device(), room_id, channel_id, "served", 1_220)
        .expect("the next send");
    assert_eq!(
        governance::state_builds(&member.app),
        builds,
        "the governance is read as it was built"
    );
}

/// P-FORWARD-COMPAT (note 17, section 2.4): a writer-lane `MESSAGE` whose
/// channel publication kind or object kind this build does not know is
/// stored without effect, and neither the same author's later known message
/// nor history paging across it stalls. Each forged body takes an admitted
/// message's publication and changes one kind, as a newer build's body would
/// arrive; the member imports them into its own store, so its next send has
/// to chain after them.
fn an_unknown_publication_or_object_kind_does_not_stall_the_lane_or_paging(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    let before = send(member, room_id, channel_id, "before", 1_100);
    import_lanes_of(member, owner, room_id, channel_id, member.account_id());
    let before_operation = authored(member, room_id, channel_id, before.create_operation_id);
    let tip = lane_operations(member, room_id, channel_id)
        .into_iter()
        .filter(|operation| operation.unsigned.id_body.author_account_id == member.account_id())
        .max_by_key(|operation| operation.unsigned.id_body.author_seq)
        .expect("the member's lane");
    let mut unknown_body = before_operation
        .unsigned
        .id_body
        .operation_body
        .as_slice()
        .to_vec();
    // The publication's version byte, then its kind: a number no build defines.
    unknown_body[1] = 99;
    // The same message with only its object kind changed: object kind 6 is
    // the next lane addition this build does not know yet (5 is the mini
    // app update).
    let mut unknown_object_body = before_operation
        .unsigned
        .id_body
        .operation_body
        .as_slice()
        .to_vec();
    let mut publication: ChannelObjectPublication =
        hub_core::codec::decode_canonical_body(&unknown_object_body)
            .expect("decode the publication");
    publication.commitment.identity.kind =
        ChannelObjectKind::from_code(6).expect("object kind 6 is a live future code");
    unknown_object_body =
        postcard::to_allocvec(&publication).expect("encode the forged publication");
    // A canonical body leaves its empty extension region's zero byte off.
    if unknown_object_body.last() == Some(&0) {
        unknown_object_body.pop();
    }
    let seq = tip.unsigned.id_body.author_seq;
    let unknown = forged_lane_operation(
        member,
        (
            room_id,
            channel_id,
            membership(member, room_id, member.account_id()),
        ),
        (seq + 1, Some(tip.unsigned.operation_id)),
        RoomOperationKind::MESSAGE,
        unknown_body,
        1_150 + seq,
    );
    let unknown_id = unknown.unsigned.operation_id;
    let unknown_object = forged_lane_operation(
        member,
        (
            room_id,
            channel_id,
            membership(member, room_id, member.account_id()),
        ),
        (seq + 2, Some(unknown_id)),
        RoomOperationKind::MESSAGE,
        unknown_object_body,
        1_151 + seq,
    );
    let unknown_object_id = unknown_object.unsigned.operation_id;
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![unknown, unknown_object], Vec::new())
        .expect("the author imports its newer lane");
    assert_eq!(
        report.admitted,
        vec![unknown_id, unknown_object_id],
        "{report:?}"
    );
    assert!(report.pending.is_empty(), "{report:?}");

    let after = send(member, room_id, channel_id, "after", 1_210);
    let after_operation = authored(member, room_id, channel_id, after.create_operation_id);
    assert_eq!(
        after_operation.unsigned.id_body.author_seq,
        seq + 3,
        "the later known message follows the unknown kinds"
    );
    assert_eq!(
        after_operation.unsigned.id_body.previous_operation_id,
        Some(unknown_object_id),
        "the later known message chains after the unknown kinds"
    );
    assert_eq!(
        view_of(member, after).content,
        text("after"),
        "the author's later message folds"
    );

    import_lanes_of(member, owner, room_id, channel_id, member.account_id());
    assert_eq!(
        view_of(owner, before).content,
        text("before"),
        "the message before the unknown one still folds"
    );
    assert_eq!(
        view_of(owner, after).content,
        text("after"),
        "the reader's later message folds past the unknown one"
    );
    for unknown_id in [unknown_id, unknown_object_id] {
        assert!(
            index::stored_standing(owner.app.store(), unknown_id)
                .expect("read the unknown row")
                .is_some(),
            "the unknown kind is stored without effect"
        );
    }

    // Older direction: the unknown row is no message, so the page after the
    // newest message goes straight to the one before the unknown one.
    let newest = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 1,
            },
        )
        .expect("read the newest page");
    assert_eq!(
        newest
            .messages
            .iter()
            .map(|message| message.message_id)
            .collect::<Vec<_>>(),
        vec![after.message_id]
    );
    let older = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: newest.next_cursor,
                limit: 1,
            },
        )
        .expect("read older than the newest message");
    assert_eq!(
        older
            .messages
            .iter()
            .map(|message| message.message_id)
            .collect::<Vec<_>>(),
        vec![before.message_id]
    );
    assert_eq!(older.next_cursor, None);

    // Newer direction: an after-read from the message before the unknown one
    // returns the one after it, and a page around the older message says a
    // newer one exists.
    let after_cursor = ScopedMessageAfterCursor::new(
        ScopedMessageCursor::new(
            before_operation.unsigned.id_body.created_at_ms,
            before.create_operation_id,
        ),
        index::channel_change_counter(owner.app.store(), room_id, channel_id)
            .expect("read the channel's change counter"),
    );
    let newer = owner
        .app
        .scoped_rooms()
        .messages_after(owner.device(), room_id, channel_id, after_cursor, 10)
        .expect("read after the older message")
        .expect("the channel did not change under the cursor");
    assert_eq!(
        newer
            .messages
            .iter()
            .map(|message| message.message_id)
            .collect::<Vec<_>>(),
        vec![after.message_id]
    );
    let around = owner
        .app
        .scoped_rooms()
        .messages_around(
            owner.device(),
            room_id,
            channel_id,
            before.create_operation_id,
            1,
        )
        .expect("read around the older message")
        .expect("the older message is held");
    assert_eq!(
        around
            .page
            .messages
            .iter()
            .map(|message| message.message_id)
            .collect::<Vec<_>>(),
        vec![before.message_id]
    );
    assert!(
        around.has_newer,
        "a message newer than the page exists past the unknown one"
    );
}

/// A Space channel: an unknown publication or object kind in a writer lane
/// leaves the same author's later known messages and both paging directions
/// working.
#[test]
fn an_unknown_publication_or_object_kind_does_not_stall_a_space_lane_or_paging() {
    let owner = TestAccount::create("freeze-unknown-space-owner");
    let member = TestAccount::create("freeze-unknown-space-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    an_unknown_publication_or_object_kind_does_not_stall_the_lane_or_paging(
        &owner, &member, room_id, channel_id,
    );
}

/// A group uses the same scoped-room writer lane and content index, so the
/// same unknown publication or object kind must not stall it either.
#[test]
fn an_unknown_publication_or_object_kind_does_not_stall_a_group_lane_or_paging() {
    let owner = TestAccount::create("freeze-unknown-group-owner");
    let member = TestAccount::create("freeze-unknown-group-member");
    let (room_id, channel_id) = group_with_member(&owner, &member, 1_000);
    an_unknown_publication_or_object_kind_does_not_stall_the_lane_or_paging(
        &owner, &member, room_id, channel_id,
    );
}

/// A delete the account may not make is refused before its writer lane is
/// opened, from the channel's governance and the content index (ADR 0055
/// plan slice S46d): another member's message without
/// `delete_others_messages` at the tombstone's lane position, and a message
/// the index does not hold.
#[test]
fn a_refused_delete_opens_no_writer_lane() {
    let owner = TestAccount::create("s42c-fix-delete-owner");
    let member = TestAccount::create("s42c-fix-delete-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let message = send(&owner, room_id, channel_id, "not yours", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());

    let rooms = member.app.scoped_rooms();
    assert!(matches!(
        rooms.delete_message(
            member.device(),
            room_id,
            channel_id,
            message.create_operation_id,
            1_200,
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::MessageDeletePermissionDenied
        ))
    ));
    assert!(matches!(
        rooms.delete_message(
            member.device(),
            room_id,
            channel_id,
            RoomOperationId::from_bytes([7; 32]),
            1_210,
        ),
        Err(ScopedRoomError::MessageNotFound { .. })
    ));
    assert!(lanes_of(&member, room_id, channel_id, member.account_id()).is_empty());
}

/// A Space `owner` created with `member` and every one of `readers` in it, then one open
/// channel whose key reached them all, each holding the Space and channel authority scopes and
/// the owner's lane. Consumes `1_000 ..= 1_400`.
fn space_with_readers(
    owner: &TestAccount,
    member: &TestAccount,
    readers: &[&TestAccount],
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let everyone: Vec<&TestAccount> = [owner, member]
        .into_iter()
        .chain(readers.iter().copied())
        .collect();
    for (index, first) in everyone.iter().enumerate() {
        for second in &everyone[index + 1..] {
            register_each_other(first, second, room_id);
        }
    }
    join(owner, member, room_id, 1_010);
    for (index, reader) in readers.iter().enumerate() {
        join(owner, reader, room_id, 1_040 + 30 * index as u64);
    }
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_400)
        .expect("create channel");
    for holder in std::iter::once(member).chain(readers.iter().copied()) {
        import_scope(owner, holder, room_id, authoring::space_scope(room_id));
        import_scope(
            owner,
            holder,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        import_lanes_of(owner, holder, room_id, channel_id, owner.account_id());
    }
    (room_id, channel_id)
}

/// Forward rule (decision 2026-11-26: an old client never breaks on newer content): a lane of
/// [message, record of a publication kind this build does not know, message] reaches a 0.0.2
/// member in every arrival order, one operation at a time. The unknown record is admitted and
/// stored without effect, both messages show, and the content index, its rebuild and the joint
/// fold agree. A known kind whose body does not decode is still refused as malformed.
#[test]
fn a_lane_with_an_unknown_kind_between_two_messages_shows_both_in_every_order() {
    const ORDERS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let owner = TestAccount::create("fw-unknown-order-owner");
    let member = TestAccount::create("fw-unknown-order-member");
    let readers: Vec<TestAccount> = (0..ORDERS.len())
        .map(|index| TestAccount::create(&format!("fw-unknown-order-reader-{index}")))
        .collect();
    let reader_refs: Vec<&TestAccount> = readers.iter().collect();
    let (room_id, channel_id) = space_with_readers(&owner, &member, &reader_refs);
    let incarnation = membership(&member, room_id, member.account_id());

    let before = send(&member, room_id, channel_id, "before", 1_500);
    let before_operation = authored(&member, room_id, channel_id, before.create_operation_id);
    let mut unknown_body = before_operation
        .unsigned
        .id_body
        .operation_body
        .as_slice()
        .to_vec();
    // The publication's version byte, then its kind: a number no build defines.
    unknown_body[1] = 99;
    let unknown = forged_lane_operation(
        &member,
        (room_id, channel_id, incarnation),
        (
            before_operation.unsigned.id_body.author_seq + 1,
            Some(before.create_operation_id),
        ),
        RoomOperationKind::MESSAGE,
        unknown_body,
        1_550,
    );
    let unknown_id = unknown.unsigned.operation_id;
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![unknown.clone()], Vec::new())
        .expect("the author holds its newer record");
    assert_eq!(report.admitted, vec![unknown_id], "{report:?}");
    let after = send(&member, room_id, channel_id, "after", 1_600);
    let after_operation = authored(&member, room_id, channel_id, after.create_operation_id);
    assert_eq!(
        after_operation.unsigned.id_body.previous_operation_id,
        Some(unknown_id),
        "the later message chains after the unknown record"
    );
    let trio = [before_operation, unknown, after_operation];
    let trio_ids: Vec<RoomOperationId> = trio
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    // The lane's other operations (its `OPENED`) arrive first.
    let rest: Vec<SignedRoomScopedOperation> = lane_operations(&member, room_id, channel_id)
        .into_iter()
        .filter(|operation| {
            operation.unsigned.id_body.author_account_id == member.account_id()
                && !trio_ids.contains(&operation.unsigned.operation_id)
        })
        .collect();

    for (reader, order) in readers.iter().zip(ORDERS) {
        let mut arrivals = vec![rest.clone()];
        arrivals.extend(order.iter().map(|&index| vec![trio[index].clone()]));
        for operations in arrivals {
            let objects = operations
                .iter()
                .filter_map(|operation| object_of(&member, operation))
                .collect();
            let report = reader
                .app
                .scoped_rooms()
                .import_operations(room_id, operations, objects)
                .expect("the reader imports");
            assert!(report.rejected.is_empty(), "{order:?}: {report:?}");
        }
        assert_eq!(view_of(reader, before).content, text("before"), "{order:?}");
        assert_eq!(view_of(reader, after).content, text("after"), "{order:?}");
        let store = reader.app.store();
        assert!(
            index::stored_standing(store, unknown_id)
                .expect("read the unknown row")
                .is_some(),
            "{order:?}: the unknown record is stored"
        );
        assert!(
            index::fallout_empty(store, room_id).expect("read the fallout queue"),
            "{order:?}: fallout still queued"
        );
        assert_eq!(
            index::index_rows(store).expect("read the index"),
            index::rebuild(&reader.app, room_id).expect("rebuild the index"),
            "{order:?}: the index differs from its rebuild"
        );
        let fold = authoring::fetch_channel_content_state(&reader.app, room_id, channel_id)
            .expect("fold the channel's content");
        assert!(fold.is_admitted(unknown_id), "{order:?}");
        assert_eq!(fold.rejection_reason(unknown_id), None, "{order:?}");
        for message in [before, after] {
            assert!(
                fold.is_effective(message.create_operation_id),
                "{order:?}: the fold shows the message"
            );
        }
    }

    // A known publication kind whose body does not decode is malformed, not unknown.
    let tip = lane_operations(&owner, room_id, channel_id)
        .into_iter()
        .filter(|operation| operation.unsigned.id_body.author_account_id == owner.account_id())
        .max_by_key(|operation| operation.unsigned.id_body.author_seq)
        .expect("the owner's lane");
    let mut malformed_body = trio[0].unsigned.id_body.operation_body.as_slice().to_vec();
    malformed_body.truncate(malformed_body.len() / 2);
    let malformed = forged_lane_operation(
        &owner,
        (
            room_id,
            channel_id,
            membership(&owner, room_id, owner.account_id()),
        ),
        (
            tip.unsigned.id_body.author_seq + 1,
            Some(tip.unsigned.operation_id),
        ),
        RoomOperationKind::MESSAGE,
        malformed_body,
        1_700,
    );
    let malformed_id = malformed.unsigned.operation_id;
    let report = readers[0]
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![malformed], Vec::new())
        .expect("the reader judges it");
    assert!(
        report
            .rejected
            .iter()
            .any(|rejection| rejection.operation_id == malformed_id),
        "{report:?}"
    );
}

/// Forwarding: a forwarded message wears its label for every reader -- the author and a member
/// who admits it -- and keeps it through an edit, which never carries the label itself; a plain
/// message wears none.
#[test]
fn a_forwarded_message_keeps_its_label_for_every_reader_and_through_an_edit() {
    let owner = TestAccount::create("forward-label-owner");
    let member = TestAccount::create("forward-label-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let plain = send(&owner, room_id, channel_id, "typed here", 1_100);
    let scoped = owner.app.scoped_rooms();
    let sent = scoped
        .send_forwarded_text(owner.device(), room_id, channel_id, "seen elsewhere", 1_110)
        .expect("forward a message");
    let forwarded = Message {
        room_id,
        channel_id,
        message_id: sent.message_id,
        create_operation_id: sent.operation_id,
    };
    assert!(!view_of(&owner, plain).forwarded);
    assert!(view_of(&owner, forwarded).forwarded);
    assert_eq!(view_of(&owner, forwarded).content, text("seen elsewhere"));

    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    assert!(
        view_of(&member, forwarded).forwarded,
        "the member reads the label"
    );
    assert!(!view_of(&member, plain).forwarded);

    scoped
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            forwarded.create_operation_id,
            "seen elsewhere, edited",
            &[],
            1_120,
        )
        .expect("the author edits the forwarded message");
    let edited = view_of(&owner, forwarded);
    assert!(edited.edited);
    assert!(edited.forwarded, "an edit keeps the create's label");
    assert_eq!(edited.content, text("seen elsewhere, edited"));
}
