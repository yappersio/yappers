//! In-process tests for the fix to ADR 0055 plan slice S42c's wedged writer
//! lanes: every writer-lane operation -- authored here or admitted from a
//! peer -- is judged by its channel's whole content fold, so a reaction or a
//! moderator's tombstone naming another lane's create never leaves its own
//! lane pending; authoring, admission and reads share that fold's cache
//! entry; and one channel whose fold passes the reducer's operation ceiling
//! is contained to that channel. Accounts exchange operations with
//! [`super::ScopedRoomUseCases::import_operations`] and `admit_batch`, so
//! every admission step is explicit; no session or runtime runs, so every
//! test authors against small constants. The ceiling is lowered per test
//! (`ReducedStateCache::lower_operation_ceiling`) so that a few operations
//! reach it. `TestAccount` and the fixtures are trimmed copies of
//! `reactions_tests.rs`' and `session_tests.rs`' own, per `history_tests.rs`'
//! doc comment about copying rather than sharing helpers across sibling test
//! modules.

use std::sync::Arc;

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    governance::{DeviceAuthorizedPayload, GovernanceRefs},
    ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, RootVaultSession, VaultPassword, VaultRecordKind};
use hub_room::{ScopedRejectReason, ScopedSpaceError};
use hub_store::{LocalIdentity, RoomScopedAdmissionObject, RoomScopedMailboxIntake, VaultKey};
use hub_viewbase::{ExternalContactEvidenceCatalog, ManifestCatalog, validate_complete_governance};

use crate::{
    HubApp, InitialVaultProtector, UnlockedLocalDevice,
    pairing_authorization::load_current_governance,
};

