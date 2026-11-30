//! Space flood #1 (red team 2026-11-24, finding 1): a member's edits and
//! objects cannot grow every other member's store without bound. Only a
//! message's create and current revision keep their objects, in every
//! arrival order; an object that is no message is dropped with nothing left
//! behind; each author's retained objects in a channel stay within a byte
//! budget; and edits are paced like creates.
//!
//! The fixture is copied from `member_moderation_tests.rs`, per the
//! convention of copying rather than sharing helpers across sibling test
//! modules. Every test authors against small constants.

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
    ids::{AccountId, ChannelObjectCommitmentDigest, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultPassword};
use hub_store::{LocalIdentity, RoomScopedAdmissionObject};

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageView, ScopedRoomError,
    ScopedSendPace, authoring, governance,
    index::{self, flood},
    pacing,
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

    fn send(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        at_ms: u64,
    ) -> RoomOperationId {
        self.app
            .scoped_rooms()
            .send_text(self.device(), room_id, channel_id, text, at_ms)
            .expect("send a message")
            .operation_id
    }

    fn edit(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create: RoomOperationId,
        text: &str,
        at_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.app
            .scoped_rooms()
            .edit_text(self.device(), room_id, channel_id, create, text, &[], at_ms)
            .map(|sent| sent.operation_id)
    }

    /// Every message this account shows in `channel_id`, oldest first,
    /// with the decrypt worker run first.
    fn page(&self, room_id: RoomId, channel_id: RoomChannelId) -> Vec<ScopedMessageView> {
        super::test_support::finish_deferred_index(&self.app, room_id);
        let read = || {
            self.app
                .scoped_rooms()
                .messages(
                    self.device(),
                    room_id,
                    channel_id,
                    ScopedMessagePageRequest {
                        before: None,
                        limit: 50,
                    },
                )
                .expect("read the channel's messages")
                .messages
        };
        for _ in 0..16 {
            let _ = read();
        }
        let mut page = read();
        page.reverse();
        page
    }

    fn text_of(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create: RoomOperationId,
    ) -> String {
        let view = self
            .page(room_id, channel_id)
            .into_iter()
            .find(|view| view.create_operation_id == create)
            .expect("the message shows");
        match view.content {
            ScopedMessageContent::Available { text, .. } => text.unwrap_or_default(),
            other => panic!("the message shows no text: {other:?}"),
        }
    }
}

fn object_of(operation: &SignedRoomScopedOperation) -> Option<ChannelObjectCommitmentDigest> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return None;
    }
    let publication = decode_scoped_channel_publication(operation).ok()?;
    derive_channel_object_commitment_digest(&publication.commitment).ok()
}

fn objects_of(
    from: &TestAccount,
    operations: &[SignedRoomScopedOperation],
) -> Vec<RoomScopedAdmissionObject> {
    operations
        .iter()
        .filter_map(object_of)
        .filter_map(|digest| {
            from.app
                .store()
                .room_scoped_object(digest)
                .expect("read channel object")
        })
        .collect()
}

/// How many of the objects `operations` name `account` holds.
fn held(account: &TestAccount, operations: &[SignedRoomScopedOperation]) -> usize {
    operations
        .iter()
        .filter_map(object_of)
        .filter(|digest| {
            account
                .app
                .store()
                .room_scoped_object_exists(*digest)
                .expect("read channel object")
        })
        .count()
}

fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let objects = objects_of(from, &operations);
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

fn lane_of(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject: AccountId,
) -> RoomScopeIdBody {
    let membership = governance::state(&account.app, room_id)
        .expect("read the Space's governance")
        .channel_lane_basis(channel_id, subject)
        .expect("the subject reads the channel");
    authoring::writer_scope(room_id, channel_id, subject, membership)
}

/// The operations of `scope` `account` holds, in chain order.
fn lane_operations(
    account: &TestAccount,
    scope: RoomScopeIdBody,
) -> Vec<SignedRoomScopedOperation> {
    let mut operations =
        authoring::fetch_scope_operations(account.app.store(), scope).expect("read the lane");
    operations.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    operations
}

fn sync_governance(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
    super::test_support::finish_deferred_index(&to.app, room_id);
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
}

fn room_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app
                        .scoped_rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
    }
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .expect("create channel");
    let mut step_ms = base_ms + 20;
    for member in members {
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(owner.device(), room_id, member.account_id(), step_ms)
            .expect("invite member");
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        let request = member
            .app
            .scoped_rooms()
            .request_join(member.device(), &ticket, step_ms + 10)
            .expect("build join request");
        let acceptance = member
            .app
            .scoped_rooms()
            .accept_join(member.device(), &ticket, request, step_ms + 20)
            .expect("member accepts the invite");
        owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                owner.device(),
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: acceptance.unsigned.operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 30,
            )
            .expect("grant channel access");
        step_ms += 40;
    }
    let owner_lane = lane_of(owner, room_id, channel_id, owner.account_id());
    for member in members {
        sync_governance(owner, member, room_id, channel_id);
        import_scope(owner, member, room_id, owner_lane);
    }
    (room_id, channel_id)
}

const EDITS: u64 = 256;
const EDIT_TEXT_BYTES: usize = 8 * 1_024;

/// A text of about `bytes` bytes carrying `index`, in four-byte characters
/// so it stays within the character limit an honest client keeps.
fn text(index: u64, bytes: usize) -> String {
    let head = format!("edit {index} ");
    let mut text = head.clone();
    text.push_str(&"\u{1D54F}".repeat(bytes.saturating_sub(head.len()) / 4));
    text
}

/// A flood of 256 large edits of one message keeps two objects on every
/// device -- the create's and the current revision's -- whatever order the
/// edits arrive in, and the message shows the last edit.
#[test]
fn an_edit_flood_keeps_only_the_create_and_the_current_revision() {
    let owner = TestAccount::create("flood-edit-owner");
    let member = TestAccount::create("flood-edit-member");
    let reader = TestAccount::create("flood-edit-reader");
    let (room_id, channel_id) = room_with_members(&owner, &[&member, &reader], 1_000);
    let create = member.send(room_id, channel_id, "original", 10_000);
    // Two seconds apart: within the rate limit, as a flood that paces itself.
    for index in 1..=EDITS {
        member
            .edit(
                room_id,
                channel_id,
                create,
                &text(index, EDIT_TEXT_BYTES),
                10_000 + index * 2_000,
            )
            .expect("edit the message");
    }
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    let operations = lane_operations(&member, lane);
    let last = text(EDITS, EDIT_TEXT_BYTES);
    assert_eq!(held(&member, &operations), 2, "the author's own device");
    assert_eq!(member.text_of(room_id, channel_id, create), last);

    // In order.
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(held(&owner, &operations), 2, "in order");
    assert_eq!(owner.text_of(room_id, channel_id, create), last);

    // Newest first, one operation at a time, then the whole lane again.
    for operation in operations.iter().rev() {
        let objects = objects_of(&member, std::slice::from_ref(operation));
        reader
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation.clone()], objects)
            .expect("import one operation");
    }
    import_scope(&member, &reader, room_id, lane);
    assert_eq!(held(&reader, &operations), 2, "newest first");
    assert_eq!(reader.text_of(room_id, channel_id, create), last);
}