use super::admission::{
    ScopedAdmissionPendingReason, ScopedAdmissionRejectReason, ScopedAdmissionReport,
};
use super::{
    ScopedImportReport, ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageView,
    ScopedProjectionError, ScopedReactionSummary, ScopedRoomError, authoring, reduced_state_cache,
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
        version: WireVersion::new(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id: IrohEndpointId::from_bytes([70; 32]),
        mailbox_inbox_id: reduction.mailbox_inbox_id.expect("account mailbox"),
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
        .rebuild_account(account_id, &[], &ExternalContactEvidenceCatalog::empty())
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
    let publication = decode_scoped_channel_publication(operation).expect("decode publication");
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
) -> ScopedImportReport {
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
/// whose key reached both, which `member` holds the authority scope of.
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
    import_scope(
        owner,
        member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    (room_id, channel_id)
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

/// How many operations `holder` folds for `scopes`, folded apart from its
/// own reduced-state cache, whose ceiling a test lowers.
fn fold_size(holder: &TestAccount, room_id: RoomId, scopes: &[RoomScopeIdBody]) -> usize {
    let unbounded = reduced_state_cache::ReducedStateCache::default();
    reduced_state_cache::reduce_scopes(&unbounded, holder.app.store(), room_id, scopes)
        .expect("fold the scopes")
        .operation_count()
}

/// The scopes of `channel_id`'s content fold as `holder` holds them.
fn content_scopes(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<RoomScopeIdBody> {
    let known = holder
        .app
        .store()
        .room_scoped_known_scopes(room_id)
        .expect("read the known scopes");
    authoring::channel_content_scopes(&known, room_id, channel_id)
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
    }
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
/// message it edits, folds the channel's content, so it is admitted at once
/// rather than chasing a reaction the member's lanes alone leave pending --
/// and a read of the channel afterwards is served from the fold admission
/// handed back.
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

    let cache = owner.app.scoped_room_runtime.reduced_states();
    let before = cache.counts();
    let state = authoring::fetch_channel_content_state(&owner.app, room_id, channel_id)
        .expect("fold the channel's content");
    let after = cache.counts();
    assert_eq!(after.hits, before.hits + 1, "served as a hit");
    assert_eq!(after.extensions, before.extensions);
    assert_eq!(after.full_folds, before.full_folds);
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

/// ADR 0055 plan slice S37d: the test above in its original order. The owner
/// learns the member's newer manifest -- a second device paired -- before it
/// ever sees the reaction the first device signed under the older one; the
/// reaction is judged by the historical signer check against the member's
/// manifest history, which its authority carries, and is admitted at once
/// rather than left waiting for a fetch that only ever returns the newest
/// manifest.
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

/// S28b's property holds for the send path, which now folds the channel's
/// content: after a first send, the next one reads what it gained and
/// extends, and folds nothing from scratch.
#[test]
fn a_send_after_warm_up_is_served_by_the_reduced_state_cache() {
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

    let cache = member.app.scoped_room_runtime.reduced_states();
    let before = cache.counts();
    member_rooms
        .send_text(member.device(), room_id, channel_id, "served", 1_220)
        .expect("the next send");
    let after = cache.counts();
    assert_eq!(after.full_folds, before.full_folds, "nothing folded anew");
    assert!(after.hits > before.hits, "{before:?} -> {after:?}");
}

/// A Space `owner` created with two open channels, `first_messages`
/// messages in the first and `second_messages` in the second. Consumes
/// `1_000 ..= 1_020` and `1_100` onwards.
fn two_channels(
    owner: &TestAccount,
    first_messages: u64,
    second_messages: u64,
) -> (RoomId, RoomChannelId, RoomChannelId) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let first = rooms
        .create_channel(owner.device(), room_id, "first", 1_010)
        .expect("create the first channel");
    let second = rooms
        .create_channel(owner.device(), room_id, "second", 1_020)
        .expect("create the second channel");
    for (channel_id, messages) in [(first, first_messages), (second, second_messages)] {
        for index in 0..messages {
            send(owner, room_id, channel_id, "history", 1_100 + 10 * index);
        }
    }
    (room_id, first, second)
}

/// Has `importer` hold `owner`'s Space scope and both channels' authority
/// scopes, but none of their lanes.
fn import_governance(
    owner: &TestAccount,
    importer: &TestAccount,
    room_id: RoomId,
    channels: [RoomChannelId; 2],
) {
    register_each_other(owner, importer, room_id);
    import_scope(owner, importer, room_id, authoring::space_scope(room_id));
    for channel_id in channels {
        import_scope(
            owner,
            importer,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
    }
}

/// One admission carrying two channels folds each on its own: with a ceiling
/// each channel's content fits under but the two together do not, all of it
/// is admitted.
#[test]
fn one_admission_of_two_channels_folds_each_channel_on_its_own() {
    let owner = TestAccount::create("s42c-fix-split-owner");
    let importer = TestAccount::create("s42c-fix-split-importer");
    let (room_id, first, second) = two_channels(&owner, 3, 3);
    import_governance(&owner, &importer, room_id, [first, second]);
    let first_content = content_scopes(&owner, room_id, first);
    let second_content = content_scopes(&owner, room_id, second);
    let ceiling =
        fold_size(&owner, room_id, &first_content).max(fold_size(&owner, room_id, &second_content));
    let mut together = first_content;
    together.extend(second_content);
    assert!(fold_size(&owner, room_id, &together) > ceiling);

    importer
        .app
        .scoped_room_runtime
        .reduced_states()
        .lower_operation_ceiling(ceiling);
    let mut operations = lane_operations(&owner, room_id, first);
    operations.extend(lane_operations(&owner, room_id, second));
    let expected = operations.len();
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, operations, Vec::new())
        .expect("admit both channels' lanes");
    assert_eq!(report.admitted.len(), expected, "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    assert!(report.rejected.is_empty(), "{report:?}");
}

//// Stages every operation of `owner`'s lanes of `channel_id` in
/// `importer`'s mailbox intake, as a Space mailbox delivers them.
fn stage_lanes(
    owner: &TestAccount,
    importer: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    let staged: Vec<RoomScopedMailboxIntake> = lane_operations(owner, room_id, channel_id)
        .into_iter()
        .map(|operation| RoomScopedMailboxIntake {
            object: object_of(owner, &operation),
            operation,
            expires_at_ms: u64::MAX,
        })
        .collect();
    importer
        .app
        .store()
        .stage_room_scoped_mailbox_intake(room_id, &staged)
        .expect("stage the lanes");
}

/// `importer`'s staged operations of `room_id`, by id.
fn staged_ids(importer: &TestAccount, room_id: RoomId) -> Vec<RoomOperationId> {
    importer
        .app
        .store()
        .room_scoped_mailbox_intake(room_id)
        .expect("read the intake")
        .into_iter()
        .map(|intake| intake.operation.unsigned.operation_id)
        .collect()
}

/// A channel whose fold has no room for all its candidates costs only its
/// own: those that fit are admitted in each device's chain order, and the
/// staged rest stays in the mailbox intake, pending on the ceiling -- never
/// chased, and never dropped from the intake -- while another channel's
/// candidates in the same call are admitted whole.
#[test]
fn a_channel_past_the_fold_ceiling_admits_what_fits_and_keeps_the_rest_staged() {
    let owner = TestAccount::create("s42c-fix-staged-owner");
    let importer = TestAccount::create("s42c-fix-staged-importer");
    let (room_id, first, second) = two_channels(&owner, 6, 1);
    import_governance(&owner, &importer, room_id, [first, second]);
    let ceiling = fold_size(&owner, room_id, &content_scopes(&owner, room_id, second));
    let first_governance = [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, first),
    ];
    let room = ceiling - fold_size(&importer, room_id, &first_governance);
    let mut first_lane = lane_operations(&owner, room_id, first);
    first_lane.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    assert!(
        room > 0 && room < first_lane.len(),
        "{room} of {}",
        first_lane.len()
    );
    importer
        .app
        .scoped_room_runtime
        .reduced_states()
        .lower_operation_ceiling(ceiling);

    // The first channel's lane arrives through the mailbox intake, the
    // second's in the call itself.
    stage_lanes(&owner, &importer, room_id, first);
    let second_lane = lane_operations(&owner, room_id, second);
    let mut expected: Vec<RoomOperationId> = first_lane[..room]
        .iter()
        .chain(&second_lane)
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    expected.sort_unstable();
    let mut left: Vec<RoomOperationId> = first_lane[room..]
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    left.sort_unstable();

    let rooms = importer.app.scoped_rooms();
    let report = rooms
        .admit_batch(room_id, second_lane, Vec::new())
        .expect("admission goes on past one channel's ceiling");
    let mut admitted = report.admitted.clone();
    admitted.sort_unstable();
    assert_eq!(admitted, expected, "{report:?}");
    assert!(report.rejected.is_empty(), "{report:?}");
    let mut waiting: Vec<RoomOperationId> = report
        .pending
        .iter()
        .map(|pending| pending.operation_id)
        .collect();
    waiting.sort_unstable();
    assert_eq!(waiting, left, "{report:?}");
    for pending in &report.pending {
        assert!(
            matches!(
                pending.reason,
                ScopedAdmissionPendingReason::FoldCeiling {
                    channel_id: Some(channel_id),
                } if channel_id == first
            ),
            "{report:?}"
        );
    }
    assert_eq!(staged_ids(&importer, room_id), left);

    let again = rooms
        .admit_batch(room_id, Vec::new(), Vec::new())
        .expect("admit the intake again");
    assert!(again.admitted.is_empty(), "{again:?}");
    assert!(again.rejected.is_empty(), "{again:?}");
    assert_eq!(again.pending.len(), left.len(), "{again:?}");
    assert_eq!(staged_ids(&importer, room_id), left);
}

/// What a fold has no room for is dropped when no mailbox staged it, and so
/// is every candidate waiting on it -- here a reaction to a message that did
/// not fit -- so nothing stays pending to be chased.
#[test]
fn a_candidate_waiting_on_one_past_the_ceiling_is_dropped_with_it() {
    let owner = TestAccount::create("s42c-fix-dependent-owner");
    let member = TestAccount::create("s42c-fix-dependent-member");
    let importer = TestAccount::create("s42c-fix-dependent-importer");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    let mut last = None;
    for index in 0..6 {
        last = Some(send(
            &owner,
            room_id,
            channel_id,
            "history",
            1_100 + 10 * index,
        ));
    }
    let last = last.expect("the owner sent messages");
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    react(&member, last, 1_200);

    for account in [&owner, &member] {
        importer.app.scoped_rooms().register_account_authority(
            account
                .app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("the account's authority"),
        );
    }
    import_scope(&owner, &importer, room_id, authoring::space_scope(room_id));
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &importer, room_id, channel);
    let governance = [authoring::space_scope(room_id), channel];
    let governance = fold_size(&importer, room_id, &governance);
    importer
        .app
        .scoped_room_runtime
        .reduced_states()
        .lower_operation_ceiling(governance + 5);

    // By chain position the owner's lane is opened and holds seven
    // operations, the member's two: the five that fit are the first three of
    // the owner's and both of the member's, whose reaction names the owner's
    // last message, which does not fit.
    let mut operations = lane_operations(&owner, room_id, channel_id);
    operations.extend(
        lanes_of(&member, room_id, channel_id, member.account_id())
            .into_iter()
            .flat_map(|lane| {
                authoring::fetch_scope_operations(member.app.store(), lane)
                    .expect("read the member's lane")
            }),
    );
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, operations, Vec::new())
        .expect("admit both lanes");
    assert_eq!(report.admitted.len(), 4, "{report:?}");
    assert_eq!(report.rejected.len(), 5, "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    for rejection in &report.rejected {
        assert!(
            matches!(
                rejection.reason,
                ScopedAdmissionRejectReason::FoldFailed {
                    channel_id: Some(dropped),
                    ..
                } if dropped == channel_id
            ),
            "{report:?}"
        );
    }
    assert_eq!(
        importer
            .app
            .scoped_rooms()
            .admit_batch(room_id, Vec::new(), Vec::new())
            .expect("admit nothing"),
        ScopedAdmissionReport::default(),
        "nothing was buffered to retry"
    );
}

// A channel whose content passes the ceiling leaves the channel list, and
/// its own reads fail, while the Space list and every other channel stay.
#[test]
fn a_channel_past_the_fold_ceiling_leaves_the_channel_list_alone() {
    let owner = TestAccount::create("s42c-fix-list-owner");
    let (room_id, first, second) = two_channels(&owner, 6, 1);
    let governance = [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, first),
        authoring::channel_scope(room_id, second),
    ];
    let ceiling = fold_size(&owner, room_id, &governance).max(fold_size(
        &owner,
        room_id,
        &content_scopes(&owner, room_id, second),
    ));
    assert!(fold_size(&owner, room_id, &content_scopes(&owner, room_id, first)) > ceiling);
    owner
        .app
        .scoped_room_runtime
        .reduced_states()
        .lower_operation_ceiling(ceiling);

    let rooms = owner.app.scoped_rooms();
    let listed: Vec<RoomChannelId> = rooms
        .channels(room_id)
        .expect("list the channels")
        .into_iter()
        .map(|channel| channel.channel_id)
        .collect();
    assert_eq!(listed, vec![second]);
    assert_eq!(rooms.list_spaces().expect("list the Spaces").len(), 1);
    let page = ScopedMessagePageRequest {
        before: None,
        limit: 10,
    };
    assert!(matches!(
        rooms.messages(owner.device(), room_id, first, page),
        Err(ScopedProjectionError::Room(ScopedRoomError::ScopedSpace(
            ScopedSpaceError::OperationLimit { .. }
        )))
    ));
}

/// A reaction is refused once the channel's content fold holds more than
/// four fifths of the ceiling, before anything is written, and taken again
/// below it.
#[test]
fn a_reaction_is_refused_near_the_fold_ceiling() {
    let owner = TestAccount::create("s42c-fix-full-owner");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");
    let message = send(&owner, room_id, channel_id, "popular", 1_020);
    let held = fold_size(
        &owner,
        room_id,
        &content_scopes(&owner, room_id, channel_id),
    );
    let written = lane_operations(&owner, room_id, channel_id).len();
    let cache = owner.app.scoped_room_runtime.reduced_states();

    cache.lower_operation_ceiling(held);
    assert!(matches!(
        rooms.set_reaction(
            owner.device(),
            room_id,
            channel_id,
            message.message_id,
            THUMBS_UP,
            true,
            1_100,
        ),
        Err(ScopedRoomError::ChannelHistoryFull { channel_id: full, .. }) if full == channel_id
    ));
    assert_eq!(lane_operations(&owner, room_id, channel_id).len(), written);

    cache.lower_operation_ceiling(held * 2);
    react(&owner, message, 1_110);
    assert_eq!(
        lane_operations(&owner, room_id, channel_id).len(),
        written + 1
    );
}

/// A read overlapping an admission of the same channel is served by the
/// reduction from before the batch: admission extends a copy of the cached
/// entry, which stays readable until the fold is settled.
#[test]
fn a_read_during_an_admission_is_served_by_the_reduction_before_it() {
    let owner = TestAccount::create("s42c-fix-overlap-owner");
    let member = TestAccount::create("s42c-fix-overlap-member");
    let (room_id, channel_id) = room_with_member(&owner, &member, 1_000);
    send(&owner, room_id, channel_id, "hello", 1_100);
    import_lanes_of(&owner, &member, room_id, channel_id, owner.account_id());
    send(&member, room_id, channel_id, "first", 1_200);
    import_lanes_of(&member, &owner, room_id, channel_id, member.account_id());
    let later = send(&member, room_id, channel_id, "later", 1_210);
    let candidate = authored(&member, room_id, channel_id, later.create_operation_id);

    let cache = owner.app.scoped_room_runtime.reduced_states();
    let before_batch = authoring::fetch_channel_content(&owner.app, room_id, channel_id)
        .expect("fold the channel's content");
    let scopes = content_scopes(&owner, room_id, channel_id);
    let fold = reduced_state_cache::fold_candidates(
        cache,
        owner.app.store(),
        room_id,
        &scopes,
        std::slice::from_ref(&candidate),
    )
    .expect("fold the candidate");
    assert!(fold.state().is_admitted(later.create_operation_id));

    let before = cache.counts();
    let overlapping = authoring::fetch_channel_content(&owner.app, room_id, channel_id)
        .expect("read while the admission is folded");
    let after = cache.counts();
    assert_eq!(after.hits, before.hits + 1, "served as a hit");
    assert_eq!(after.full_folds, before.full_folds, "nothing folded anew");
    assert!(Arc::ptr_eq(&overlapping, &before_batch));
    assert!(!overlapping.state().is_admitted(later.create_operation_id));
    fold.settle(cache, None);
}