/// An honest long edit history -- edits minutes apart through the honest
/// editor -- keeps every edit taking effect, and only the current one's
/// object besides the create's.
#[test]
fn an_honest_long_edit_history_works() {
    let owner = TestAccount::create("flood-honest-owner");
    let member = TestAccount::create("flood-honest-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let create = member.send(room_id, channel_id, "draft", 10_000);
    for index in 1..=40 {
        member
            .edit(
                room_id,
                channel_id,
                create,
                &format!("draft {index}"),
                10_000 + index * 60_000,
            )
            .expect("an honest edit is never paced");
    }
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(owner.text_of(room_id, channel_id, create), "draft 40");
    assert_eq!(held(&owner, &lane_operations(&member, lane)), 2);
}

/// The per-author rate rule paces edits: the honest editor refuses the
/// sixth edit in five seconds, and an edit a modified client sends past it
/// has no effect anywhere -- the message shows as if it were not there.
#[test]
fn edits_are_paced_like_creates() {
    let owner = TestAccount::create("flood-pace-owner");
    let member = TestAccount::create("flood-pace-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let create = member.send(room_id, channel_id, "original", 10_000);
    for index in 1..=5 {
        member
            .edit(
                room_id,
                channel_id,
                create,
                &format!("edit {index}"),
                20_000 + index * 100,
            )
            .expect("five edits in the window");
    }
    assert!(matches!(
        member.edit(room_id, channel_id, create, "edit 6", 20_600),
        Err(ScopedRoomError::SendPaced {
            pace: ScopedSendPace::TooFast,
            ..
        })
    ));
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member
        .edit(room_id, channel_id, create, "edit 6", 20_600)
        .expect("a modified client sends anyway");
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    for account in [&owner, &member] {
        assert_eq!(account.text_of(room_id, channel_id, create), "original");
    }
    // Past the window the next edit takes effect again.
    member
        .edit(room_id, channel_id, create, "edit 7", 40_000)
        .expect("an edit past the window");
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(owner.text_of(room_id, channel_id, create), "edit 7");
}

/// `author`'s message in `channel_id` whose object is `raw_plaintext`, a
/// body no honest client writes, signed as the next operation of its lane.
fn message_with_raw_plaintext(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    raw_plaintext: &[u8],
    now_ms: u64,
) -> (SignedRoomScopedOperation, RoomScopedAdmissionObject) {
    message_after(author, room_id, channel_id, raw_plaintext, None, now_ms)
}

/// [`message_with_raw_plaintext`], or, with `reuse`, a further create
/// signed right after the operation `reuse` names that names the very
/// object it carries -- what only a modified client signs.
fn message_after(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    raw_plaintext: &[u8],
    reuse: Option<(&SignedRoomScopedOperation, &RoomScopedAdmissionObject)>,
    now_ms: u64,
) -> (SignedRoomScopedOperation, RoomScopedAdmissionObject) {
    let local_authority = author
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let account_id = local_authority.account_id();
    let manifest_id = local_authority.current_manifest().manifest_id;
    let lane = governance::state(&author.app, room_id)
        .unwrap()
        .channel_lane_basis(channel_id, account_id)
        .unwrap();
    let epoch_id = author
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .unwrap()
        .expect("channel has an admitted epoch");
    let epoch_key = author
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, channel_id, author.device(), epoch_id)
        .unwrap()
        .expect("the author holds the epoch key");
    let writer = authoring::writer_scope(room_id, channel_id, account_id, lane);
    let (author_seq, previous, causal_parents) = match reuse {
        Some((step, _)) => (
            step.unsigned.id_body.author_seq + 1,
            Some(step.unsigned.operation_id),
            step.unsigned.id_body.causal_parents.clone(),
        ),
        None => {
            let (author_seq, previous) = authoring::next_author_step(
                author.app.store(),
                writer,
                account_id,
                author.device().device_id(),
                author.device().generation(),
            )
            .unwrap();
            let causal_parents =
                authoring::causal_parents_excluding(author.app.store(), writer, previous).unwrap();
            (author_seq, previous, causal_parents)
        }
    };
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: account_id,
        author_device_id: author.device().device_id(),
        author_device_generation: author.device().generation(),
        object_nonce: [31; 32],
        message: Some(RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            author_account_id: account_id,
            nonce: [32; 32],
        }),
    };
    let object = match reuse {
        Some((_, object)) => object.clone(),
        None => {
            let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
                &epoch_key,
                &identity,
                raw_plaintext,
                &mut OsEntropy,
            )
            .expect("encrypt the raw plaintext");
            RoomScopedAdmissionObject {
                commitment: encrypted.commitment,
                ciphertext: encrypted.ciphertext,
            }
        }
    };
    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_CREATED,
        commitment: object.commitment.clone(),
        original_create_operation_id: None,
        epoch_id,
    };
    let authority = authoring::writer_authority(room_id, channel_id, lane).unwrap();
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: account_id,
        author_device_id: author.device().device_id(),
        author_device_generation: author.device().generation(),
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
    let signed = author
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .unwrap();
    (signed, object)
}

/// An object whose plaintext is no message body -- garbage the size of the
/// object bound -- is dropped by the receiver once its worker opens it, with
/// no object left behind, shows as malformed, and is not stored again when
/// it comes once more.
#[test]
fn a_malformed_object_is_dropped_with_nothing_left() {
    let owner = TestAccount::create("flood-bad-owner");
    let member = TestAccount::create("flood-bad-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "hello", 10_000);
    let garbage = vec![0xAB; hub_core::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES - 64];
    let (signed, object) =
        message_with_raw_plaintext(&member, room_id, channel_id, &garbage, 20_000);
    let digest = object_of(&signed).expect("a publication");
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![signed.clone()], vec![object.clone()])
        .expect("the receiver admits the signed message");
    let page = owner.page(room_id, channel_id);
    let shown = page
        .iter()
        .find(|view| view.create_operation_id == signed.unsigned.operation_id)
        .expect("the message lists");
    assert_eq!(shown.content, ScopedMessageContent::Malformed);
    assert!(
        !owner.app.store().room_scoped_object_exists(digest).unwrap(),
        "no object is left behind"
    );
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![signed], vec![object])
        .expect("the message comes again");
    assert!(!owner.app.store().room_scoped_object_exists(digest).unwrap());
}

/// Each author's retained objects in a channel stay within the byte
/// budget: past it a receiver keeps the publication without its object,
/// and a reclaim frees room again.
#[test]
fn an_author_past_the_byte_budget_stores_no_more_objects() {
    let owner = TestAccount::create("flood-budget-owner");
    let member = TestAccount::create("flood-budget-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let big = 12 * 1_024;
    let creates: Vec<RoomOperationId> = (0..5)
        .map(|index| {
            member.send(
                room_id,
                channel_id,
                &text(index, big),
                10_000 + index * 60_000,
            )
        })
        .collect();
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    let operations = lane_operations(&member, lane);
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(Some(40 * 1_024)));
    import_scope(&member, &owner, room_id, lane);
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(None));
    let stored = held(&owner, &operations);
    assert!((1..5).contains(&stored), "{stored} of 5 objects stored");
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let charged = index::IndexBatch::new(&owner.app, room_id)
        .budget(topic, member.account_id())
        .unwrap();
    assert!(charged <= 40 * 1_024, "{charged} bytes charged");
    let pending = owner
        .page(room_id, channel_id)
        .into_iter()
        .filter(|view| creates.contains(&view.create_operation_id))
        .filter(|view| view.content == ScopedMessageContent::ContentPending)
        .count();
    assert_eq!(pending, 5 - stored);
}

/// Red team finding 8: a received body whose text is past the character
/// limit -- 4,500 characters, within the byte bound -- is malformed and
/// reclaimed when the worker derives it, as an invalid object is.
#[test]
fn a_text_past_the_character_limit_is_malformed_and_reclaimed() {
    let owner = TestAccount::create("flood-chars-owner");
    let member = TestAccount::create("flood-chars-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "hello", 10_000);
    let body = hub_core::channel_message_payload::ChannelMessageBody {
        payload: hub_core::channel_message_payload::ChannelMessagePayload {
            version: WireVersion::new(),
            text: Some(hub_core::bounded::BoundedString::new("y".repeat(4_500)).unwrap()),
            attachments: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        },
        reply_to: None,
    };
    let (signed, object) = message_with_raw_plaintext(
        &member,
        room_id,
        channel_id,
        &body.encode().expect("a body within the byte bound"),
        20_000,
    );
    let digest = object_of(&signed).expect("a publication");
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![signed.clone()], vec![object])
        .expect("the receiver admits the signed message");
    let shown = owner
        .page(room_id, channel_id)
        .into_iter()
        .find(|view| view.create_operation_id == signed.unsigned.operation_id)
        .expect("the message lists");
    assert_eq!(shown.content, ScopedMessageContent::Malformed);
    assert!(!owner.app.store().room_scoped_object_exists(digest).unwrap());
}

/// The Space budget stops a flood spread over channels that each stay
/// within the channel budget, one counter read and written per object.
#[test]
fn the_space_budget_bounds_an_author_across_channels() {
    let owner = TestAccount::create("flood-space-owner");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    let author = AccountId::from_bytes([0x5c; 32]);
    let mut batch = index::IndexBatch::new(&owner.app, room_id);
    let charge = |channel: u8| flood::ObjectCharge {
        topic: hub_core::ids::RoomScopeId::from_bytes([channel; 32]),
        account: author,
        bytes: 30 * 1_024,
    };
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(Some(40 * 1_024)));
    // A channel budget of 40 KiB and a Space budget of 80 KiB: one object a
    // channel, until the Space's is spent.
    let stored: Vec<bool> = (1..=4)
        .map(|channel| batch.charge_object(charge(channel)).unwrap())
        .collect();
    let second_in_one_channel = batch.charge_object(charge(1)).unwrap();
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(None));
    assert_eq!(stored, [true, true, false, false]);
    assert!(!second_in_one_channel);
    assert_eq!(batch.space_budget(author).unwrap(), 60 * 1_024);
    batch.credit_object(charge(1)).unwrap();
    assert_eq!(batch.space_budget(author).unwrap(), 30 * 1_024);
    assert_eq!(batch.budget(charge(1).topic, author).unwrap(), 0);
}

/// A purge's background deletion credits both budgets for each object it
/// deletes, and an index rebuild charges them again from the objects held.
#[test]
fn a_purge_credits_and_a_rebuild_recounts_the_budgets() {
    let owner = TestAccount::create("flood-credit-owner");
    let member = TestAccount::create("flood-credit-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    for index in 0..3 {
        member.send(
            room_id,
            channel_id,
            &text(index, 2_048),
            10_000 + index * 60_000,
        );
    }
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let budgets = |account: &TestAccount| {
        let batch = index::IndexBatch::new(&account.app, room_id);
        (
            batch.budget(topic, member.account_id()).unwrap(),
            batch.space_budget(member.account_id()).unwrap(),
        )
    };
    let charged = budgets(&owner);
    assert!(
        charged.0 > 3 * 2_000 && charged.0 == charged.1,
        "{charged:?}"
    );

    // A rebuild recounts the same bytes from the objects held.
    super::test_support::finish_deferred_index(&owner.app, room_id);
    index::force_stale_for_test(owner.app.store(), room_id).unwrap();
    let lock = owner.app.scoped_rooms().room_owner(room_id).unwrap();
    for _ in 0..8_192 {
        let held = lock.lock().unwrap();
        let done = index::reconcile_index_upgrade_chunk(&owner.app, room_id).unwrap();
        drop(held);
        if done {
            break;
        }
    }
    assert_eq!(budgets(&owner), charged);

    owner
        .app
        .scoped_rooms()
        .purge_member_messages(
            owner.device(),
            room_id,
            member.account_id(),
            super::ScopedPurgeWindow::All,
            500_000,
        )
        .expect("purge the member");
    for _ in 0..4 {
        super::purge::continue_moderation_deletion(&owner.app, room_id);
    }
    assert_eq!(budgets(&owner), (0, 0));
    assert_eq!(held(&owner, &lane_operations(&member, lane)), 0);
}