/// Whether `result` is the refusal of a write past `channel_id`'s ceiling.
fn history_full<T>(result: Result<T, ScopedRoomError>, channel_id: RoomChannelId) -> bool {
    matches!(
        result,
        Err(ScopedRoomError::ChannelHistoryFull { channel_id: full, .. }) if full == channel_id
    )
}

/// A local write that would take the channel's content fold past the
/// ceiling is refused before anything is committed, so no device ever
/// writes the operation that would make the channel unreadable.
#[test]
fn a_local_write_past_the_fold_ceiling_is_refused() {
    let owner = TestAccount::create("s42c-fix-local-owner");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");
    let message = send(&owner, room_id, channel_id, "first", 1_020);
    let held = fold_size(
        &owner,
        room_id,
        &content_scopes(&owner, room_id, channel_id),
    );
    let written = lane_operations(&owner, room_id, channel_id).len();
    let cache = owner.app.scoped_room_runtime.reduced_states();

    cache.lower_operation_ceiling(held);
    let refused = rooms.send_text(owner.device(), room_id, channel_id, "one too many", 1_100);
    assert!(history_full(refused, channel_id));
    let refused = rooms.pin_message(
        owner.device(),
        room_id,
        channel_id,
        message.message_id,
        1_110,
    );
    assert!(history_full(refused, channel_id));
    assert_eq!(lane_operations(&owner, room_id, channel_id).len(), written);

    cache.lower_operation_ceiling(held + 1);
    send(&owner, room_id, channel_id, "the last one", 1_120);
    let refused = rooms.send_text(owner.device(), room_id, channel_id, "one too many", 1_130);
    assert!(history_full(refused, channel_id));
    assert_eq!(
        lane_operations(&owner, room_id, channel_id).len(),
        written + 1
    );
}