/// A reclaimed edit that is its message's current revision again joins the
/// objectless list, so sync fetches its object again on its own.
#[test]
fn a_released_edit_joins_the_objectless_list() {
    let owner = TestAccount::create("flood-release-owner");
    let member = TestAccount::create("flood-release-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let create = member.send(room_id, channel_id, "original", 10_000);
    let first = member
        .edit(room_id, channel_id, create, "first", 20_000)
        .unwrap();
    let second = member
        .edit(room_id, channel_id, create, "second", 30_000)
        .unwrap();
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    let operations = lane_operations(&member, lane);
    let first_op = operations
        .iter()
        .find(|operation| operation.unsigned.operation_id == first)
        .unwrap();
    let digest = object_of(first_op).unwrap();
    assert!(!owner.app.store().room_scoped_object_exists(digest).unwrap());
    // The second edit gives way to the first, as when it loses its effect.
    let mut batch = index::IndexBatch::new(&owner.app, room_id);
    batch
        .settle_winner_for_test(Some((30_000, second)), Some((20_000, first)))
        .unwrap();
    owner
        .app
        .store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    assert!(
        owner
            .app
            .store()
            .room_scoped_index_get(
                hub_store::RoomScopedIndexTable::ObjectReclaims,
                &hub_store::object_reclaims_key(digest)
            )
            .unwrap()
            .is_none()
    );
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let wanted = super::objects::objectless_from(owner.app.store(), room_id, topic, 0, 16).unwrap();
    assert!(
        wanted.iter().any(|row| row.tip.operation_id == first),
        "{wanted:?}"
    );
}

/// A queued recount (permission reconciliation) must reclaim every superseded
/// edit's object and budget, not just write the new winner.
#[test]
fn a_queued_recount_reclaims_superseded_objects_and_budgets() {
    let owner = TestAccount::create("flood-queued-owner");
    let member = TestAccount::create("flood-queued-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let create = member.send(room_id, channel_id, "original", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    let create_operation = authoring::find_scope_operation(member.app.store(), lane, create)
        .unwrap()
        .expect("the create is stored");
    let publication = decode_scoped_channel_publication(&create_operation).unwrap();
    let message = publication.commitment.identity.message.unwrap();
    let mut edits = Vec::new();
    let mut objects = Vec::new();
    for (index, nonce) in [81_u8, 82, 83].into_iter().enumerate() {
        let (object, epoch) = revision_object(
            &member,
            room_id,
            channel_id,
            message,
            [nonce; 32],
            &revision_plaintext(&format!("edit {index}")),
        );
        let previous = edits.last().unwrap_or(&create_operation);
        let operation = message_publication_after(
            &member,
            room_id,
            channel_id,
            Some(previous),
            ChannelPublicationKind::MESSAGE_EDITED,
            Some(create),
            &object,
            epoch,
            20_000 + index as u64 * 10_000,
        );
        edits.push(operation);
        objects.push(object);
    }
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let budgets = |account: &TestAccount| {
        index::IndexBatch::new(&account.app, room_id)
            .budget(topic, member.account_id())
            .unwrap()
    };
    import_scope(&member, &owner, room_id, lane);
    for (operation, object) in edits.iter().cloned().zip(objects.iter().cloned()) {
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation], vec![object])
            .expect("the receiver admits the edit");
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    let winner_budget = budgets(&owner);
    let digests: Vec<_> = edits
        .iter()
        .map(|operation| object_of(operation).expect("an edit object"))
        .collect();
    // Simulate the reconciliation the queued task sees: every edit object is
    // still held, though only the last edit wins.
    let mut batch = index::IndexBatch::new(&owner.app, room_id);
    batch
        .release_object(edits[0].unsigned.operation_id)
        .unwrap();
    batch
        .release_object(edits[1].unsigned.operation_id)
        .unwrap();
    owner
        .app
        .store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            vec![edits[0].clone(), edits[1].clone()],
            vec![objects[0].clone(), objects[1].clone()],
        )
        .expect("the receiver holds the superseded objects");
    assert!(report.rejected.is_empty(), "{report:?}");
    for digest in &digests[..2] {
        assert!(
            owner
                .app
                .store()
                .room_scoped_object_exists(*digest)
                .unwrap()
        );
    }
    let restored_budget = budgets(&owner);
    assert!(restored_budget > winner_budget);

    let mut batch = index::IndexBatch::new(&owner.app, room_id);
    batch.recount_aggregate_for_test(create).unwrap();
    owner
        .app
        .store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    for digest in &digests[..2] {
        assert!(
            !owner
                .app
                .store()
                .room_scoped_object_exists(*digest)
                .unwrap(),
            "a superseded edit's object is reclaimed by the queued recount"
        );
    }
    assert_eq!(budgets(&owner), winner_budget);
}

/// An object two of an author's publications name is stored and charged
/// once: a batch carrying both neither charges it twice nor, past the budget,
/// charges it while storing nothing.
#[test]
fn an_object_two_publications_name_is_charged_once() {
    let owner = TestAccount::create("flood-twice-owner");
    let member = TestAccount::create("flood-twice-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "hello", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    let body = hub_core::channel_message_payload::ChannelMessageBody {
        payload: hub_core::channel_message_payload::ChannelMessagePayload {
            version: WireVersion::new(),
            text: Some(hub_core::bounded::BoundedString::new("twice".to_owned()).unwrap()),
            attachments: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        },
        reply_to: None,
    }
    .encode()
    .unwrap();
    let (first, object) = message_with_raw_plaintext(&member, room_id, channel_id, &body, 20_000);
    let (second, _) = message_after(
        &member,
        room_id,
        channel_id,
        &body,
        Some((&first, &object)),
        20_100,
    );
    let digest = object_of(&first).unwrap();
    assert_eq!(object_of(&second), Some(digest));
    let bytes = object.ciphertext.len() as u64;
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    // The budget leaves room for exactly this object beside the earlier message.
    let before = index::IndexBatch::new(&owner.app, room_id)
        .budget(topic, member.account_id())
        .unwrap();
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(Some(before + bytes)));
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![first, second], vec![object])
        .expect("the receiver admits both");
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(None));
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(owner.app.store().room_scoped_object_exists(digest).unwrap());
    let batch = index::IndexBatch::new(&owner.app, room_id);
    assert_eq!(
        batch.budget(topic, member.account_id()).unwrap(),
        before + bytes
    );
}

/// No caps on self actions: the local account's own objects arriving from a
/// sibling device are stored past any budget and charged to none.
#[test]
fn admission_charges_none_of_the_local_accounts_own_objects() {
    let owner = TestAccount::create("flood-sibling-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    for index in 0..5 {
        owner.send(
            room_id,
            channel_id,
            &text(index, 12 * 1_024),
            10_000 + index * 60_000,
        );
    }
    let lane = lane_of(&owner, room_id, channel_id, owner.account_id());
    let operations = lane_operations(&owner, lane);
    let objects = objects_of(&owner, &operations);
    assert_eq!(objects.len(), 5);
    // As a new sibling device holds the operations but not yet their objects.
    let digests: Vec<_> = operations.iter().filter_map(object_of).collect();
    owner
        .app
        .store()
        .delete_room_scoped_objects(&digests)
        .unwrap();
    assert_eq!(held(&owner, &operations), 0);
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(Some(16 * 1_024)));
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, operations.clone(), objects);
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(None));
    assert!(report.expect("admit the objects").rejected.is_empty());
    assert_eq!(held(&owner, &operations), 5);
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let batch = index::IndexBatch::new(&owner.app, room_id);
    assert_eq!(batch.budget(topic, owner.account_id()).unwrap(), 0);
    assert_eq!(batch.space_budget(owner.account_id()).unwrap(), 0);
}

/// A fresh `MESSAGE_REVISION` object for `author` carrying `plaintext` under
/// `message`, encrypted with the channel's current epoch key.
fn revision_object(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    message: RoomScopedMessageIdBody,
    object_nonce: [u8; 32],
    plaintext: &[u8],
) -> (RoomScopedAdmissionObject, hub_core::ids::ChannelKeyEpochId) {
    let account_id = author.account_id();
    let lane = governance::state(&author.app, room_id)
        .unwrap()
        .channel_lane_basis(channel_id, account_id)
        .unwrap();
    let writer = authoring::writer_scope(room_id, channel_id, account_id, lane);
    let epoch_id = author
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .unwrap()
        .expect("channel has an admitted epoch");
    let epoch_key = author
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, channel_id, author.device(), epoch_id)
        .unwrap()
        .expect("the author holds the epoch key");
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id: account_id,
        author_device_id: author.device().device_id(),
        author_device_generation: author.device().generation(),
        object_nonce,
        message: Some(message),
    };
    let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
        &epoch_key,
        &identity,
        plaintext,
        &mut OsEntropy,
    )
    .expect("encrypt the revision");
    (
        RoomScopedAdmissionObject {
            commitment: encrypted.commitment,
            ciphertext: encrypted.ciphertext,
        },
        epoch_id,
    )
}

/// `author`'s `MESSAGE` operation right after `previous`, publishing `object`
/// as `kind` -- a create when `create` is `None`, an edit of `create`
/// otherwise. What only a modified client signs when `object` belongs to
/// another publication.
#[allow(clippy::too_many_arguments)]
fn message_publication_after(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    previous: Option<&SignedRoomScopedOperation>,
    kind: ChannelPublicationKind,
    create: Option<RoomOperationId>,
    object: &RoomScopedAdmissionObject,
    epoch_id: hub_core::ids::ChannelKeyEpochId,
    created_at_ms: u64,
) -> SignedRoomScopedOperation {
    let local_authority = author
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let account_id = local_authority.account_id();
    let manifest_id = local_authority.current_manifest().manifest_id;
    let lane = governance::state(&author.app, room_id)
        .unwrap()
        .channel_lane_basis(channel_id, account_id)
        .unwrap();
    let writer = authoring::writer_scope(room_id, channel_id, account_id, lane);
    let (author_seq, previous_operation_id, causal_parents) = match previous {
        Some(previous) => (
            previous.unsigned.id_body.author_seq + 1,
            Some(previous.unsigned.operation_id),
            previous.unsigned.id_body.causal_parents.clone(),
        ),
        None => {
            let (author_seq, previous) = authoring::next_author_step(
                author.app.store(),
                writer,
                account_id,
                author.device().device_id(),
                author.device().generation(),
            )
            .unwrap();
            let causal_parents =
                authoring::causal_parents_excluding(author.app.store(), writer, previous).unwrap();
            (author_seq, previous, causal_parents)
        }
    };
    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind,
        commitment: object.commitment.clone(),
        original_create_operation_id: create,
        epoch_id,
    };
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: account_id,
        author_device_id: author.device().device_id(),
        author_device_generation: author.device().generation(),
        author_manifest_id: manifest_id,
        author_seq,
        previous_operation_id,
        causal_parents,
        authority: authoring::writer_authority(room_id, channel_id, lane).unwrap(),
        created_at_ms,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(encode_canonical_body(&publication).unwrap()).unwrap(),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).unwrap();
    author
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .unwrap()
}

fn create_publication_of(
    account: &TestAccount,
    lane: RoomScopeIdBody,
    create: RoomOperationId,
) -> ChannelObjectPublication {
    let operation = authoring::find_scope_operation(account.app.store(), lane, create)
        .unwrap()
        .expect("the create is stored");
    decode_scoped_channel_publication(&operation).expect("a valid create")
}

fn revision_plaintext(text: &str) -> Vec<u8> {
    hub_core::channel_message_payload::ChannelMessageBody {
        payload: hub_core::channel_message_payload::ChannelMessagePayload {
            version: WireVersion::new(),
            text: Some(hub_core::bounded::BoundedString::new(text.to_owned()).unwrap()),
            attachments: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        },
        reply_to: None,
    }
    .encode()
    .unwrap()
}

/// An edit that names its own create's exact object commitment decodes, but
/// `validate_channel_message_edit_context` refuses to join it (its content id
/// equals the create's), so it never becomes the winning revision and never
/// reclaims the create's object.
#[test]
fn an_edit_reusing_its_own_creates_object_keeps_the_create_object() {
    let owner = TestAccount::create("reclaim-own-owner");
    let member = TestAccount::create("reclaim-own-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let create = member.send(room_id, channel_id, "original", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    let create_operation = authoring::find_scope_operation(member.app.store(), lane, create)
        .unwrap()
        .expect("the create is stored");
    let publication = decode_scoped_channel_publication(&create_operation).unwrap();
    let digest = derive_channel_object_commitment_digest(&publication.commitment).unwrap();
    let object = member
        .app
        .store()
        .room_scoped_object(digest)
        .unwrap()
        .expect("the create's object");
    let hostile = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&create_operation),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(create),
        &object,
        publication.epoch_id,
        20_000,
    );
    import_scope(&member, &owner, room_id, lane);
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![hostile], vec![object])
        .expect("the receiver admits the operation");
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(
        owner.app.store().room_scoped_object_exists(digest).unwrap(),
        "the create's object survives its superseded self-edit"
    );
    assert_eq!(owner.text_of(room_id, channel_id, create), "original");
}

/// A create and an edit of a sibling create for the same message identity may
/// name the same object. Superseding the edit must not delete the live
/// create's object.
#[test]
fn a_superseded_edit_reusing_a_live_creates_object_keeps_it() {
    let owner = TestAccount::create("reclaim-create-owner");
    let member = TestAccount::create("reclaim-create-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let first_create = member.send(room_id, channel_id, "first", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    let first_operation = authoring::find_scope_operation(member.app.store(), lane, first_create)
        .unwrap()
        .expect("the first create is stored");
    let first_publication = decode_scoped_channel_publication(&first_operation).unwrap();
    let message = first_publication.commitment.identity.message.unwrap();
    let (second_object, epoch_id) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [41; 32],
        &revision_plaintext("second"),
    );
    let second_operation = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&first_operation),
        ChannelPublicationKind::MESSAGE_CREATED,
        None,
        &second_object,
        epoch_id,
        10_100,
    );
    let second_digest = object_of(&second_operation).expect("the second create's object");
    let second_operation_id = second_operation.unsigned.operation_id;
    let colliding_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&second_operation),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(first_create),
        &second_object,
        epoch_id,
        20_000,
    );
    let (winner_object, winner_epoch) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [43; 32],
        &revision_plaintext("winner"),
    );
    let winning_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&colliding_edit),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(first_create),
        &winner_object,
        winner_epoch,
        30_000,
    );
    import_scope(&member, &owner, room_id, lane);
    for (operation, object) in [
        (second_operation, second_object.clone()),
        (colliding_edit, second_object),
        (winning_edit, winner_object),
    ] {
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation], vec![object])
            .expect("the receiver admits the operation");
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    assert!(
        owner
            .app
            .store()
            .room_scoped_object_exists(second_digest)
            .unwrap(),
        "the live sibling create's object survives the superseded edit"
    );
    assert_eq!(
        owner.text_of(room_id, channel_id, second_operation_id),
        "second"
    );
    assert_eq!(owner.text_of(room_id, channel_id, first_create), "winner");
}