/// A delete the account may not make is refused against the channel's
/// content fold before its writer lane is opened.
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

/// One channel whose own authority fold passes the ceiling costs the Space
/// list and the channel list only that channel: each channel is folded
/// apart, never the whole room at once.
#[test]
fn one_channel_past_the_ceiling_leaves_only_itself_out_of_the_lists() {
    let owner = TestAccount::create("s42c-fix-lists-owner");
    let (room_id, first, second) = two_channels(&owner, 0, 0);
    let rooms = owner.app.scoped_rooms();
    for (topic, at_ms) in [("one", 1_200), ("two", 1_210), ("three", 1_220)] {
        rooms
            .update_channel(owner.device(), room_id, first, None, Some(topic), at_ms)
            .expect("set the first channel's topic");
    }
    let space = authoring::space_scope(room_id);
    let first_fold = [space, authoring::channel_scope(room_id, first)];
    let second_fold = [space, authoring::channel_scope(room_id, second)];
    let ceiling = fold_size(&owner, room_id, &second_fold);
    assert!(fold_size(&owner, room_id, &first_fold) > ceiling);
    owner
        .app
        .scoped_room_runtime
        .reduced_states()
        .lower_operation_ceiling(ceiling);

    let spaces = rooms.list_spaces().expect("list the Spaces");
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].channel_count, 1);
    let listed: Vec<RoomChannelId> = rooms
        .channels(room_id)
        .expect("list the channels")
        .into_iter()
        .map(|channel| channel.channel_id)
        .collect();
    assert_eq!(listed, vec![second]);
}