/// An index upgrade recounts the live references: a sibling create's object
/// stays protected after the room's counts are cleared and rebuilt.
#[test]
fn an_upgrade_recounts_live_object_references() {
    let owner = TestAccount::create("reclaim-upgrade-owner");
    let member = TestAccount::create("reclaim-upgrade-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let first_create = member.send(room_id, channel_id, "first", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    let first_operation = authoring::find_scope_operation(member.app.store(), lane, first_create)
        .unwrap()
        .expect("the first create is stored");
    let first_publication = decode_scoped_channel_publication(&first_operation).unwrap();
    let message = first_publication.commitment.identity.message.unwrap();
    let (second_object, epoch_id) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [61; 32],
        &revision_plaintext("second"),
    );
    let second_operation = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&first_operation),
        ChannelPublicationKind::MESSAGE_CREATED,
        None,
        &second_object,
        epoch_id,
        10_100,
    );
    let second_digest = object_of(&second_operation).expect("the second create's object");
    let colliding_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&second_operation),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(first_create),
        &second_object,
        epoch_id,
        20_000,
    );
    let (winner_object, winner_epoch) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [62; 32],
        &revision_plaintext("winner"),
    );
    let winning_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&colliding_edit),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(first_create),
        &winner_object,
        winner_epoch,
        30_000,
    );
    import_scope(&member, &owner, room_id, lane);
    for (operation, object) in [
        (second_operation.clone(), second_object.clone()),
        (colliding_edit, second_object.clone()),
        (winning_edit.clone(), winner_object),
    ] {
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation], vec![object])
            .expect("the receiver admits the operation");
        assert!(report.rejected.is_empty(), "{report:?}");
    }

    super::test_support::finish_deferred_index(&owner.app, room_id);
    index::force_stale_for_test(owner.app.store(), room_id).unwrap();
    let lock = owner.app.scoped_rooms().room_owner(room_id).unwrap();
    for _ in 0..8_192 {
        let held = lock.lock().unwrap();
        let done = index::reconcile_index_upgrade_chunk(&owner.app, room_id).unwrap();
        drop(held);
        if done {
            break;
        }
    }

    // Supersede an edit naming the sibling create's object: the recounted
    // create reference must keep that object after the edit stops winning.
    let reused_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&winning_edit),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(first_create),
        &second_object,
        epoch_id,
        40_000,
    );
    let (last_object, last_epoch) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [64; 32],
        &revision_plaintext("last"),
    );
    let last_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&reused_edit),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(first_create),
        &last_object,
        last_epoch,
        50_000,
    );
    for (operation, object) in [(reused_edit, second_object), (last_edit, last_object)] {
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation], vec![object])
            .expect("the receiver admits the operation");
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    assert!(
        owner
            .app
            .store()
            .room_scoped_object_exists(second_digest)
            .unwrap(),
        "the sibling create's object survives after the upgrade recounted it"
    );
    assert_eq!(
        owner.text_of(room_id, channel_id, second_operation.unsigned.operation_id),
        "second"
    );
    assert_eq!(owner.text_of(room_id, channel_id, first_create), "last");
}

/// A recount of a message's edits must reclaim the object of the winner it
/// replaces. Re-storing a create recounts its touches; the outgoing winner's
/// reference must drop before its object is reclaimed.
#[test]
fn a_recount_reclaims_the_outgoing_winners_object() {
    let owner = TestAccount::create("reclaim-recount-owner");
    let member = TestAccount::create("reclaim-recount-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let create = member.send(room_id, channel_id, "original", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    let create_operation = authoring::find_scope_operation(member.app.store(), lane, create)
        .unwrap()
        .expect("the create is stored");
    let publication = decode_scoped_channel_publication(&create_operation).unwrap();
    let message = publication.commitment.identity.message.unwrap();
    let (first_object, first_epoch) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [71; 32],
        &revision_plaintext("first"),
    );
    let first_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&create_operation),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(create),
        &first_object,
        first_epoch,
        20_000,
    );
    let first_edit_id = first_edit.unsigned.operation_id;
    let first_digest = object_of(&first_edit).expect("the first edit's object");
    let (second_object, second_epoch) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [72; 32],
        &revision_plaintext("second"),
    );
    let second_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&first_edit),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(create),
        &second_object,
        second_epoch,
        30_000,
    );
    let second_edit_id = second_edit.unsigned.operation_id;
    import_scope(&member, &owner, room_id, lane);
    for (operation, object) in [
        (first_edit.clone(), first_object.clone()),
        (second_edit, second_object),
    ] {
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation], vec![object])
            .expect("the receiver admits the operation");
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    assert!(
        !owner
            .app
            .store()
            .room_scoped_object_exists(first_digest)
            .unwrap()
    );
    // Simulate a queued recount that moved the winner back to the first edit:
    // its reference and message row say first while the second edit is still
    // effective.
    let mut batch = index::IndexBatch::new(&owner.app, room_id);
    batch
        .settle_winner_row_for_test(
            create,
            Some((30_000, second_edit_id)),
            Some((20_000, first_edit_id)),
        )
        .unwrap();
    owner
        .app
        .store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    // The released first edit's object comes again, as sync would fetch it.
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![first_edit], vec![first_object])
        .expect("the receiver stores the released object");
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(
        owner
            .app
            .store()
            .room_scoped_object_exists(first_digest)
            .unwrap()
    );

    // Re-storing the create recounts every touch. The second edit wins, so the
    // first edit's object must go.
    let mut batch = index::IndexBatch::new(&owner.app, room_id);
    let row = match batch.judge(&create_operation).unwrap() {
        index::ContentJudgment::Store(row) => row,
        _ => panic!("the create is stored"),
    };
    batch.store(&create_operation, row).unwrap();
    owner
        .app
        .store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    assert!(
        !owner
            .app
            .store()
            .room_scoped_object_exists(first_digest)
            .unwrap(),
        "the outgoing winner's object is reclaimed by the recount"
    );
}

/// Two sibling creates for one message identity may each keep a winning edit
/// on the same object. Superseding one edit must not delete the other
/// message's winning object.
#[test]
fn a_superseded_edit_sharing_a_winning_edits_object_keeps_it() {
    let owner = TestAccount::create("reclaim-winner-owner");
    let member = TestAccount::create("reclaim-winner-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let first_create = member.send(room_id, channel_id, "first", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    let first_operation = authoring::find_scope_operation(member.app.store(), lane, first_create)
        .unwrap()
        .expect("the first create is stored");
    let first_publication = decode_scoped_channel_publication(&first_operation).unwrap();
    let message = first_publication.commitment.identity.message.unwrap();
    let (second_object, epoch_id) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [51; 32],
        &revision_plaintext("second"),
    );
    let second_operation = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&first_operation),
        ChannelPublicationKind::MESSAGE_CREATED,
        None,
        &second_object,
        epoch_id,
        10_100,
    );
    let second_operation_id = second_operation.unsigned.operation_id;
    let (shared_object, shared_epoch) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [52; 32],
        &revision_plaintext("shared"),
    );
    let shared_digest = derive_channel_object_commitment_digest(&shared_object.commitment).unwrap();
    let first_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&second_operation),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(first_create),
        &shared_object,
        shared_epoch,
        20_000,
    );
    let second_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&first_edit),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(second_operation_id),
        &shared_object,
        shared_epoch,
        20_100,
    );
    let (winner_object, winner_epoch) = revision_object(
        &member,
        room_id,
        channel_id,
        message,
        [53; 32],
        &revision_plaintext("winner"),
    );
    let winning_edit = message_publication_after(
        &member,
        room_id,
        channel_id,
        Some(&second_edit),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(first_create),
        &winner_object,
        winner_epoch,
        30_000,
    );
    import_scope(&member, &owner, room_id, lane);
    for (operation, object) in [
        (second_operation, second_object),
        (first_edit, shared_object.clone()),
        (second_edit, shared_object),
        (winning_edit, winner_object),
    ] {
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![operation], vec![object])
            .expect("the receiver admits the operation");
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    assert!(
        owner
            .app
            .store()
            .room_scoped_object_exists(shared_digest)
            .unwrap(),
        "the sibling message's winning object survives the superseded edit"
    );
    assert_eq!(
        owner.text_of(room_id, channel_id, second_operation_id),
        "shared"
    );
    assert_eq!(owner.text_of(room_id, channel_id, first_create), "winner");
}

/// A member cannot make an operation claim another member's object
/// commitment: the publication's identity is bound to its envelope's author
/// and writer lane, so admission refuses it before the object is stored.
#[test]
fn another_authors_object_digest_is_refused_at_admission() {
    let owner = TestAccount::create("reclaim-cross-owner");
    let alice = TestAccount::create("reclaim-cross-alice");
    let bob = TestAccount::create("reclaim-cross-bob");
    let (room_id, channel_id) = room_with_members(&owner, &[&alice, &bob], 1_000);
    let create = alice.send(room_id, channel_id, "alice", 10_000);
    let alice_lane = lane_of(&alice, room_id, channel_id, alice.account_id());
    import_scope(&alice, &owner, room_id, alice_lane);
    let alice_publication = create_publication_of(&alice, alice_lane, create);
    let alice_digest =
        derive_channel_object_commitment_digest(&alice_publication.commitment).unwrap();
    let alice_object = alice
        .app
        .store()
        .room_scoped_object(alice_digest)
        .unwrap()
        .expect("alice's object");
    let bob_lane = lane_of(&bob, room_id, channel_id, bob.account_id());
    import_scope(&bob, &owner, room_id, bob_lane);
    let bob_previous = authoring::fetch_scope_operations(bob.app.store(), bob_lane)
        .unwrap()
        .into_iter()
        .filter(|operation| operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE)
        .max_by_key(|operation| operation.unsigned.id_body.author_seq);
    let hostile = message_publication_after(
        &bob,
        room_id,
        channel_id,
        bob_previous.as_ref(),
        ChannelPublicationKind::MESSAGE_EDITED,
        Some(create),
        &alice_object,
        alice_publication.epoch_id,
        20_000,
    );
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![hostile], vec![alice_object])
        .expect("the receiver judges the operation");
    assert!(
        !report.rejected.is_empty(),
        "a cross-author object claim is refused: {report:?}"
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_object_exists(alice_digest)
            .unwrap(),
        "alice's object survives"
    );
}

/// No caps on self actions: a rebuild charges none of the local account's
/// own objects, so an author whose own messages are far past the budget
/// still holds and shows every one of them after a rebuild.
#[test]
fn a_rebuild_charges_none_of_the_local_accounts_own_objects() {
    let owner = TestAccount::create("flood-own-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    let creates: Vec<RoomOperationId> = (0..5)
        .map(|index| {
            owner.send(
                room_id,
                channel_id,
                &text(index, 12 * 1_024),
                10_000 + index * 60_000,
            )
        })
        .collect();
    let lane = lane_of(&owner, room_id, channel_id, owner.account_id());
    let operations = lane_operations(&owner, lane);
    super::test_support::finish_deferred_index(&owner.app, room_id);
    // A budget far below the five large messages.
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(Some(16 * 1_024)));
    index::force_stale_for_test(owner.app.store(), room_id).unwrap();
    let lock = owner.app.scoped_rooms().room_owner(room_id).unwrap();
    for _ in 0..8_192 {
        let held = lock.lock().unwrap();
        let done = index::reconcile_index_upgrade_chunk(&owner.app, room_id).unwrap();
        drop(held);
        if done {
            break;
        }
    }
    flood::BUDGET_OVERRIDE.with(|limit| limit.set(None));
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let batch = index::IndexBatch::new(&owner.app, room_id);
    assert_eq!(batch.budget(topic, owner.account_id()).unwrap(), 0);
    assert_eq!(batch.space_budget(owner.account_id()).unwrap(), 0);
    assert_eq!(held(&owner, &operations), 5);
    for create in creates {
        assert!(
            owner
                .text_of(room_id, channel_id, create)
                .starts_with("edit ")
        );
    }
}

/// An invalid object's reclaim survives a revision naming it becoming live
/// again: its digest stays known invalid, so it is not fetched again.
#[test]
fn an_invalid_reclaim_survives_a_live_revision() {
    let owner = TestAccount::create("flood-invalid-owner");
    let member = TestAccount::create("flood-invalid-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let create = member.send(room_id, channel_id, "original", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    let create_operation = authoring::find_scope_operation(member.app.store(), lane, create)
        .unwrap()
        .expect("the create is stored");
    let digest = object_of(&create_operation).unwrap();
    let reclaimed = |account: &TestAccount| {
        account
            .app
            .store()
            .room_scoped_index_get(
                hub_store::RoomScopedIndexTable::ObjectReclaims,
                &hub_store::object_reclaims_key(digest),
            )
            .unwrap()
            .is_some()
    };
    let mut batch = index::IndexBatch::new(&owner.app, room_id);
    batch
        .reclaim_object(create, flood::Reclaim::Invalid)
        .unwrap();
    owner
        .app
        .store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    assert!(reclaimed(&owner));
    // The create is named live again, as a recount or release does.
    let mut batch = index::IndexBatch::new(&owner.app, room_id);
    batch.release_object(create).unwrap();
    owner
        .app
        .store()
        .commit_room_scoped_index(&batch.into_delta().unwrap())
        .unwrap();
    assert!(
        reclaimed(&owner),
        "a known-invalid digest keeps its reclaim row"
    );
}

/// A rebuild charges an object two publications name once, as admission
/// does, so rebuild and incremental budgets agree.
#[test]
fn a_rebuild_charges_a_shared_object_once() {
    let owner = TestAccount::create("flood-rebuild-twice-owner");
    let member = TestAccount::create("flood-rebuild-twice-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "hello", 10_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    let body = revision_plaintext("twice");
    let (first, object) = message_with_raw_plaintext(&member, room_id, channel_id, &body, 20_000);
    let (second, _) = message_after(
        &member,
        room_id,
        channel_id,
        &body,
        Some((&first, &object)),
        20_100,
    );
    let digest = object_of(&first).unwrap();
    assert_eq!(object_of(&second), Some(digest));
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![first, second], vec![object])
        .expect("the receiver admits both");
    assert!(report.rejected.is_empty(), "{report:?}");
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let budgets = |account: &TestAccount| {
        let batch = index::IndexBatch::new(&account.app, room_id);
        (
            batch.budget(topic, member.account_id()).unwrap(),
            batch.space_budget(member.account_id()).unwrap(),
        )
    };
    let incremental = budgets(&owner);

    super::test_support::finish_deferred_index(&owner.app, room_id);
    index::force_stale_for_test(owner.app.store(), room_id).unwrap();
    let lock = owner.app.scoped_rooms().room_owner(room_id).unwrap();
    for _ in 0..8_192 {
        let held = lock.lock().unwrap();
        let done = index::reconcile_index_upgrade_chunk(&owner.app, room_id).unwrap();
        drop(held);
        if done {
            break;
        }
    }
    assert_eq!(budgets(&owner), incremental);
}

/// A plaintext this build cannot read -- perhaps a newer build's format --
/// is malformed here and not fetched again while this build runs, but an
/// app with newer body rules (`BODY_RULES_VERSION`) fetches it again, even
/// with the same index format.
#[test]
fn an_unreadable_plaintext_is_fetched_again_after_an_update() {
    let owner = TestAccount::create("flood-format-owner");
    let member = TestAccount::create("flood-format-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "hello", 10_000);
    let unknown = vec![0xAB; 512];
    let (signed, object) =
        message_with_raw_plaintext(&member, room_id, channel_id, &unknown, 20_000);
    let create = signed.unsigned.operation_id;
    let digest = object_of(&signed).expect("a publication");
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![signed], vec![object])
        .expect("the receiver admits the message");
    let shown = owner
        .page(room_id, channel_id)
        .into_iter()
        .find(|view| view.create_operation_id == create)
        .expect("the message lists");
    assert_eq!(shown.content, ScopedMessageContent::Malformed);
    let reclaimed = || {
        owner
            .app
            .store()
            .room_scoped_index_get(
                hub_store::RoomScopedIndexTable::ObjectReclaims,
                &hub_store::object_reclaims_key(digest),
            )
            .unwrap()
            .is_some()
    };
    assert!(reclaimed());
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let wanted = || {
        super::objects::objectless_from(owner.app.store(), room_id, topic, 0, 64)
            .unwrap()
            .iter()
            .any(|row| row.tip.operation_id == create)
    };
    // The same build rebuilding keeps it: no refetch loop.
    super::test_support::finish_deferred_index(&owner.app, room_id);
    index::force_stale_for_test(owner.app.store(), room_id).unwrap();
    rebuild(&owner, room_id);
    assert!(reclaimed() && !wanted());

    // An app updated with new body rules, the index format unchanged, reads
    // the row as an older build's decision and fetches the object again.
    index::IndexBatch::simulate_body_rules_bump_for_test(owner.app.store(), room_id, digest)
        .unwrap();
    rebuild(&owner, room_id);
    assert!(!reclaimed(), "an older build's format verdict is dropped");
    assert!(wanted(), "the object is fetched again");
}

/// Runs `account`'s index upgrade of `room_id` to its end, nothing between.
fn rebuild(account: &TestAccount, room_id: RoomId) {
    let lock = account.app.scoped_rooms().room_owner(room_id).unwrap();
    for _ in 0..8_192 {
        let held = lock.lock().unwrap();
        let done = index::reconcile_index_upgrade_chunk(&account.app, room_id).unwrap();
        drop(held);
        if done {
            return;
        }
    }
    panic!("the upgrade finishes");
}

/// The index upgrade of a busy room finishes: an admission committing
/// between every pair of chunks -- here the owner's governance, which a
/// stale index still admits -- loses none of its progress, no call holds
/// the room lock past its budget, and each object is charged once.
#[test]
fn an_upgrade_finishes_with_admissions_between_every_chunk() {
    let owner = TestAccount::create("flood-busy-owner");
    let member = TestAccount::create("flood-busy-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    for index in 0..4 {
        owner.send(
            room_id,
            channel_id,
            &text(index, 256),
            10_000 + index * 60_000,
        );
    }
    let owner_lane = lane_of(&owner, room_id, channel_id, owner.account_id());
    import_scope(&owner, &member, room_id, owner_lane);
    let mut fresh = Vec::new();
    for index in 0..24_u64 {
        let channel = owner
            .app
            .scoped_rooms()
            .create_channel(
                owner.device(),
                room_id,
                &format!("busy {index}"),
                400_000 + index * 1_000,
            )
            .expect("create a channel");
        let mut operations = authoring::fetch_scope_operations(
            owner.app.store(),
            authoring::channel_scope(room_id, channel),
        )
        .unwrap();
        assert!(!operations.is_empty());
        operations.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
        fresh.push(operations);
    }

    super::test_support::finish_deferred_index(&member.app, room_id);
    index::force_stale_for_test(member.app.store(), room_id).unwrap();
    let lock = member.app.scoped_rooms().room_owner(room_id).unwrap();
    // No hold budget at all: each call commits one chunk and lets go.
    index::UPGRADE_HOLD_OVERRIDE.with(|hold| hold.set(Some(std::time::Duration::ZERO)));
    let mut finished = false;
    let mut committed = 0;
    let mut fresh = fresh.into_iter().peekable();
    for _ in 0..512 {
        let held_lock = lock.lock().unwrap();
        let done = index::reconcile_index_upgrade_chunk(&member.app, room_id).unwrap();
        drop(held_lock);
        if done {
            finished = true;
            break;
        }
        assert_eq!(
            index::UPGRADE_CALL_CHUNKS.with(std::cell::Cell::get),
            1,
            "a call holds the room lock no longer than its budget"
        );
        let Some(operation) = fresh.peek().cloned() else {
            // Every queued admission committed: let the upgrade drain its
            // remaining chunks without one between them.
            continue;
        };
        let revision = member.app.store().room_scoped_revision(room_id).unwrap();
        // Once the upgrade queues its chains' fallout, an admission may wait
        // on it (`Pending`), committing nothing: offered again next round.
        match member
            .app
            .scoped_rooms()
            .import_operations(room_id, operation, Vec::new())
        {
            Ok(report) => {
                assert!(report.rejected.is_empty(), "{report:?}");
                assert!(
                    member.app.store().room_scoped_revision(room_id).unwrap() > revision,
                    "the admission commits between chunks"
                );
                committed += 1;
                fresh.next();
            }
            Err(ScopedRoomError::Pending { .. }) => {}
            Err(error) => panic!("admit between chunks: {error:?}"),
        }
    }
    index::UPGRADE_HOLD_OVERRIDE.with(|hold| hold.set(None));
    assert!(committed >= 4, "admissions between chunks: {committed}");
    assert!(finished, "the upgrade ends however busy the room is");
    let topic = index::channel_topic(room_id, channel_id).unwrap();
    let operations = lane_operations(&owner, owner_lane);
    let held_bytes: u64 = objects_of(&member, &operations)
        .iter()
        .map(|object| object.ciphertext.len() as u64)
        .sum();
    assert!(held_bytes > 0);
    let charged = || {
        index::IndexBatch::new(&member.app, room_id)
            .budget(topic, owner.account_id())
            .unwrap()
    };
    assert_eq!(charged(), held_bytes);
    // A quiet rebuild agrees.
    index::force_stale_for_test(member.app.store(), room_id).unwrap();
    rebuild(&member, room_id);
    assert_eq!(charged(), held_bytes);
}
