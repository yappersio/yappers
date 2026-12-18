//! In-process tests for ADR 0055 plan slice S6: two `HubApp` instances of
//! different accounts author, sign, admit and exchange scoped operations
//! through [`super::ScopedRoomUseCases`] alone, moving data between them
//! with [`super::ScopedRoomUseCases::import_operations`]. No network
//! session, iroh endpoint bind, or account network runtime is started
//! anywhere in this file.

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec, LimitError},
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_message_payload::{CHANNEL_MESSAGE_TEXT_BYTES, ChannelMessagePayload},
    channel_object::{ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody},
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    codec::{decode_canonical_body, encode_canonical_body},
    fractional_index::OrderKey,
    giphy::{GiphyGif, GiphyGifId, GiphyMediaUrl, GiphyTitle},
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, ManifestId, RoomCategoryId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantee, RoomChannelAccessMode,
        decode_room_scoped_control_action,
    },
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    room_scoped_session::RoomScopedFrameKind,
    room_scoped_writer::decode_room_scoped_writer_keys_sealed,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::{LocalIdentity, ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS};
use tokio::sync::broadcast::error::TryRecvError;
use tokio_util::sync::CancellationToken;

use crate::{HubApp, InitialVaultProtector, StateInvalidationScope, UnlockedLocalDevice};

use super::{
    ScopedChannelNeighbors, ScopedRoomError, admission, authoring, governance, index, registry,
    relayed_flush, sync,
};

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. `restart` closes and reopens it from the same directory to
/// simulate a process restart.
struct TestAccount {
    dir: tempfile::TempDir,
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
            dir,
            app,
            identity,
            unlocked,
            password: password.to_string(),
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    /// Closes this account's `HubApp` and reopens it from the same
    /// directory, exactly like a process restart.
    fn restart(self, now_ms: u64) -> Self {
        let TestAccount {
            dir,
            password,
            app,
            unlocked,
            ..
        } = self;
        // Release the data directory lock exactly like a process exit before
        // reopening; unbound fields would otherwise live until this function
        // returns.
        drop(unlocked);
        drop(app);
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("reopen app"));
        let identity = app
            .store()
            .local_identity()
            .expect("read local identity")
            .expect("local identity survives restart");
        let vault_password = VaultPassword::new(&password);
        let unlocked = app
            .unlock_local_device_password(&vault_password, now_ms)
            .expect("unlock device after restart");
        Self {
            dir,
            app,
            identity,
            unlocked,
            password,
        }
    }
}

fn space_ops(app: &Arc<HubApp>, room_id: RoomId) -> Vec<SignedRoomScopedOperation> {
    authoring::fetch_scope_operations(app.store(), authoring::space_scope(room_id))
        .expect("read space scope operations")
}

fn channel_ops(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<SignedRoomScopedOperation> {
    authoring::fetch_scope_operations(app.store(), authoring::channel_scope(room_id, channel_id))
        .expect("read channel scope operations")
}

/// The membership incarnation `account_id` writes under in `channel_id` --
/// its writer lane there (ADR 0055 plan slice S34b) -- as `app` folds it.
fn channel_lane(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> RoomOperationId {
    let state = governance::state(app, room_id).expect("read the Space's governance");
    state
        .channel_lane_basis(channel_id, account_id)
        .expect("account holds access to the channel")
}

/// Creates a Space as `owner` and admits `member` as an accepted Space
/// member -- no channel, no channel access -- the minimal join sequence
/// every ADR 0055 plan slice S20 permission test below needs, since every
/// category action and `CHANNEL_PLACEMENT_SET` is gated on Space-wide
/// `manage_channels` alone, never on channel access (unlike
/// `send_text`/`ensure_writer_lane`). Mirrors
/// `projection_tests::setup_space_membership`'s own sequence, copied here
/// rather than shared across the two independent test modules -- this
/// file's own existing convention (see this module's own doc comment; every
/// other cross-file helper here, `channel_lane` included, is likewise
/// duplicated rather than shared). Consumes `base_ms .. base_ms + 30`.
fn setup_space_membership(owner: &TestAccount, member: &TestAccount, base_ms: u64) -> RoomId {
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap();
    let room_id = space.room_id;

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, base_ms + 10)
        .unwrap();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "space import rejected: {report:?}"
    );

    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 20)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 30)
        .unwrap();

    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    room_id
}

/// Occupancy comes from committed governance even without directory upkeep;
/// a signed acceptance is neither occupancy nor a durable reservation.
#[test]
fn local_space_cap_survives_restart_and_ingress_above_cap_without_exempting_left_rooms() {
    // The product limit is the account directory bound (1,024). This test exercises the same
    // admission at four Spaces, so it stays cheap and does not build the real directory.
    const LIMIT: usize = 4;
    let owner = TestAccount::create("cap2-owner");
    let mut member = TestAccount::create("cap2-member");
    member.app.set_space_limit_for_test(Some(LIMIT));
    let joined = setup_space_membership(&owner, &member, 1_000);
    let extra = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Later", 2_000)
        .unwrap();
    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(extra.room_id)
            .unwrap(),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), extra.room_id, member.account_id(), 2_010)
        .unwrap();
    let imported = member
        .app
        .scoped_rooms()
        .import_operations(
            extra.room_id,
            space_ops(&owner.app, extra.room_id),
            Vec::new(),
        )
        .unwrap();
    assert!(imported.rejected.is_empty());
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 2_020)
        .unwrap();
    let signed = member
        .app
        .scoped_rooms()
        .sign_target_invite_acceptance(member.device(), &ticket, request, 2_030)
        .unwrap();
    assert!(
        !governance::committed_state(&member.app, extra.room_id)
            .unwrap()
            .is_member(member.account_id())
    );
    for index in 1..LIMIT {
        member
            .app
            .scoped_rooms()
            .create_space(member.device(), "Committed", 3_000 + index as u64)
            .unwrap();
    }
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .create_space(member.device(), "Over cap", 4_000),
        Err(ScopedRoomError::SpaceLimitReached { limit: LIMIT })
    ));
    // Existing LIVE targets are exempt; sign-only never reserved this new target.
    member.app.check_space_action(joined).unwrap();
    assert!(matches!(
        member.app.check_space_action(extra.room_id),
        Err(ScopedRoomError::SpaceLimitReached { .. })
    ));
    // This already-signed incoming history is synchronized, never action-gated.
    let imported = member
        .app
        .scoped_rooms()
        .import_operations(extra.room_id, vec![signed.clone()], Vec::new())
        .unwrap();
    assert!(imported.admitted.contains(&signed.unsigned.operation_id));
    assert!(
        governance::committed_state(&member.app, extra.room_id)
            .unwrap()
            .is_member(member.account_id())
    );
    member = member.restart(5_000);
    member.app.set_space_limit_for_test(Some(LIMIT));
    member.app.check_space_action(extra.room_id).unwrap();
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .create_space(member.device(), "Still over cap", 5_010),
        Err(ScopedRoomError::SpaceLimitReached { .. })
    ));
    member
        .app
        .scoped_rooms()
        .leave_space(member.device(), joined, 5_020)
        .unwrap();
    assert!(matches!(
        member.app.check_space_action(joined),
        Err(ScopedRoomError::SpaceLimitReached { .. })
    ));
    member
        .app
        .scoped_rooms()
        .leave_space(member.device(), extra.room_id, 5_030)
        .unwrap();
    // One remaining slot is reserved by target, shared by concurrent attempts,
    // and released when both attempts are cancelled/dropped.
    let first_target = RoomId::from_bytes([241; 32]);
    let second_target = RoomId::from_bytes([242; 32]);
    let first = member.app.reserve_space_action(first_target).unwrap();
    let same = member.app.reserve_space_action(first_target).unwrap();
    assert!(matches!(
        member.app.reserve_space_action(second_target),
        Err(ScopedRoomError::SpaceLimitReached { .. })
    ));
    drop(first);
    assert!(matches!(
        member.app.reserve_space_action(second_target),
        Err(ScopedRoomError::SpaceLimitReached { .. })
    ));
    drop(same);
    drop(member.app.reserve_space_action(second_target).unwrap());
    member
        .app
        .scoped_rooms()
        .create_space(member.device(), "Replacement", 5_040)
        .unwrap();
    assert!(matches!(
        member.app.check_space_action(joined),
        Err(ScopedRoomError::SpaceLimitReached { .. })
    ));
}

/// Reads the message `operation_id` back out of `app`'s own writer-lane
/// scope, resolves the key of the channel epoch its publication binds from
/// `app`'s own store (ADR 0055 owner decision 20 and plan slice S32: the
/// content key is derived from that epoch's key, never sealed per message)
/// via a grant sealed to `recipient_device` by a writer-lane `KEYS_SEALED`
/// (ADR 0055 plan slice S46a), opened fresh or read from the process cache,
/// decrypts the channel object, and decodes its framed [`ChannelMessagePayload`]
/// (ADR 0055 plan slice S23, owner decision 21), returning its `text`.
/// Panics if the stored payload does not decode: every call site here reads
/// back exactly what `send_text`/`edit_text` itself just wrote through the
/// same honest authoring path, so a decode failure here would itself be the
/// bug under test.
fn open_stored_message(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    author_lane: RoomOperationId,
    operation_id: RoomOperationId,
    recipient_device: &DeviceKeyBundle,
) -> Option<String> {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, author_lane);
    let message_op = authoring::fetch_scope_operations(app.store(), writer)
        .expect("read writer lane operations")
        .into_iter()
        .find(|operation| operation.unsigned.operation_id == operation_id)
        .expect("message operation is durably admitted");
    let publication = hub_core::channel_publication::decode_scoped_channel_publication(&message_op)
        .expect("decode channel publication");
    let object = app
        .store()
        .room_scoped_object(
            hub_core::channel_object::derive_channel_object_commitment_digest(
                &publication.commitment,
            )
            .expect("derive channel object commitment digest"),
        )
        .expect("read channel object")
        .expect("channel object is durable");
    let epoch_key = channel_epoch_key(
        app,
        room_id,
        channel_id,
        publication.epoch_id,
        recipient_device,
    );
    let plaintext = hub_crypto::open_channel_object_with_epoch(
        &epoch_key,
        &publication.commitment,
        &object.ciphertext,
    )
    .expect("decrypt channel object");
    decode_canonical_body::<ChannelMessagePayload>(&plaintext)
        .expect("decode framed channel message payload")
        .text
        .map(|text| text.into_inner())
}

/// Resolves `device`'s own key for `channel_id`'s epoch `epoch_id`, exactly
/// the way ordinary production reads do
/// (`ScopedRoomUseCases::resolve_channel_epoch_key`, via the process-local
/// cache or a grant sealed to `device` by a writer-lane `KEYS_SEALED`, ADR
/// 0055 plan slice S46a).
fn channel_epoch_key(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    epoch_id: ChannelKeyEpochId,
    device: &DeviceKeyBundle,
) -> Arc<hub_crypto::ChannelEpochKey> {
    app.scoped_rooms()
        .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)
        .expect("resolve channel epoch key")
        .expect("device resolves its own channel epoch key grant")
}

/// Moves one author's complete writer lane (its `OPENED` control operation
/// plus every message so far, including `operation_id`) from `from_app` to
/// `to_app`, along with the target message's channel object. Moving the
/// whole lane (not just the target message) carries the `OPENED` operation
/// the message's own `previous_operation_id` depends on, and every
/// `KEYS_SEALED` its author sealed there (ADR 0055 plan slice S46a): a
/// recipient's key grant from the channel's creator or an access grant
/// travels in the granter's lane, not in the channel's own scope.
fn move_message(
    from_app: &Arc<HubApp>,
    to_app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    author_lane: RoomOperationId,
    operation_id: RoomOperationId,
) {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, author_lane);
    let lane_ops =
        authoring::fetch_scope_operations(from_app.store(), writer).expect("read writer lane");
    let message_op = lane_ops
        .iter()
        .find(|operation| operation.unsigned.operation_id == operation_id)
        .expect("message operation is durably admitted")
        .clone();
    let publication = hub_core::channel_publication::decode_scoped_channel_publication(&message_op)
        .expect("decode channel publication");
    let object_id =
        hub_core::channel_object::derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object commitment digest");
    let object = from_app
        .store()
        .room_scoped_object(object_id)
        .expect("read channel object")
        .expect("channel object is durable");
    let report = to_app
        .scoped_rooms()
        .import_operations(room_id, lane_ops, vec![object])
        .expect("import writer lane");
    assert!(report.rejected.is_empty(), "lane rejected: {report:?}");
    assert!(report.pending.is_empty(), "lane still pending: {report:?}");
}

/// Builds a validly signed `MESSAGE` operation in `author_account_id`'s lane
/// of the membership incarnation `membership` (ADR 0055 plan slice S34b):
/// `author_device` genuinely signs it, and naming an incarnation that is not
/// `author_account_id`'s forges it. `author_manifest_id` must be the author's
/// real current manifest so the historical signature check passes and
/// authorization is what rejects a forgery; `epoch_id` is the channel epoch
/// its publication binds (ADR 0055 plan slice S32), an admitted one, so that
/// only the lane decides.
#[allow(clippy::too_many_arguments)]
fn build_bogus_message(
    author_device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    author_manifest_id: ManifestId,
    membership: RoomOperationId,
    epoch_id: ChannelKeyEpochId,
    now_ms: u64,
) -> SignedRoomScopedOperation {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, membership);
    let identity = ChannelObjectIdentity {
        version: WireVersion::new(),
        scope: writer,
        kind: ChannelObjectKind::MESSAGE_REVISION,
        author_account_id,
        author_device_id: author_device.device_id(),
        author_device_generation: author_device.generation(),
        object_nonce: [7; 32],
        message: Some(RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            author_account_id,
            nonce: [8; 32],
        }),
    };
    let mut entropy = OsEntropy;
    let encrypted = hub_crypto::encrypt_channel_object(&identity, b"forged", &mut entropy)
        .expect("encrypt forged channel object");
    let publication = ChannelObjectPublication {
        ext: Default::default(),
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_CREATED,
        commitment: encrypted.commitment,
        original_create_operation_id: None,
        epoch_id,
    };
    let authority = authoring::writer_authority(room_id, channel_id, membership)
        .expect("build writer authority");
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id,
        author_device_id: author_device.device_id(),
        author_device_generation: author_device.generation(),
        author_manifest_id,
        author_seq: 1,
        previous_operation_id: None,
        causal_parents: BoundedVec::new(Vec::new()).expect("empty causal parents"),
        authority,
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::MESSAGE,
        operation_body: BoundedBytes::new(
            encode_canonical_body(&publication).expect("encode publication"),
        )
        .expect("bound operation body"),
    };
    let operation_id =
        derive_room_scoped_operation_id(&id_body).expect("derive forged operation id");
    author_device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .expect("sign forged message")
}

#[test]
fn owner_creates_space_and_channel_and_sends_text() {
    let owner = TestAccount::create("s6-owner-1");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello space", 1_030)
        .unwrap();

    assert!(owner.app.store().room_scoped_revision(room_id).unwrap() > 0);

    let lane = channel_lane(&owner.app, room_id, channel_id, owner.account_id());
    let plaintext = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        owner.account_id(),
        lane,
        sent.operation_id,
        owner.device(),
    );
    assert_eq!(plaintext, Some("hello space".to_string()));
}

#[test]
fn a_space_gif_is_a_fallback_text_message_with_a_validated_reference() {
    let owner = TestAccount::create("gifs-space-owner");
    let rooms = owner.app.scoped_rooms();
    let room = rooms
        .create_space(owner.device(), "GIF Space", 1_000)
        .unwrap()
        .room_id;
    let channel = rooms
        .create_channel(owner.device(), room, "general", 1_010)
        .unwrap();
    rooms
        .ensure_writer_lane(owner.device(), room, channel, 1_020)
        .unwrap();
    let gif = GiphyGif {
        id: GiphyGifId::parse("abc123").unwrap(),
        title: GiphyTitle::sanitized("A waving crab"),
        animated_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy.gif")
            .unwrap(),
        still_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy_s.gif")
            .unwrap(),
        width: 480,
        height: 270,
    };
    let sent = rooms
        .send_gif(
            owner.device(),
            room,
            channel,
            gif.clone(),
            None,
            None,
            1_030,
        )
        .unwrap();
    let page = rooms
        .messages(
            owner.device(),
            room,
            channel,
            crate::scoped_room::ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    let view = page
        .messages
        .iter()
        .find(|message| message.create_operation_id == sent.operation_id)
        .expect("the GIF message is listed");
    let crate::scoped_room::ScopedMessageContent::Available {
        text,
        attachments,
        gif: marker,
        gif_invalid,
        sticker,
    } = &view.content
    else {
        panic!("the GIF message carries content: {:?}", view.content);
    };
    // The wire carries the fallback line `GIF`; a reader with the marker
    // hides it and shows the card instead.
    assert_eq!(text.as_deref(), None);
    assert!(attachments.is_empty());
    assert!(!gif_invalid);
    assert!(sticker.is_none());
    assert_eq!(marker.as_ref().unwrap().gif.id.as_str(), "abc123");

    let mut invalid = gif;
    invalid.width = 0;
    assert!(matches!(
        rooms.send_gif(owner.device(), room, channel, invalid, None, None, 1_040),
        Err(ScopedRoomError::InvalidGif)
    ));
}

#[test]
fn the_expressions_channel_is_created_once_and_hidden_from_the_channel_list() {
    let owner = TestAccount::create("gifs-expressions-owner");
    let rooms = owner.app.scoped_rooms();
    let room = rooms
        .create_space(owner.device(), "Expressions Space", 1_000)
        .unwrap()
        .room_id;
    let general = rooms
        .create_channel(owner.device(), room, "general", 1_010)
        .unwrap();
    let expressions = rooms
        .create_expressions_channel(owner.device(), room, 1_020)
        .unwrap();
    assert_eq!(
        rooms
            .create_expressions_channel(owner.device(), room, 1_030)
            .unwrap(),
        expressions,
        "a Space has one expressions channel"
    );
    assert_eq!(rooms.expressions_channel(room).unwrap(), Some(expressions));
    let listed: Vec<_> = rooms
        .channels(room)
        .unwrap()
        .into_iter()
        .map(|channel| channel.channel_id)
        .collect();
    assert_eq!(listed, vec![general]);
    assert!(!listed.contains(&expressions));
}

#[test]
fn modified_peer_space_content_shows_four_thousand_and_one_characters() {
    for defer in [false, true] {
        for edit in [false, true] {
            for length in [4_000, 4_001] {
                let owner = TestAccount::create("limits-peer-text");
                let rooms = owner.app.scoped_rooms();
                let room = rooms
                    .create_space(owner.device(), "Space", 1_000)
                    .unwrap()
                    .room_id;
                let channel = rooms
                    .create_channel(owner.device(), room, "general", 1_010)
                    .unwrap();
                rooms
                    .ensure_writer_lane(owner.device(), room, channel, 1_020)
                    .unwrap();
                let sent = rooms
                    .send_text(owner.device(), room, channel, "template", 1_030)
                    .unwrap();
                let membership = channel_lane(&owner.app, room, channel, owner.account_id());
                let scope = authoring::writer_scope(room, channel, owner.account_id(), membership);
                let template =
                    authoring::find_scope_operation(owner.app.store(), scope, sent.operation_id)
                        .unwrap()
                        .unwrap();
                let mut publication =
                    hub_core::channel_publication::decode_scoped_channel_publication(&template)
                        .unwrap();
                let key = channel_epoch_key(
                    &owner.app,
                    room,
                    channel,
                    publication.epoch_id,
                    owner.device(),
                );
                let mut identity = publication.commitment.identity;
                identity.object_nonce = [21; 32];
                if edit {
                    publication.kind = ChannelPublicationKind::MESSAGE_EDITED;
                    publication.original_create_operation_id = Some(sent.operation_id);
                } else {
                    identity.message.as_mut().unwrap().nonce = [22; 32];
                }
                let payload = ChannelMessagePayload {
                    version: WireVersion::new(),
                    text: Some(
                        hub_core::channel_message_payload::ChannelMessageText::new(
                            "x".repeat(length),
                        )
                        .unwrap(),
                    ),
                    attachments: Default::default(),
                    ext: Default::default(),
                };
                let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
                    &key,
                    &identity,
                    &{
                        let mut bytes = postcard::to_allocvec(&payload).unwrap();
                        bytes.pop();
                        bytes
                    },
                    &mut OsEntropy,
                )
                .unwrap();
                publication.commitment = encrypted.commitment.clone();
                let mut body = template.unsigned.id_body;
                body.author_seq += 1;
                body.previous_operation_id = Some(sent.operation_id);
                body.created_at_ms += 1;
                body.operation_body =
                    BoundedBytes::new(encode_canonical_body(&publication).unwrap()).unwrap();
                let id = derive_room_scoped_operation_id(&body).unwrap();
                let operation = owner
                    .device()
                    .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                        version: WireVersion::new(),
                        operation_id: id,
                        id_body: body,
                    })
                    .unwrap();
                if defer {
                    owner
                        .app
                        .scoped_room_runtime
                        .forget_cached_channel_epoch_keys_for_test();
                }
                let report = rooms
                    .import_operations(
                        room,
                        vec![operation],
                        vec![hub_store::RoomScopedAdmissionObject {
                            commitment: encrypted.commitment,
                            ciphertext: encrypted.ciphertext,
                        }],
                    )
                    .unwrap();
                assert!(
                    report.admitted.contains(&id) || defer,
                    "{length}: {report:?}"
                );
                if defer {
                    rooms.run_decrypt_chunk(owner.device(), room).unwrap();
                    for rebuilt in [false, true] {
                        if rebuilt {
                            super::index::force_stale_for_test(owner.app.store(), room).unwrap();
                            super::test_support::finish_deferred_index(&owner.app, room);
                        }
                        let target = if edit { sent.operation_id } else { id };
                        let resolved = rooms.resolve_message(room, channel, target).unwrap();
                        assert_eq!(
                            resolved.unwrap().current.unwrap().unsigned.operation_id,
                            id,
                            "{length}: {edit}"
                        );
                    }
                }
            }
        }
    }
}

/// ADR 0055 plan slice S23, owner decision 21: `send_text` frames its
/// plaintext as a `ChannelMessagePayload` now, so the bound on a message's
/// own text is that payload's `CHANNEL_MESSAGE_TEXT_BYTES` -- not the old
/// bare-UTF8 format's implicit `MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES` object
/// ceiling, which this slice's own (attachment-free) authoring never gets
/// close to any more. Exactly at the bound must still succeed and round
/// trip; one byte over must be refused before anything is signed. Since the
/// freeze bounds the byte bound holds 4,000 four-byte characters, so one more
/// byte is one more character and the refusal is the precise
/// [`LimitError::Characters`] -- proven here not
/// just by the returned error but by the channel still holding only the one
/// message actually sent, exactly as `channel_message_payload`'s own doc
/// comment (in `mod.rs`) says: the bound is checked while building the
/// payload, before `encrypt_channel_object_with_epoch`, before signing,
/// before `index::require_content`, before anything reaches the store at
/// all.
#[test]
fn send_text_accepts_exact_text_bound_and_rejects_one_byte_over() {
    let owner = TestAccount::create("s23b1-owner-1");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();

    let exact_text = super::test_support::text_of_bytes("", CHANNEL_MESSAGE_TEXT_BYTES);
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, &exact_text, 1_030)
        .expect("text at exactly CHANNEL_MESSAGE_TEXT_BYTES is accepted");

    let lane = channel_lane(&owner.app, room_id, channel_id, owner.account_id());
    let stored_text = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        owner.account_id(),
        lane,
        sent.operation_id,
        owner.device(),
    );
    assert_eq!(stored_text, Some(exact_text));

    let over_text = super::test_support::text_of_bytes("", CHANNEL_MESSAGE_TEXT_BYTES + 1);
    let error = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, &over_text, 1_040)
        .expect_err("text one byte over CHANNEL_MESSAGE_TEXT_BYTES is refused");
    assert!(
        matches!(
            error,
            ScopedRoomError::Limit(LimitError::Characters { actual, limit })
                if actual == hub_core::limits::MESSAGE_TEXT_CHARS + 1
                    && limit == hub_core::limits::MESSAGE_TEXT_CHARS
        ),
        "expected a text-bound LimitError, got {error:?}"
    );

    let page = owner
        .app
        .scoped_rooms()
        .messages(
            owner.device(),
            room_id,
            channel_id,
            super::ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(
        page.messages.len(),
        1,
        "the refused oversized attempt must not admit anything: {page:?}"
    );
}

/// Owner decision 2026-10-24: a new message is at most
/// [`hub_core::limits::MESSAGE_TEXT_CHARS`] characters, counted as code
/// points: 4,000 Turkish letters send, one ASCII character more is refused
/// with [`LimitError::Characters`] before anything is signed.
#[test]
fn send_text_takes_four_thousand_characters_and_refuses_one_more() {
    let owner = TestAccount::create("limits-chars-owner");
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap()
        .room_id;
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    rooms
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let limit = hub_core::limits::MESSAGE_TEXT_CHARS;
    rooms
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            &"\u{15f}".repeat(limit),
            1_030,
        )
        .expect("4,000 two-byte characters send");
    let error = rooms
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            &"x".repeat(limit + 1),
            1_040,
        )
        .expect_err("one character more is refused");
    assert!(
        matches!(
            error,
            ScopedRoomError::Limit(LimitError::Characters { actual, limit: bound })
                if actual == limit + 1 && bound == limit
        ),
        "{error:?}"
    );
}

/// The same [`LimitError::StringBytes`] refusal as
/// [`send_text_accepts_exact_text_bound_and_rejects_one_byte_over`], for
/// `edit_text`'s own copy of the same bound check (see that method's own
/// doc comment in `mod.rs`). Proven the same way: the original message's
/// stored text is exactly what it was before the refused edit, never
/// partially overwritten.
#[test]
fn edit_text_rejects_text_one_byte_over_bound() {
    let owner = TestAccount::create("s23b1-owner-2");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "original", 1_030)
        .unwrap();

    let over_text = super::test_support::text_of_bytes("", CHANNEL_MESSAGE_TEXT_BYTES + 1);
    let error = owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            &over_text,
            &[],
            1_040,
        )
        .expect_err("an edit one byte over CHANNEL_MESSAGE_TEXT_BYTES is refused");
    assert!(
        matches!(
            error,
            ScopedRoomError::Limit(LimitError::Characters { actual, limit })
                if actual == hub_core::limits::MESSAGE_TEXT_CHARS + 1
                    && limit == hub_core::limits::MESSAGE_TEXT_CHARS
        ),
        "expected a text-bound LimitError, got {error:?}"
    );

    let lane = channel_lane(&owner.app, room_id, channel_id, owner.account_id());
    let stored_text = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        owner.account_id(),
        lane,
        sent.operation_id,
        owner.device(),
    );
    assert_eq!(
        stored_text,
        Some("original".to_string()),
        "a refused edit must not change the stored message"
    );
}

/// SP-5 (the text twin of BE-03): a step after a message's commit fails --
/// as the fallout drain or the own-read reconcile there can. The message is
/// committed, so the send answers with its identity, publishes it live and
/// leaves one message: the caller has nothing to retry into a second one.
#[test]
fn a_failure_after_the_commit_still_reports_the_committed_message_as_sent() {
    let owner = TestAccount::create("sp5-post-commit-owner");
    let scoped = owner.app.scoped_rooms();
    let room_id = scoped
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap()
        .room_id;
    let channel_id = scoped
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    scoped
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let mut live = owner.app.scoped_room_runtime.subscribe_live(room_id);

    owner
        .app
        .scoped_room_runtime
        .index_knobs()
        .fail_next_post_commit();
    let sent = scoped
        .send_text(owner.device(), room_id, channel_id, "only once", 1_030)
        .expect("a committed message is sent even when a step after its commit fails");

    let published = live
        .try_recv()
        .expect("the committed message goes out live");
    assert!(
        published
            .operations
            .iter()
            .any(|live| live.operation.unsigned.operation_id == sent.operation_id),
        "{published:?}"
    );
    let page = scoped
        .messages(
            owner.device(),
            room_id,
            channel_id,
            super::ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap();
    assert_eq!(page.messages.len(), 1, "{page:?}");
    assert_eq!(page.messages[0].create_operation_id, sent.operation_id);
    assert_eq!(page.messages[0].message_id, sent.message_id);
}

/// ADR 0055 plan slice S18: local authoring publishes exactly the
/// `StateInvalidationScope` set chosen for each action and nothing else --
/// the whole `owner_creates_space_and_channel_and_sends_text` sequence
/// above, replayed on a fresh subscription so every event (and every
/// deliberate non-event) can be checked in order. `create_channel` commits
/// its whole founding batch (`CHANNEL_CREATED`, the owner's own grant, the
/// grant to everyone and the initial epoch with its seals) at once, so it
/// publishes once (ADR 0055 plan slice S34d), and `ensure_writer_lane`
/// never publishes at all (see that call site's own comment), so this
/// receiver also sees the creator gaining report access, in its own event.
#[test]
fn space_channel_and_message_authoring_publish_chosen_scopes_only() {
    let owner = TestAccount::create("s18-owner-1");
    let owner_account = owner.account_id();
    let mut invalidations = owner.app.subscribe_state_invalidations();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    assert_eq!(
        invalidations.try_recv().unwrap().scopes.as_ref(),
        &[StateInvalidationScope::SpaceReports { room_id }]
    );
    let creation = invalidations
        .try_recv()
        .expect("space creation invalidation");
    assert_eq!(creation.account_id, owner_account);
    assert_eq!(
        creation.scopes.as_ref(),
        &[
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::Space { room_id },
        ]
    );

    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    let channel_created = invalidations
        .try_recv()
        .expect("channel creation invalidation");
    assert_eq!(channel_created.account_id, owner_account);
    assert_eq!(
        channel_created.scopes.as_ref(),
        &[
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            },
        ]
    );
    // The very next event on this receiver, checked below, is `send_text`'s
    // own, not a second event from this call.

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    // Opening a writer lane is not observable through any current
    // projection, so it publishes nothing either.

    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello space", 1_030)
        .unwrap();
    // Own posting also advances this device's inferred read marker: refresh
    // the list badge and this channel together, without a full Space refresh.
    let sent = invalidations.try_recv().expect("send_text invalidation");
    assert_eq!(sent.account_id, owner_account);
    assert_eq!(
        sent.scopes.as_ref(),
        &[
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id
            },
        ]
    );

    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn invitee_joins_and_both_exchange_text() {
    let owner = TestAccount::create("s6-owner-2");
    let member = TestAccount::create("s6-member-2");
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Shared Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_020)
        .unwrap();

    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty());

    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_030)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_040)
        .unwrap();

    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert_eq!(report.admitted, vec![accept_op.unsigned.operation_id]);

    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_050,
        )
        .unwrap();

    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .unwrap();
    assert!(report.rejected.is_empty());
    // ADR 0055 plan slice S46a: `grant_channel_access` seals member's own
    // epoch key grant as a `KEYS_SEALED` in the owner's writer lane, which
    // `move_message` below carries to member before member sends.

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_060)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1_065)
        .unwrap();

    let owner_lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    let member_lane = channel_lane(&member.app, room_id, channel_id, member_account);

    let owner_sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hi from owner", 1_070)
        .unwrap();
    move_message(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
        owner_sent.operation_id,
    );

    let member_sent = member
        .app
        .scoped_rooms()
        .send_text(
            member.device(),
            room_id,
            channel_id,
            "hi from member",
            1_080,
        )
        .unwrap();
    move_message(
        &member.app,
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_lane,
        member_sent.operation_id,
    );

    // Owner issued every epoch key grant in this test (its own self-grant
    // at channel creation, and member's at the access grant above), so it
    // is the grantor to verify against in both directions -- never the
    // message's own author, which K2b's epoch-keyed model no longer ties
    // the content key to at all.
    let owner_text = open_stored_message(
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
        owner_sent.operation_id,
        member.device(),
    );
    assert_eq!(owner_text, Some("hi from owner".to_string()));

    let member_text = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_lane,
        member_sent.operation_id,
        owner.device(),
    );
    assert_eq!(member_text, Some("hi from member".to_string()));
}

/// ADR 0055 plan slice S18: `invite` and `accept_join` each publish their
/// own chosen scopes and nothing else. Each subscription starts right
/// before the one action under test, so the plumbing around it (importing
/// the Space's own history, signing the join request) cannot leave a
/// leftover event for the assertion below to accidentally pick up.
#[test]
fn invite_and_accept_join_publish_expected_scopes() {
    let owner = TestAccount::create("s18-owner-2");
    let member = TestAccount::create("s18-member-2");
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Shared Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let mut owner_invalidations = owner.app.subscribe_state_invalidations();
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    let invited = owner_invalidations.try_recv().expect("invite invalidation");
    assert_eq!(invited.account_id, owner_account);
    assert_eq!(
        invited.scopes.as_ref(),
        &[StateInvalidationScope::Space { room_id }]
    );
    assert!(matches!(
        owner_invalidations.try_recv(),
        Err(TryRecvError::Empty)
    ));

    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty());
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .unwrap();

    let mut member_invalidations = member.app.subscribe_state_invalidations();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .unwrap();
    assert_eq!(accept_op.unsigned.id_body.author_account_id, member_account);
    let accepted = member_invalidations
        .try_recv()
        .expect("accept_join invalidation");
    assert_eq!(accepted.account_id, member_account);
    assert_eq!(
        accepted.scopes.as_ref(),
        &[
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::Space { room_id },
        ]
    );
    assert!(matches!(
        member_invalidations.try_recv(),
        Err(TryRecvError::Empty)
    ));
}

/// ADR 0055 plan slice S19: the issuer's own `cancel_invite` marks the
/// invite cancelled in locally folded state -- `accepted_by` stays `None`,
/// since nobody ever accepted it.
#[test]
fn issuer_cancels_invite_and_state_reflects_it() {
    let owner = TestAccount::create("s19-owner-1");
    let member = TestAccount::create("s19-member-1");
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    let invite_operation_id = ticket.invite_operation.unsigned.operation_id;

    owner
        .app
        .scoped_rooms()
        .cancel_invite(owner.device(), room_id, invite_operation_id, 1_020)
        .unwrap();

    let state =
        governance::state(&owner.app, room_id).expect("owner reads its own Space's governance");
    let invite = state
        .invite(invite_operation_id)
        .expect("cancelled invite is still a known invite");
    assert!(invite.cancelled, "invite must be marked cancelled");
    assert!(invite.accepted_by.is_none());
}

/// ADR 0055 plan slice S19: `authorize_target_invite_cancelled` gates
/// cancellation on the `INVITE` permission bit, not issuer identity -- an
/// ordinary joined member (default permissions: view plus send, no
/// `INVITE`) cannot cancel *any* invite, including one it did not itself
/// issue and is not itself the target of.
#[test]
fn member_without_invite_permission_cannot_cancel() {
    let owner = TestAccount::create("s19-owner-2");
    let member = TestAccount::create("s19-member-2");
    let other_target = TestAccount::create("s19-other-target-2");
    let member_account = member.account_id();
    let other_target_account = other_target.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let member_ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    // A second, still-open invite to a target that never joins -- exactly
    // what `member` (once ordinary) will attempt, and fail, to cancel.
    let other_ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, other_target_account, 1_020)
        .unwrap();
    let other_invite_operation_id = other_ticket.invite_operation.unsigned.operation_id;

    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty());

    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &member_ticket, 1_030)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &member_ticket, request, 1_040)
        .unwrap();

    let error = member
        .app
        .scoped_rooms()
        .cancel_invite(member.device(), room_id, other_invite_operation_id, 1_050)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::InvitePermissionDenied)
        ),
        "expected InvitePermissionDenied, got {error:?}"
    );
}

/// ADR 0055 plan slice S19: a second cancellation of the same invite is a
/// caller error, not a silent no-op -- `authorize_target_invite_cancelled`
/// itself refuses it, named precisely rather than folded into success.
#[test]
fn cancelling_already_cancelled_invite_is_refused() {
    let owner = TestAccount::create("s19-owner-3");
    let member = TestAccount::create("s19-member-3");
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    let invite_operation_id = ticket.invite_operation.unsigned.operation_id;

    owner
        .app
        .scoped_rooms()
        .cancel_invite(owner.device(), room_id, invite_operation_id, 1_020)
        .unwrap();

    let error = owner
        .app
        .scoped_rooms()
        .cancel_invite(owner.device(), room_id, invite_operation_id, 1_030)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::TargetInviteAlreadyCancelled)
        ),
        "expected TargetInviteAlreadyCancelled, got {error:?}"
    );
}

/// ADR 0055 plan slice S19: an invite already consumed by
/// `TARGET_INVITE_ACCEPTED` cannot be cancelled out from under the new
/// member -- `authorize_target_invite_cancelled`'s own
/// `TargetInviteAlreadyAccepted` check, the mirror image of the check
/// `authorize_target_invite_accepted` makes to refuse accepting an invite
/// this device already cancelled.
#[test]
fn cancelling_already_accepted_invite_is_refused() {
    let owner = TestAccount::create("s19-owner-4");
    let member = TestAccount::create("s19-member-4");
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    let invite_operation_id = ticket.invite_operation.unsigned.operation_id;

    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty());
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .unwrap();

    // Owner must admit member's own acceptance locally before its state
    // reflects the invite as accepted.
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert_eq!(report.admitted, vec![accept_op.unsigned.operation_id]);

    let error = owner
        .app
        .scoped_rooms()
        .cancel_invite(owner.device(), room_id, invite_operation_id, 1_040)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::TargetInviteAlreadyAccepted)
        ),
        "expected TargetInviteAlreadyAccepted, got {error:?}"
    );
}

/// ADR 0055 plan slice S19: an `invite_operation_id` this device's own
/// local Space state has never heard of is refused with
/// `ScopedRoomError::InviteNotFound`, caught before anything is authored --
/// never the generic `Pending` the S3 reducer would otherwise answer for an
/// operation ID it cannot resolve at all. See that variant's own doc
/// comment for why this one case needed a new `ScopedRoomError` variant.
#[test]
fn cancelling_unknown_invite_is_refused() {
    let owner = TestAccount::create("s19-owner-5");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let bogus_invite_operation_id = RoomOperationId::from_bytes([9; 32]);

    let error = owner
        .app
        .scoped_rooms()
        .cancel_invite(owner.device(), room_id, bogus_invite_operation_id, 1_010)
        .unwrap_err();
    assert!(
        matches!(error, ScopedRoomError::InviteNotFound { .. }),
        "expected InviteNotFound, got {error:?}"
    );
}

/// ADR 0055 plan slice S19/S18: `cancel_invite` publishes exactly the scope
/// it chose (`Space`) and nothing else, the same per-action subscription
/// pattern `invite_and_accept_join_publish_expected_scopes` above already
/// uses for `invite` and `accept_join`.
#[test]
fn cancel_invite_publishes_expected_scope() {
    let owner = TestAccount::create("s19-owner-6");
    let member = TestAccount::create("s19-member-6");
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    let invite_operation_id = ticket.invite_operation.unsigned.operation_id;

    let mut invalidations = owner.app.subscribe_state_invalidations();
    owner
        .app
        .scoped_rooms()
        .cancel_invite(owner.device(), room_id, invite_operation_id, 1_020)
        .unwrap();
    let cancelled = invalidations
        .try_recv()
        .expect("cancel_invite invalidation");
    assert_eq!(cancelled.account_id, owner_account);
    assert_eq!(
        cancelled.scopes.as_ref(),
        &[StateInvalidationScope::Space { room_id }]
    );
    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn member_cannot_create_channel() {
    let owner = TestAccount::create("s6-owner-3");
    let member = TestAccount::create("s6-member-3");
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty());

    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .unwrap();

    let error = member
        .app
        .scoped_rooms()
        .create_channel(member.device(), room_id, "member-channel", 1_040)
        .unwrap_err();
    assert!(matches!(
        error,
        ScopedRoomError::Rejected(ScopedRejectReason::ChannelCreatePermissionDenied)
    ));
}

/// Hostile audit review of land/c2 (B1.3): a member's device creating channels never runs
/// into its creation bucket: about to fill it, the client first signs a
/// `CREATION_BUCKET_OPENED` record of its own Space chain in the same batch, so every channel
/// it created takes effect. GOV-05: that record opens a bucket only over another account's
/// record its previous one had not seen (here one owner invite); in a Space where nobody else
/// signs anything, a full bucket is refused before signing, as the rate is.
#[test]
fn a_member_creating_past_a_burst_keeps_every_channel() {
    use hub_room::GovernanceView as _;
    let owner = TestAccount::create("b13-owner");
    let member = TestAccount::create("b13-member");
    let member_account = member.account_id();
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    for (from, to) in [(&owner, &member), (&member, &owner)] {
        to.app.scoped_rooms().register_account_authority(
            from.app
                .scoped_rooms()
                .local_account_authority(room_id)
                .unwrap(),
        );
    }
    let everyone = super::governance::state(&owner.app, room_id)
        .unwrap()
        .everyone_permissions()
        .standing
        .union(hub_core::room_permissions::RoomPermissions::MANAGE_CHANNELS);
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(owner.device(), room_id, everyone, 1_005)
        .unwrap();
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty());
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .unwrap();
    // GOV-05: a bucket opens only over another account's record the member's own newest
    // Space record had not seen: the owner's second invite, after the member's first channel
    // (whose own Space record already took the join's sign of the owner).
    member
        .app
        .scoped_rooms()
        .create_channel(member.device(), room_id, "first", 1_900)
        .unwrap();
    let _ = owner
        .app
        .scoped_rooms()
        .invite(
            owner.device(),
            room_id,
            AccountId::from_bytes([0xd1; 32]),
            1_040,
        )
        .unwrap();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(
        report.rejected.is_empty() && report.pending.is_empty(),
        "{report:?}"
    );
    let standing = super::governance::own_creation_standing(
        &member.app,
        room_id,
        member_account,
        member.device(),
        2_000,
    )
    .unwrap();
    assert!(standing.bucket_opens, "{standing:?}");
    let before = super::governance::state(&member.app, room_id)
        .unwrap()
        .channels()
        .count();
    let count = hub_core::limits::ROOM_CHANNEL_CREATION_BURST + 8;
    // Two threads at once (re-review): the room's lock serializes this device's creations, so
    // neither reads a bucket at N-1 while the other fills it.
    std::thread::scope(|scope| {
        for lane in 0..2_usize {
            let member = &member;
            scope.spawn(move || {
                for index in (lane..count).step_by(2) {
                    // Ten seconds apart: never a burst within the signed-time window.
                    let at = 2_000 + 10_000 * u64::try_from(index).unwrap();
                    member
                        .app
                        .scoped_rooms()
                        .create_channel(member.device(), room_id, &format!("c{index}"), at)
                        .unwrap();
                }
            });
        }
    });
    let state = super::governance::state(&member.app, room_id).unwrap();
    assert_eq!(state.channels().count(), before + count);
    let opened = space_ops(&member.app, room_id)
        .iter()
        .filter(|operation| {
            matches!(
                decode_room_scoped_control_action(operation),
                Ok(DecodedRoomScopedControlAction::CreationBucketOpened(_))
            )
        })
        .count();
    assert_eq!(opened, 1, "one bucket record per burst less one");
    // Quiet since: the bucket record saw the owner's invite, so the next full bucket has no
    // new sign of anyone else and the device refuses before signing.
    // The first bucket held "first" and 510 of the run; the second the last ten.
    let more = hub_core::limits::ROOM_CHANNEL_CREATION_BURST - 10;
    for index in 0..more {
        let at = 2_000 + 10_000 * u64::try_from(count + index).unwrap();
        member
            .app
            .scoped_rooms()
            .create_channel(member.device(), room_id, &format!("d{index}"), at)
            .unwrap();
    }
    let at = 2_000 + 10_000 * u64::try_from(count + more).unwrap();
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .create_channel(member.device(), room_id, "past the bucket", at),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::ChannelCreationRate
        ))
    ));
}

/// Never-brick SP-1 and hostile audit review of land/c2 (B1.3): a creation past the
/// signed-time rate is refused before anything is signed, with a typed reason, never accepted
/// here and then without effect. The Space's founder is not bucketed, but keeps the rate.
#[test]
fn a_creation_past_the_rate_is_refused_before_signing() {
    let owner = TestAccount::create("b13-rate-owner");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let before = super::governance::state(&owner.app, room_id)
        .unwrap()
        .channels()
        .count();
    let mut created = 0;
    let refused = loop {
        let at = 2_000 + u64::try_from(created).unwrap();
        match owner.app.scoped_rooms().create_channel(
            owner.device(),
            room_id,
            &format!("c{created}"),
            at,
        ) {
            Ok(_) => created += 1,
            Err(error) => break error,
        }
        assert!(
            created <= hub_core::limits::ROOM_CHANNEL_CREATION_BURST,
            "the rate never refused"
        );
    };
    assert!(matches!(
        refused,
        ScopedRoomError::Rejected(ScopedRejectReason::ChannelCreationRate)
    ));
    let state = super::governance::state(&owner.app, room_id).unwrap();
    assert_eq!(
        state.channels().count(),
        before + created,
        "every creation accepted here took effect"
    );
}

/// Re-review of fix/security-fixes: a device whose clock is behind what it already signed in the
/// Space by more than the allowed skew is refused a creation before anything is signed, never
/// handed a record every member refuses as dated before its own.
#[test]
fn a_creation_with_the_clock_far_behind_is_refused_before_signing() {
    let owner = TestAccount::create("b13-clock-owner");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 10_000_000)
        .unwrap()
        .room_id;
    let before = space_ops(&owner.app, room_id).len();
    let behind = 10_000_000 - hub_core::limits::ALLOWED_CLOCK_SKEW_MS - 1_000;
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .create_channel(owner.device(), room_id, "late", behind),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::ClockBeforeParent
        ))
    ));
    assert_eq!(
        space_ops(&owner.app, room_id).len(),
        before,
        "nothing was signed"
    );
    owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "within", 10_000_000 - 1_000)
        .expect("a clock behind by less than the skew is dated at its own newest record");
}

#[test]
fn non_member_import_is_rejected() {
    let owner = TestAccount::create("s6-owner-4");
    let outsider = TestAccount::create("s6-outsider-4");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    // S10 verifies the historical device signature before authorization
    // runs, so the outsider's own accepted account authority must be
    // registered here for the forged-grant rejection below to be reached at
    // all (an unregistered author would otherwise be pending, never
    // rejected -- owner decision 17).
    owner.app.scoped_rooms().register_account_authority(
        outsider
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    // A real, admitted incarnation that simply is not `outsider`'s own (ADR
    // 0055 plan slice S34b): the owner's.
    let owners_own_lane = channel_lane(&owner.app, room_id, channel_id, owner.account_id());
    let outsider_manifest_id = outsider
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap()
        .current_manifest()
        .manifest_id;
    let epoch_id = owner
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, channel_id)
        .unwrap()
        .expect("channel has an admitted epoch");
    let bogus = build_bogus_message(
        outsider.device(),
        room_id,
        channel_id,
        outsider.account_id(),
        outsider_manifest_id,
        owners_own_lane,
        epoch_id,
        2_000,
    );

    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![bogus.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.pending.is_empty());
    assert_eq!(report.rejected.len(), 1);
    assert_eq!(report.rejected[0].operation_id, bogus.unsigned.operation_id);
    assert_eq!(
        report.rejected[0].reason,
        admission::ScopedAdmissionRejectReason::Authorization(
            ScopedRejectReason::WriterMembershipMismatch
        )
    );
}

#[test]
fn import_out_of_order_becomes_admitted_when_dependency_arrives() {
    let owner = TestAccount::create("s6-owner-5");
    let member = TestAccount::create("s6-member-5");
    let third = TestAccount::create("s6-third-5");
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .unwrap();

    // A fresh replica of the room, registered with both accounts' authority
    // ahead of time, sees the acceptance before it has ever seen the
    // genesis/invite it transitively depends on.
    third.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    third.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let report = third
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.rejected.is_empty());
    assert_eq!(
        report
            .pending
            .iter()
            .map(|pending| pending.operation_id)
            .collect::<Vec<_>>(),
        vec![accept_op.unsigned.operation_id]
    );

    let report = third
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty());
    assert!(report.pending.is_empty());
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
}

#[test]
fn restart_preserves_scoped_room_state() {
    let owner = TestAccount::create("s6-owner-6");
    let device_id = owner.device().device_id();
    let device_generation = owner.device().generation();
    let account_id = owner.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "before restart", 1_030)
        .unwrap();
    let revision_before = owner.app.store().room_scoped_revision(room_id).unwrap();

    let owner = owner.restart(2_000);
    assert_eq!(owner.device().device_id(), device_id);
    assert_eq!(owner.device().generation(), device_generation);

    let revision_after = owner.app.store().room_scoped_revision(room_id).unwrap();
    assert_eq!(revision_after, revision_before);

    let lane = channel_lane(&owner.app, room_id, channel_id, account_id);
    let plaintext = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        account_id,
        lane,
        sent.operation_id,
        owner.device(),
    );
    assert_eq!(plaintext, Some("before restart".to_string()));

    let sent_after = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "after restart", 2_010)
        .unwrap();
    assert_ne!(sent_after.operation_id, sent.operation_id);
    assert!(owner.app.store().room_scoped_revision(room_id).unwrap() > revision_after);
}

// ADR 0055 plan slice S10 (inbound admission): `admit_batch`.

#[test]
fn batch_admits_dependent_ops_in_one_commit() {
    let owner = TestAccount::create("s10-owner-1");
    let importer = TestAccount::create("s10-importer-1");
    let owner_account = owner.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello", 1_030)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, lane);

    // Every operation this Space has ever admitted (Space, channel and
    // writer-lane scopes), concatenated in dependency order and then fully
    // reversed: the writer lane's own content ends up first, the Space
    // genesis last.
    let mut ops = space_ops(&owner.app, room_id);
    ops.extend(channel_ops(&owner.app, room_id, channel_id));
    ops.extend(
        authoring::fetch_scope_operations(owner.app.store(), writer)
            .expect("read writer lane operations"),
    );
    ops.reverse();

    assert_eq!(
        importer.app.store().room_scoped_revision(room_id).unwrap(),
        0
    );
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, ops.clone(), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(report.admitted.len(), ops.len());
    assert_eq!(
        importer.app.store().room_scoped_revision(room_id).unwrap(),
        1
    );
}

#[test]
fn forged_signature_is_rejected_and_not_stored() {
    let owner = TestAccount::create("s10-owner-2");
    let importer = TestAccount::create("s10-importer-2");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let mut forged = space_ops(&owner.app, room_id)
        .into_iter()
        .next()
        .expect("space genesis operation exists");
    let mut signature_bytes = *forged.device_signature.as_bytes();
    signature_bytes[0] ^= 0xFF;
    forged.device_signature = hub_core::wire::Ed25519Signature::from_bytes(signature_bytes);

    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![forged.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.pending.is_empty());
    assert_eq!(report.rejected.len(), 1);
    assert_eq!(
        report.rejected[0].operation_id,
        forged.unsigned.operation_id
    );
    assert!(matches!(
        report.rejected[0].reason,
        admission::ScopedAdmissionRejectReason::Signature(_)
    ));

    let scope_id =
        hub_core::room_scope::derive_room_scope_id(&authoring::space_scope(room_id)).unwrap();
    assert_eq!(
        importer
            .app
            .store()
            .room_scoped_durable_operation(scope_id, forged.unsigned.operation_id)
            .unwrap(),
        None,
        "a rejected operation must never be stored"
    );
}

#[test]
fn unknown_author_authority_is_pending_not_rejected() {
    let owner = TestAccount::create("s10-owner-3");
    let importer = TestAccount::create("s10-importer-3");
    let owner_account = owner.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let genesis_op = space_ops(&owner.app, room_id)
        .into_iter()
        .next()
        .expect("space genesis operation exists");

    // `importer` never registered owner's account authority, and owner is
    // not importer's own local account.
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![genesis_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.rejected.is_empty(), "{report:?}");
    assert_eq!(report.pending.len(), 1);
    assert_eq!(
        report.pending[0].operation_id,
        genesis_op.unsigned.operation_id
    );
    assert!(matches!(
        report.pending[0].reason,
        admission::ScopedAdmissionPendingReason::UnknownAuthorAuthority { account_id }
            if account_id == owner_account
    ));
}

/// ADR 0055 plan slice S37b, owner decision 64: an operation signed under a
/// manifest the author's registered authority lacks waits for a newer
/// authority of that account rather than being rejected.
#[test]
fn stale_author_manifest_is_pending_not_rejected() {
    let owner = TestAccount::create("s37b-owner-1");
    let importer = TestAccount::create("s37b-importer-1");
    let owner_account = owner.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    // The owner's genesis, signed again under a manifest no authority of
    // the owner's account names.
    let genesis = space_ops(&owner.app, room_id)
        .into_iter()
        .next()
        .expect("space genesis operation exists");
    let mut id_body = genesis.unsigned.id_body;
    id_body.author_manifest_id = ManifestId::from_bytes([37; 32]);
    let stale = owner
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();

    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![stale.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.rejected.is_empty(), "{report:?}");
    assert_eq!(report.pending.len(), 1);
    assert_eq!(report.pending[0].operation_id, stale.unsigned.operation_id);
    assert!(matches!(
        report.pending[0].reason,
        admission::ScopedAdmissionPendingReason::StaleAuthorAuthority { account_id }
            if account_id == owner_account
    ));
}

/// ADR 0055 plan slice S37d: `owner`'s Space genesis signed again under a
/// manifest none of its account's history held, and left pending on
/// `importer`, which holds the owner's authority; with the Space's id.
fn stale_genesis_pending(
    owner: &TestAccount,
    importer: &TestAccount,
) -> (RoomId, SignedRoomScopedOperation) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let genesis = space_ops(&owner.app, room_id)
        .into_iter()
        .next()
        .expect("space genesis operation exists");
    let mut id_body = genesis.unsigned.id_body;
    id_body.author_manifest_id = ManifestId::from_bytes([38; 32]);
    let stale = owner
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![stale.clone()], Vec::new())
        .unwrap();
    assert_eq!(report.pending.len(), 1, "{report:?}");
    (room_id, stale)
}

/// ADR 0055 plan slice S37d: an operation waiting on a newer authority of
/// its author that never comes -- its manifest is none the author's history
/// held -- is kept through a burst of judgements before the wait passed,
/// its author named for another authority round each time, and dropped with
/// a typed reason once both bounds passed; its author is asked for no more.
#[tokio::test(start_paused = true)]
async fn stale_author_manifest_is_dropped_once_both_bounds_pass() {
    let owner = TestAccount::create("s37d-stale-owner");
    let importer = TestAccount::create("s37d-stale-importer");
    let owner_account = owner.account_id();
    let (room_id, stale) = stale_genesis_pending(&owner, &importer);

    let rooms = importer.app.scoped_rooms();
    for _ in 1..admission::SCOPED_STALE_AUTHORITY_ATTEMPTS {
        assert_eq!(
            rooms.stale_authority_round(room_id).unwrap(),
            BTreeSet::from([owner_account]),
            "kept, and its author asked for again, before the wait passed"
        );
    }

    tokio::time::advance(admission::SCOPED_STALE_AUTHORITY_WAIT).await;
    let report = rooms.admit_batch(room_id, Vec::new(), Vec::new()).unwrap();
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(
        report.rejected,
        vec![admission::ScopedAdmissionRejection {
            operation_id: stale.unsigned.operation_id,
            reason: admission::ScopedAdmissionRejectReason::StaleAuthorityExpired {
                account_id: owner_account,
            },
        }]
    );
    assert!(rooms.stale_authority_round(room_id).unwrap().is_empty());
}

/// ADR 0055 plan slice S37d (C3-7): an operation dropped because its
/// author's manifest never arrived is rejected at once when it is offered
/// again while the manifest is still unknown, rather than waiting the whole
/// bound over, which a chase fetching it back would repeat forever.
#[tokio::test(start_paused = true)]
async fn an_expired_stale_operation_offered_again_is_rejected_at_once() {
    let owner = TestAccount::create("s37d-expired-owner");
    let importer = TestAccount::create("s37d-expired-importer");
    let owner_account = owner.account_id();
    let (room_id, stale) = stale_genesis_pending(&owner, &importer);
    let rooms = importer.app.scoped_rooms();
    // Advancing the paused clock also wakes a trailing admission sweep.
    // While that sweep has the room lock, stale_authority_round is a
    // read-only poll. Keep the queue waiting so this round owns expiry.
    let queues = importer.app.scoped_room_runtime.admission_queues();
    queues.hold(true);
    for _ in 1..admission::SCOPED_STALE_AUTHORITY_ATTEMPTS {
        assert_eq!(
            rooms.stale_authority_round(room_id).unwrap(),
            BTreeSet::from([owner_account])
        );
    }
    tokio::time::advance(admission::SCOPED_STALE_AUTHORITY_WAIT).await;
    assert!(rooms.stale_authority_round(room_id).unwrap().is_empty());
    queues.hold(false);

    let report = rooms
        .admit_batch(room_id, vec![stale.clone()], Vec::new())
        .unwrap();
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(
        report.rejected,
        vec![admission::ScopedAdmissionRejection {
            operation_id: stale.unsigned.operation_id,
            reason: admission::ScopedAdmissionRejectReason::StaleAuthorityExpired {
                account_id: owner_account,
            },
        }]
    );
}

/// ADR 0055 plan slice S37d (C3-3): more operations waiting on a missing
/// reference than the pending buffer holds fail no admission: the oldest
/// buffered are dropped with a typed rejection, and what waits on them with
/// them, and the whole history offered with its base admits.
#[test]
fn a_pending_overflow_drops_the_oldest_and_fails_no_admission() {
    const RENAMES: usize = 300;
    let owner = TestAccount::create("s37d-overflow-owner");
    let importer = TestAccount::create("s37d-overflow-importer");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    for index in 0..RENAMES {
        owner
            .app
            .scoped_rooms()
            .rename_space(
                owner.device(),
                room_id,
                &format!("Space {index}"),
                2_000 + index as u64,
            )
            .unwrap();
    }
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let operations = space_ops(&owner.app, room_id);
    let genesis_id = operations
        .iter()
        .find(|operation| {
            matches!(
                decode_room_scoped_control_action(operation),
                Ok(DecodedRoomScopedControlAction::SpaceCreated(_))
            )
        })
        .expect("the genesis")
        .unsigned
        .operation_id;
    let without_genesis: Vec<SignedRoomScopedOperation> = operations
        .iter()
        .filter(|operation| operation.unsigned.operation_id != genesis_id)
        .cloned()
        .collect();
    let rooms = importer.app.scoped_rooms();
    let report = rooms
        .admit_batch(room_id, without_genesis.clone(), Vec::new())
        .expect("an overflow fails no admission");
    let full = report
        .rejected
        .iter()
        .filter(|rejection| {
            rejection.reason == admission::ScopedAdmissionRejectReason::PendingBufferFull
        })
        .count();
    assert_eq!(
        full,
        without_genesis.len() - registry::MAX_PENDING_IMPORT_OPERATIONS
    );
    assert!(report.pending.len() <= registry::MAX_PENDING_IMPORT_OPERATIONS);
    assert_eq!(
        report.pending.len() + report.rejected.len(),
        without_genesis.len(),
        "every operation is either waiting or dropped: {report:?}"
    );

    let report = rooms.admit_batch(room_id, operations, Vec::new()).unwrap();
    assert!(
        report.pending.is_empty() && report.rejected.is_empty(),
        "{report:?}"
    );
    assert_eq!(report.admitted.len(), RENAMES + 1);
}

/// ADR 0055 plan slice S37d (B1): a peer that showed heads of a deep scope
/// and asks for the one operation it lacks gets that operation alone in the
/// first answer, not the scope's old history the heads already cover.
#[tokio::test]
async fn a_warm_peer_one_operation_behind_gets_it_in_the_first_answer() {
    const RENAMES: u64 = 300;
    let owner = TestAccount::create("s37d-warm-owner");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    for index in 0..RENAMES {
        owner
            .app
            .scoped_rooms()
            .rename_space(
                owner.device(),
                room_id,
                &format!("Space {index}"),
                2_000 + index,
            )
            .unwrap();
    }
    let mut chain = space_ops(&owner.app, room_id);
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let newest = chain.pop().expect("the newest rename");
    let before = chain.last().expect("the rename before it");

    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let space = authoring::space_scope(room_id);
    sync::serve_want_ops_for_test(
        &owner.app,
        room_id,
        owner.account_id(),
        &queue,
        &[(space, vec![before.unsigned.operation_id])],
        &[newest.unsigned.operation_id],
    )
    .await
    .unwrap();
    let first = frames.try_recv().expect("an answer was enqueued");
    let RoomScopedFrameKind::OpsPush { ops, .. } = first.frame.kind else {
        panic!("expected an ops push first");
    };
    let sent: Vec<RoomOperationId> = ops
        .as_slice()
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    assert_eq!(sent, vec![newest.unsigned.operation_id]);
    assert!(frames.try_recv().is_err(), "nothing else is sent");
}

/// ADR 0055 plan slice S37d: a session's anti-entropy round asks its peer
/// again for the authority of an author whose operation still waits on a
/// newer one, although the author's older authority resolves here -- which
/// used to make the round forget the author.
#[tokio::test(start_paused = true)]
async fn stale_author_is_asked_again_on_every_anti_entropy_round() {
    let owner = TestAccount::create("s37d-retry-owner");
    let importer = TestAccount::create("s37d-retry-importer");
    let owner_account = owner.account_id();
    let (room_id, _stale) = stale_genesis_pending(&owner, &importer);

    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let mut relay = sync::AuthorityRelayState::default();
    relay.attempts.insert(owner_account, 3);
    sync::retry_stale_authority_requests(&importer.app, room_id, &queue, &mut relay).unwrap();
    let asked = frames
        .try_recv()
        .expect("an authority request was enqueued");
    assert!(
        matches!(
            asked.frame.kind,
            RoomScopedFrameKind::AuthorityRequest { account_id, .. } if account_id == owner_account
        ),
        "{:?}",
        asked.frame.kind
    );
    assert!(relay.requests.contains_key(&owner_account));
    assert_eq!(relay.attempts.get(&owner_account), Some(&1));
}

/// #6: `operation` claimed for `count` invented authors, as anyone may: each
/// recomputes its id, so it passes the integrity check, and waits on an
/// authority no peer will ever bring.
fn junk_authored(
    signer: &TestAccount,
    operation: &SignedRoomScopedOperation,
    count: usize,
) -> Vec<SignedRoomScopedOperation> {
    (0..count)
        .map(|index| {
            let mut id_body = operation.unsigned.id_body.clone();
            let mut author = [0xA0; 32];
            author[..8].copy_from_slice(&(index as u64).to_be_bytes());
            id_body.author_account_id = AccountId::from_bytes(author);
            signer
                .device()
                .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                    version: WireVersion::new(),
                    operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
                    id_body,
                })
                .unwrap()
        })
        .collect()
}

/// #6: a member pushing a full buffer of operations under invented authors
/// takes at most its share of the room's pending buffer, never pushes out an
/// operation another peer brought, and never pauses the room's topic pulls,
/// which only verified entries hold back.
#[test]
fn junk_authors_from_one_peer_neither_evict_another_peers_operation_nor_pause_pulls() {
    let owner = TestAccount::create("b6-junk-owner");
    let importer = TestAccount::create("b6-junk-importer");
    let honest_peer = AccountId::from_bytes([0x11; 32]);
    let junk_peer = AccountId::from_bytes([0x22; 32]);
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room_id, "Renamed", 2_000)
        .unwrap();
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let (genesis, rename): (Vec<_>, Vec<_>) =
        space_ops(&owner.app, room_id)
            .into_iter()
            .partition(|operation| {
                matches!(
                    decode_room_scoped_control_action(operation),
                    Ok(DecodedRoomScopedControlAction::SpaceCreated(_))
                )
            });
    let rooms = importer.app.scoped_rooms();
    // A real operation, verified, waiting on the genesis the honest peer has not sent yet.
    let report = rooms
        .admit_batch_from_peer(room_id, rename.clone(), Vec::new(), honest_peer)
        .unwrap();
    assert_eq!(report.pending.len(), 1, "{report:?}");
    let real = rename[0].unsigned.operation_id;

    let junk = junk_authored(&owner, &genesis[0], registry::MAX_PENDING_IMPORT_OPERATIONS);
    let report = rooms
        .admit_batch_from_peer(room_id, junk, Vec::new(), junk_peer)
        .unwrap();
    let full = report
        .rejected
        .iter()
        .filter(|rejection| {
            rejection.reason == admission::ScopedAdmissionRejectReason::PendingBufferFull
        })
        .count();
    assert_eq!(
        full,
        registry::MAX_PENDING_IMPORT_OPERATIONS - registry::MAX_PENDING_PER_ORIGIN,
        "the junk peer keeps only its share"
    );
    let (held_real, held_junk) =
        importer
            .app
            .scoped_room_runtime
            .update_pending(room_id, |entries| {
                (
                    entries
                        .iter()
                        .any(|entry| entry.operation.unsigned.operation_id == real),
                    entries
                        .iter()
                        .filter(|entry| entry.origin == Some(junk_peer))
                        .count(),
                )
            });
    assert!(held_real, "the honest peer's operation is never pushed out");
    assert_eq!(held_junk, registry::MAX_PENDING_PER_ORIGIN);
    assert_eq!(
        sync::pending_room(&importer.app, room_id),
        registry::MAX_PENDING_IMPORT_OPERATIONS - 1,
        "only the verified operation holds the pulls back"
    );

    // The genesis arrives: the real operation admits.
    let report = rooms
        .admit_batch_from_peer(room_id, genesis, Vec::new(), honest_peer)
        .unwrap();
    assert!(report.admitted.contains(&real), "{report:?}");
}

/// #6: an operation under an author whose authority never arrives waits as
/// one under a stale manifest does, and is dropped once both bounds passed;
/// offered again while the authority is still unknown, it is dropped at once.
#[tokio::test(start_paused = true)]
async fn an_unknown_author_operation_expires_like_a_stale_one() {
    let owner = TestAccount::create("b6-unknown-owner");
    let importer = TestAccount::create("b6-unknown-importer");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let genesis = space_ops(&owner.app, room_id)
        .into_iter()
        .next()
        .expect("space genesis operation exists");
    let junk = junk_authored(&owner, &genesis, 1).remove(0);
    let author = junk.unsigned.id_body.author_account_id;
    let rooms = importer.app.scoped_rooms();
    let report = rooms
        .admit_batch(room_id, vec![junk.clone()], Vec::new())
        .unwrap();
    assert!(
        matches!(
            report.pending.as_slice(),
            [admission::ScopedAdmissionPending {
                reason: admission::ScopedAdmissionPendingReason::UnknownAuthorAuthority { .. },
                ..
            }]
        ),
        "{report:?}"
    );
    for _ in 1..admission::SCOPED_STALE_AUTHORITY_ATTEMPTS {
        assert_eq!(
            rooms.stale_authority_round(room_id).unwrap(),
            BTreeSet::from([author]),
            "kept, and its author asked for, before the wait passed"
        );
    }
    tokio::time::advance(admission::SCOPED_STALE_AUTHORITY_WAIT).await;
    let report = rooms.admit_batch(room_id, Vec::new(), Vec::new()).unwrap();
    let expired = vec![admission::ScopedAdmissionRejection {
        operation_id: junk.unsigned.operation_id,
        reason: admission::ScopedAdmissionRejectReason::StaleAuthorityExpired {
            account_id: author,
        },
    }];
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(report.rejected, expired);
    assert!(rooms.stale_authority_round(room_id).unwrap().is_empty());

    let report = rooms.admit_batch(room_id, vec![junk], Vec::new()).unwrap();
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(report.rejected, expired);
}

/// #6: the authors the pending buffer waits on take this session's few
/// request slots in turns, a member of the room first: ids no member holds
/// never keep it waiting, and each of them is asked in its turn.
#[test]
fn a_member_author_is_never_starved_by_invented_ones() {
    let owner = TestAccount::create("b6-turns-owner");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let slots = hub_core::limits::ROOM_SCOPED_SESSION_AUTHORITY_REQUESTS_PER_SESSION;
    let member = owner.account_id();
    let invented: Vec<AccountId> = (0..2 * (slots - 1))
        .map(|index| AccountId::from_bytes([u8::try_from(index + 1).unwrap(); 32]))
        .filter(|account| *account != member)
        .collect();
    assert_eq!(invented.len(), 2 * (slots - 1));
    let mut accounts = invented.clone();
    accounts.push(member);
    let (queue, _frames) = sync::WriterQueue::new_for_test();
    let mut relay = sync::AuthorityRelayState::default();
    sync::request_authorities(&owner.app, room_id, &queue, accounts.clone(), &mut relay).unwrap();
    assert!(
        relay.requests.contains_key(&member),
        "the member goes first"
    );
    assert_eq!(relay.requests.len(), slots);
    let first: BTreeSet<AccountId> = relay.requests.keys().copied().collect();

    // The next round, once the slots freed, asks the ones not asked yet.
    relay.requests.clear();
    sync::request_authorities(&owner.app, room_id, &queue, accounts, &mut relay).unwrap();
    assert!(relay.requests.contains_key(&member));
    let second: BTreeSet<AccountId> = relay.requests.keys().copied().collect();
    let asked: BTreeSet<AccountId> = first
        .union(&second)
        .copied()
        .filter(|account| *account != member)
        .collect();
    assert_eq!(asked.len(), invented.len(), "the invented ones take turns");
}

/// L2: a verified operation whose reference no peer ever brings leaves the
/// pending buffer once it waited past its bound, rather than holding a slot
/// and the room's pulls for good; offered again with its base, it admits.
#[tokio::test(start_paused = true)]
async fn a_verified_operation_with_a_dangling_reference_expires() {
    let owner = TestAccount::create("l2-dangling-owner");
    let importer = TestAccount::create("l2-dangling-importer");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room_id, "Renamed", 2_000)
        .unwrap();
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let operations = space_ops(&owner.app, room_id);
    let (genesis, rename): (Vec<_>, Vec<_>) = operations.into_iter().partition(|operation| {
        matches!(
            decode_room_scoped_control_action(operation),
            Ok(DecodedRoomScopedControlAction::SpaceCreated(_))
        )
    });
    let rooms = importer.app.scoped_rooms();
    let report = rooms
        .admit_batch(room_id, rename.clone(), Vec::new())
        .unwrap();
    assert_eq!(report.pending.len(), 1, "{report:?}");
    rooms.stale_authority_round(room_id).unwrap();
    assert_eq!(
        sync::pending_room(&importer.app, room_id),
        registry::MAX_PENDING_IMPORT_OPERATIONS - 1
    );

    tokio::time::advance(admission::SCOPED_PENDING_REFERENCE_WAIT).await;
    rooms.stale_authority_round(room_id).unwrap();
    assert_eq!(
        sync::pending_room(&importer.app, room_id),
        registry::MAX_PENDING_IMPORT_OPERATIONS,
        "the dangling operation left the buffer"
    );

    let mut both = genesis;
    both.extend(rename.clone());
    let report = rooms.admit_batch(room_id, both, Vec::new()).unwrap();
    assert!(
        report.admitted.contains(&rename[0].unsigned.operation_id),
        "{report:?}"
    );
}

/// H2 (governance scopes): sibling governance records, each a new head of the
/// Space scope, are refused one by one past the scope's head bound -- the
/// largest ids first, whatever the order -- and never fail the admission.
#[test]
fn governance_heads_past_the_bound_are_refused_alone() {
    const BOUND: usize = 2;
    let owner = TestAccount::create("h2-gov-owner");
    let importer = TestAccount::create("h2-gov-importer");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room_id, "Renamed", 2_000)
        .unwrap();
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let (genesis, rename): (Vec<_>, Vec<_>) =
        space_ops(&owner.app, room_id)
            .into_iter()
            .partition(|operation| {
                matches!(
                    decode_room_scoped_control_action(operation),
                    Ok(DecodedRoomScopedControlAction::SpaceCreated(_))
                )
            });
    let rooms = importer.app.scoped_rooms();
    rooms.admit_batch(room_id, genesis, Vec::new()).unwrap();
    importer
        .app
        .scoped_room_runtime
        .index_knobs()
        .lower_governance_heads(BOUND);
    // The rename signed again at later times: siblings on the genesis.
    let siblings: Vec<SignedRoomScopedOperation> = (0..5u64)
        .map(|later| {
            let mut id_body = rename[0].unsigned.id_body.clone();
            id_body.created_at_ms += later;
            owner
                .device()
                .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                    version: WireVersion::new(),
                    operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
                    id_body,
                })
                .unwrap()
        })
        .collect();
    let mut ids: Vec<RoomOperationId> = siblings
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    ids.sort_unstable();
    let report = rooms
        .admit_batch(room_id, siblings, Vec::new())
        .expect("sibling heads never fail the admission");
    let refused: BTreeSet<RoomOperationId> = report
        .rejected
        .iter()
        .filter(|rejection| {
            rejection.reason == admission::ScopedAdmissionRejectReason::HostileChainCapacity
        })
        .map(|rejection| rejection.operation_id)
        .collect();
    assert_eq!(
        refused,
        ids[BOUND..].iter().copied().collect::<BTreeSet<_>>(),
        "the largest ids are refused: {report:?}"
    );
    let space =
        hub_core::room_scope::derive_room_scope_id(&authoring::space_scope(room_id)).unwrap();
    let heads = importer
        .app
        .store()
        .room_scoped_heads(space, authoring::genesis_generation_id(space).unwrap())
        .unwrap();
    assert!(heads.len() <= BOUND, "{heads:?}");
}

/// Never-brick ST-06: with the Space scope at its head bound, a batch holding
/// an honest merge -- naming the heads -- and siblings that only add heads
/// keeps the merge and refuses the siblings, whatever their ids: crowding the
/// scope never gets an honest record refused in its place.
#[test]
fn an_honest_merge_is_kept_over_crowding_siblings() {
    const BOUND: usize = 2;
    let owner = TestAccount::create("st06-owner");
    let importer = TestAccount::create("st06-importer");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room_id, "Renamed", 2_000)
        .unwrap();
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let (genesis, rename): (Vec<_>, Vec<_>) =
        space_ops(&owner.app, room_id)
            .into_iter()
            .partition(|operation| {
                matches!(
                    decode_room_scoped_control_action(operation),
                    Ok(DecodedRoomScopedControlAction::SpaceCreated(_))
                )
            });
    let rooms = importer.app.scoped_rooms();
    rooms.admit_batch(room_id, genesis, Vec::new()).unwrap();
    importer
        .app
        .scoped_room_runtime
        .index_knobs()
        .lower_governance_heads(BOUND);
    let sign = |id_body: RoomScopedOperationIdBody| {
        owner
            .device()
            .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    };
    let sibling = |later: u64| {
        let mut id_body = rename[0].unsigned.id_body.clone();
        id_body.created_at_ms += later;
        sign(id_body)
    };
    let heads: Vec<SignedRoomScopedOperation> = (0..2).map(sibling).collect();
    rooms
        .admit_batch(room_id, heads.clone(), Vec::new())
        .unwrap();
    let crowding: Vec<SignedRoomScopedOperation> = (10..30).map(sibling).collect();
    let crowding_top = crowding
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .max()
        .unwrap();
    // The merge is signed at the first time its id is the largest of the batch's
    // new heads: the record a largest-id-first refusal would take.
    let merge = (100..)
        .map(|later| {
            let mut merge_body = rename[0].unsigned.id_body.clone();
            merge_body.author_seq += 1;
            merge_body.created_at_ms += later;
            merge_body.previous_operation_id = Some(heads[0].unsigned.operation_id);
            merge_body.causal_parents =
                hub_core::bounded::BoundedVec::new(vec![heads[1].unsigned.operation_id]).unwrap();
            sign(merge_body)
        })
        .find(|merge| merge.unsigned.operation_id > crowding_top)
        .unwrap();
    let mut batch = crowding.clone();
    batch.push(merge.clone());
    let report = rooms
        .admit_batch(room_id, batch, Vec::new())
        .expect("crowding heads never fail the admission");
    let refused: BTreeSet<RoomOperationId> = report
        .rejected
        .iter()
        .filter(|rejection| {
            rejection.reason == admission::ScopedAdmissionRejectReason::HostileChainCapacity
        })
        .map(|rejection| rejection.operation_id)
        .collect();
    assert!(
        !refused.contains(&merge.unsigned.operation_id),
        "{report:?}"
    );
    let space =
        hub_core::room_scope::derive_room_scope_id(&authoring::space_scope(room_id)).unwrap();
    let stored = importer
        .app
        .store()
        .room_scoped_heads(space, authoring::genesis_generation_id(space).unwrap())
        .unwrap();
    assert!(stored.len() <= BOUND, "{stored:?}");
    assert!(stored.contains(&merge.unsigned.operation_id), "{stored:?}");
}

/// Never-brick SP-1 and the rules-version bump: a channel creation dated
/// before what it names -- the Space's genesis, its owner's authority -- is
/// refused and never stored, so a later pull brings it again and the build
/// then running judges it afresh under its own rules (what a
/// `GOVERNANCE_RULES_VERSION` change relies on); the honest creation is
/// admitted.
#[test]
fn a_backdated_channel_creation_is_refused_unstored_and_judged_again() {
    let owner = TestAccount::create("sp1-backdated-owner");
    let importer = TestAccount::create("sp1-backdated-importer");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 10_000_000)
        .unwrap()
        .room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 10_000_010)
        .unwrap();
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let rooms = importer.app.scoped_rooms();
    rooms
        .admit_batch(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    let creation = channel_ops(&owner.app, room_id, channel_id)
        .into_iter()
        .find(|operation| {
            matches!(
                decode_room_scoped_control_action(operation),
                Ok(DecodedRoomScopedControlAction::ChannelCreated(_))
            )
        })
        .expect("the channel's creation");
    let mut id_body = creation.unsigned.id_body.clone();
    id_body.created_at_ms = 1_000;
    let backdated = owner
        .device()
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let backdated_id = backdated.unsigned.operation_id;
    for _ in 0..2 {
        let report = rooms
            .admit_batch(room_id, vec![backdated.clone()], Vec::new())
            .unwrap();
        assert!(
            report
                .rejected
                .iter()
                .any(|rejection| rejection.operation_id == backdated_id),
            "{report:?}"
        );
        assert!(
            channel_ops(&importer.app, room_id, channel_id).is_empty(),
            "a refused record is never stored"
        );
    }
    let report = rooms
        .admit_batch(room_id, vec![creation.clone()], Vec::new())
        .unwrap();
    assert!(
        report.admitted.contains(&creation.unsigned.operation_id),
        "{report:?}"
    );
}

/// S3: a Space scope with 40 heads is still written in: the next record
/// names the 32 smallest heads, so 8 old heads remain beside the new one.
#[test]
fn a_scope_with_forty_heads_is_written_in_and_loses_heads() {
    const JOINERS: usize = 40;
    let owner = TestAccount::create("s3-forty-owner");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let mut members = Vec::with_capacity(JOINERS);
    for index in 0..JOINERS {
        members.push(TestAccount::create(&format!("s3-forty-{index}")));
    }
    let mut tickets = Vec::with_capacity(JOINERS);
    for member in &members {
        let member_account = member.account_id();
        owner.app.scoped_rooms().register_account_authority(
            member
                .app
                .scoped_rooms()
                .local_account_authority(room_id)
                .unwrap(),
        );
        tickets.push(
            owner
                .app
                .scoped_rooms()
                .invite(owner.device(), room_id, member_account, 2_000)
                .unwrap(),
        );
    }
    // Every acceptance sees the same completed invite batch as its heads.
    let snapshot = space_ops(&owner.app, room_id);
    let owner_authority = owner
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let mut acceptances = Vec::with_capacity(JOINERS);
    for (member, ticket) in members.iter().zip(&tickets) {
        member
            .app
            .scoped_rooms()
            .register_account_authority(owner_authority.clone());
        let report = member
            .app
            .scoped_rooms()
            .import_operations(room_id, snapshot.clone(), Vec::new())
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
        let request = member
            .app
            .scoped_rooms()
            .request_join(member.device(), ticket, 2_010)
            .unwrap();
        acceptances.push(
            member
                .app
                .scoped_rooms()
                .accept_join(member.device(), ticket, request, 2_020)
                .unwrap(),
        );
    }
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, acceptances, Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    let space =
        hub_core::room_scope::derive_room_scope_id(&authoring::space_scope(room_id)).unwrap();
    let generation = authoring::genesis_generation_id(space).unwrap();
    let heads = owner
        .app
        .store()
        .room_scoped_heads(space, generation)
        .unwrap();
    assert_eq!(heads.len(), JOINERS, "{heads:?}");

    let renamed = owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room_id, "Renamed", 3_000)
        .unwrap();
    let renamed = owner
        .app
        .store()
        .room_scoped_durable_operation(space, renamed)
        .unwrap()
        .expect("the rename is stored");
    assert_eq!(
        renamed.unsigned.id_body.causal_parents.as_slice().len(),
        hub_core::limits::ROOM_OPERATION_CAUSAL_PARENTS
    );
    let heads = owner
        .app
        .store()
        .room_scoped_heads(space, generation)
        .unwrap();
    assert_eq!(heads.len(), JOINERS - 32 + 1, "{heads:?}");
}

/// B4: a received role record publishes the Space's roles scope. S1: until
/// the desktop consumes that part, the whole Space is published beside it.
#[test]
fn an_admitted_role_record_publishes_the_roles_scope_and_the_space() {
    let owner = TestAccount::create("b4-roles-owner");
    let importer = TestAccount::create("b4-roles-importer");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let genesis = space_ops(&owner.app, room_id);
    let rooms = importer.app.scoped_rooms();
    rooms
        .admit_batch(room_id, genesis.clone(), Vec::new())
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            "Helpers",
            hub_core::room_permissions::RoomPermissions::MANAGE_SPACE,
            Default::default(),
            2_000,
        )
        .unwrap();
    let held: BTreeSet<RoomOperationId> = genesis
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let role: Vec<SignedRoomScopedOperation> = space_ops(&owner.app, room_id)
        .into_iter()
        .filter(|operation| !held.contains(&operation.unsigned.operation_id))
        .collect();
    let mut invalidations = importer.app.subscribe_state_invalidations();
    let report = rooms.admit_batch(room_id, role, Vec::new()).unwrap();
    assert!(!report.admitted.is_empty(), "{report:?}");
    let mut scopes = Vec::new();
    while let Ok(event) = invalidations.try_recv() {
        scopes.extend(event.scopes.as_ref().iter().copied());
    }
    assert!(
        scopes.contains(&StateInvalidationScope::SpaceRoles { room_id }),
        "{scopes:?}"
    );
    assert!(
        scopes.contains(&StateInvalidationScope::Space { room_id }),
        "{scopes:?}"
    );
}

#[test]
fn missing_previous_is_pending_then_admitted() {
    let owner = TestAccount::create("s10-owner-4");
    let importer = TestAccount::create("s10-importer-4");
    let owner_account = owner.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let first = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "first", 1_030)
        .unwrap();
    let second = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "second", 1_040)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    // Bring the importer up to date on everything except the writer lane's
    // own content, so only the direct `previous_operation_id` chain is at
    // stake below.
    importer
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    importer
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .unwrap();

    let lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, lane);
    let writer_ops = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read writer lane operations");
    let second_op = writer_ops
        .iter()
        .find(|op| op.unsigned.operation_id == second.operation_id)
        .cloned()
        .expect("second message operation exists");
    // Everything the lane holds before the second message: its `OPENED`,
    // the channel's sealed key (ADR 0055 plan slice S46a) and the first
    // message.
    let earlier: Vec<SignedRoomScopedOperation> = writer_ops
        .iter()
        .filter(|op| op.unsigned.operation_id != second.operation_id)
        .cloned()
        .collect();
    assert!(
        earlier
            .iter()
            .any(|op| op.unsigned.operation_id == first.operation_id)
    );

    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![second_op.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.rejected.is_empty(), "{report:?}");
    assert_eq!(report.pending.len(), 1);
    assert_eq!(
        report.pending[0].operation_id,
        second_op.unsigned.operation_id
    );
    assert!(matches!(
        report.pending[0].reason,
        admission::ScopedAdmissionPendingReason::MissingReference { .. }
    ));

    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, earlier, Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    assert!(report.admitted.contains(&second_op.unsigned.operation_id));
}

#[test]
fn duplicate_batch_is_idempotent() {
    let owner = TestAccount::create("s10-owner-5");
    let importer = TestAccount::create("s10-importer-5");
    let owner_account = owner.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello", 1_030)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, lane);
    let writer_ops = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read writer lane operations");
    let message_op = writer_ops
        .iter()
        .find(|op| op.unsigned.operation_id == sent.operation_id)
        .cloned()
        .expect("message operation exists");
    let publication = hub_core::channel_publication::decode_scoped_channel_publication(&message_op)
        .expect("decode channel publication");
    let object_id =
        hub_core::channel_object::derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object commitment digest");
    let object = owner
        .app
        .store()
        .room_scoped_object(object_id)
        .expect("read channel object")
        .expect("channel object is durable");

    let state = governance::state(&owner.app, room_id).expect("read the Space's governance");
    let epoch = state
        .channel_key_epoch(channel_id)
        .expect("channel has an admitted epoch");
    let epoch_id =
        derive_channel_key_epoch_id(&epoch.epoch_id_body).expect("derive channel key epoch id");

    // ADR 0055 plan slice S46a: `writer_ops` already carries owner's own
    // `KEYS_SEALED` beside its lane's `OPENED` and message -- an epoch key
    // grant is no separate batch item admitted alongside operations, it
    // *is* one.
    let mut ops = space_ops(&owner.app, room_id);
    ops.extend(channel_ops(&owner.app, room_id, channel_id));
    ops.extend(writer_ops);

    let first = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, ops.clone(), vec![object.clone()])
        .unwrap();
    assert!(first.rejected.is_empty(), "{first:?}");
    assert!(first.pending.is_empty(), "{first:?}");
    let revision_after_first = importer.app.store().room_scoped_revision(room_id).unwrap();
    assert!(revision_after_first > 0);
    let imported_state =
        governance::state(&importer.app, room_id).expect("read the importer's governance");
    // Kick cost 1b: another account's key is indexed by its seal's holder row.
    let device = owner.device().device_id();
    assert!(
        index::counted_key_holders(importer.app.store(), &imported_state, epoch_id)
            .expect("read the importer's sealed keys")
            .iter()
            .any(|(_, held, _)| *held == device),
        "the epoch key grant must be durably admitted alongside the operations"
    );

    let second = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, ops, vec![object])
        .unwrap();
    assert!(second.rejected.is_empty(), "{second:?}");
    assert!(second.pending.is_empty(), "{second:?}");

    let mut first_admitted = first.admitted.clone();
    first_admitted.sort_unstable();
    let mut second_admitted = second.admitted.clone();
    second_admitted.sort_unstable();
    assert_eq!(second_admitted, first_admitted);
    assert_eq!(
        importer.app.store().room_scoped_revision(room_id).unwrap(),
        revision_after_first,
        "resending the exact same batch must not bump the revision again"
    );
}

/// ADR 0055 plan slice S18: an inbound admission batch publishes once per
/// affected room/channel, de-duplicated -- never once per operation. Owner
/// authors a Space with two channels and sends messages into both (each
/// channel accumulates `CHANNEL_CREATED`, the owner's own and everyone's
/// `CHANNEL_ACCESS_GRANTED`, its creation's `CHANNEL_PLACEMENT_SET` (test
/// round 1, backlog item D) and `CHANNEL_KEY_EPOCH`, and in the owner's lane
/// its `WRITER_LANE_CONTROL` OPENED and `KEYS_SEALED` and one or two
/// `MESSAGE` operations -- seventeen operations touching a channel, plus
/// one `SPACE_CREATED` that touches none, eighteen in total), all admitted
/// by a fresh `importer` account in exactly one `admit_batch` call. If this
/// published once per operation, this receiver would see eighteen events; it
/// sees exactly two: one for the Space list, whose channel count the two
/// channels' creation changes (ADR 0055 plan slice S41c), and one naming
/// exactly the two channels those seventeen operations actually touched.
#[test]
fn admission_batch_publishes_once_per_affected_channel_deduplicated() {
    let owner = TestAccount::create("s18-owner-3");
    let importer = TestAccount::create("s18-importer-3");
    let owner_account = owner.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_a = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    let channel_b = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "random", 1_020)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_a, 1_030)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_b, 1_040)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_a, "hi a", 1_050)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_a, "hi a again", 1_060)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_b, "hi b", 1_070)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let lane_a = channel_lane(&owner.app, room_id, channel_a, owner_account);
    let lane_b = channel_lane(&owner.app, room_id, channel_b, owner_account);
    let writer_a = authoring::writer_scope(room_id, channel_a, owner_account, lane_a);
    let writer_b = authoring::writer_scope(room_id, channel_b, owner_account, lane_b);

    let mut ops = space_ops(&owner.app, room_id);
    ops.extend(channel_ops(&owner.app, room_id, channel_a));
    ops.extend(channel_ops(&owner.app, room_id, channel_b));
    ops.extend(
        authoring::fetch_scope_operations(owner.app.store(), writer_a)
            .expect("read channel a writer lane operations"),
    );
    ops.extend(
        authoring::fetch_scope_operations(owner.app.store(), writer_b)
            .expect("read channel b writer lane operations"),
    );
    // Two channels each gained the owner's sealed epoch keys in its lane (ADR
    // 0055 plan slice S46a), a grant to everyone (plan slice S34d) and its
    // creation's placement (test round 1, backlog item D): 1 + 2 * 5 in the
    // Space and channel scopes, 4 + 3 in the two lanes (OPENED, KEYS_SEALED
    // and two or one messages) = 18.
    assert_eq!(ops.len(), 18);

    let mut invalidations = importer.app.subscribe_state_invalidations();
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, ops, Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    assert_eq!(report.admitted.len(), 18);

    let listed = invalidations.try_recv().expect("space list invalidation");
    assert_eq!(
        listed.scopes.as_ref(),
        &[
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::SpaceDashboard { room_id }
        ]
    );
    // B4 splits the Space-scope record's publish from the channels' own:
    // one Space event, then one event naming each affected channel once.
    let space = invalidations.try_recv().expect("space invalidation");
    assert_eq!(
        space.scopes.as_ref(),
        &[StateInvalidationScope::Space { room_id }]
    );
    let invalidation = invalidations.try_recv().expect("admission invalidation");
    assert_eq!(invalidation.account_id, importer.account_id());
    let mut expected_channel_ids = vec![channel_a, channel_b];
    expected_channel_ids.sort_unstable();
    let expected_scopes: Vec<_> = expected_channel_ids
        .into_iter()
        .map(|channel_id| StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        })
        .collect();
    assert_eq!(invalidation.scopes.as_ref(), expected_scopes.as_slice());

    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));
}

/// ADR 0055 plan slice S18: an admission batch that admits nothing (every
/// operation is already durably admitted) publishes no invalidation at all.
/// The first `admit_batch` call genuinely admits the Space and channel; the
/// subscription only starts afterwards, so the second, all-duplicate call
/// is the only one this receiver could possibly report on.
#[test]
fn admission_that_admits_nothing_publishes_no_invalidation() {
    let owner = TestAccount::create("s18-owner-4");
    let importer = TestAccount::create("s18-importer-4");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let mut ops = space_ops(&owner.app, room_id);
    ops.extend(channel_ops(&owner.app, room_id, channel_id));

    let first = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, ops.clone(), Vec::new())
        .unwrap();
    assert!(first.rejected.is_empty(), "{first:?}");
    assert!(first.pending.is_empty(), "{first:?}");
    assert!(!first.admitted.is_empty());

    let mut invalidations = importer.app.subscribe_state_invalidations();
    let second = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, ops, Vec::new())
        .unwrap();
    assert!(second.rejected.is_empty(), "{second:?}");
    assert!(second.pending.is_empty(), "{second:?}");
    assert_eq!(second.admitted.len(), first.admitted.len());

    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));
}

/// MC3 F1-d: admitting a peer's writer-lane content -- its lane's opening,
/// its key seals and a message -- names the channel alone, never the Space:
/// nothing the Space scope stands for (members, roles, moderation, the
/// channels themselves) changed. The Space and channel records are admitted
/// first, before the subscription, so the one event checked is the
/// content's.
#[test]
fn message_admission_publishes_its_channel_scope_only() {
    let owner = TestAccount::create("mc3-owner-1");
    let importer = TestAccount::create("mc3-importer-1");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello", 1_030)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let mut structure = space_ops(&owner.app, room_id);
    structure.extend(channel_ops(&owner.app, room_id, channel_id));
    let founded = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, structure, Vec::new())
        .unwrap();
    assert!(founded.rejected.is_empty(), "{founded:?}");
    assert!(founded.pending.is_empty(), "{founded:?}");

    let lane = channel_lane(&owner.app, room_id, channel_id, owner.account_id());
    let writer = authoring::writer_scope(room_id, channel_id, owner.account_id(), lane);
    let content = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read the owner's writer lane operations");
    assert!(!content.is_empty());

    let mut invalidations = importer.app.subscribe_state_invalidations();
    let admitted = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, content, Vec::new())
        .unwrap();
    assert!(admitted.rejected.is_empty(), "{admitted:?}");
    assert!(admitted.pending.is_empty(), "{admitted:?}");

    let invalidation = invalidations.try_recv().expect("admission invalidation");
    assert_eq!(invalidation.account_id, importer.account_id());
    assert_eq!(
        invalidation.scopes.as_ref(),
        &[StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        }]
    );
    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));
}

/// MC3 F1-d: a channel record -- here a rename, in the channel's own scope
/// -- still names the Space beside its channel, since the channels are part
/// of what the Space scope stands for.
#[test]
fn channel_record_admission_still_names_the_space() {
    let owner = TestAccount::create("mc3-owner-2");
    let importer = TestAccount::create("mc3-importer-2");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let mut structure = space_ops(&owner.app, room_id);
    structure.extend(channel_ops(&owner.app, room_id, channel_id));
    let founded = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, structure, Vec::new())
        .unwrap();
    assert!(founded.rejected.is_empty(), "{founded:?}");
    assert!(founded.pending.is_empty(), "{founded:?}");

    owner
        .app
        .scoped_rooms()
        .update_channel(
            owner.device(),
            room_id,
            channel_id,
            Some("renamed"),
            None,
            None,
            1_020,
        )
        .unwrap();
    let renamed_ops = channel_ops(&owner.app, room_id, channel_id);
    let mut invalidations = importer.app.subscribe_state_invalidations();
    let renamed = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, renamed_ops, Vec::new())
        .unwrap();
    assert!(renamed.rejected.is_empty(), "{renamed:?}");
    assert!(renamed.pending.is_empty(), "{renamed:?}");

    let mut named = Vec::new();
    while let Ok(invalidation) = invalidations.try_recv() {
        named.extend(invalidation.scopes.as_ref().iter().copied());
    }
    assert!(
        named.contains(&StateInvalidationScope::Space { room_id }),
        "{named:?}"
    );
    assert!(
        named.contains(&StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        }),
        "{named:?}"
    );
}

/// ADR 0055 plan slices S27b2 and S46a: a sealed epoch key never travels as
/// a detached carrier a store can simply decline to keep for an epoch it
/// has not admitted yet -- it is an ordinary writer-lane `KEYS_SEALED`, so
/// delivering it ahead of what it rests on (here, the Space, the lane's
/// `OPENED` and the `CHANNEL_KEY_EPOCH` announcement it seals) is `Pending`
/// on a missing reference exactly like any other operation, never silently
/// dropped the way the retired detached-grant path treated an unadmitted
/// announcement.
#[test]
fn keys_sealed_before_what_it_rests_on_is_pending() {
    let owner = TestAccount::create("s27b2-owner-1");
    let importer = TestAccount::create("s27b2-importer-1");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let lane = channel_lane(&owner.app, room_id, channel_id, owner.account_id());
    let writer = authoring::writer_scope(room_id, channel_id, owner.account_id(), lane);
    let sealed_op = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read the owner's writer lane")
        .into_iter()
        .find(|operation| decode_room_scoped_writer_keys_sealed(operation).is_ok())
        .expect("create_channel seals the owner's own epoch key in its lane");
    let sealed_operation_id = sealed_op.unsigned.operation_id;

    // Admit only the sealed operation, deliberately omitting every operation
    // it depends on (the Space, the lane's `OPENED`, the `CHANNEL_KEY_EPOCH`
    // announcement it seals).
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![sealed_op], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty(), "{report:?}");
    assert!(report.rejected.is_empty(), "{report:?}");
    assert_eq!(report.pending.len(), 1, "{report:?}");
    assert_eq!(report.pending[0].operation_id, sealed_operation_id);
    assert!(
        matches!(
            report.pending[0].reason,
            admission::ScopedAdmissionPendingReason::MissingReference { .. }
        ),
        "{report:?}"
    );
}

/// Regression test for the S11b1 pending-buffer fix: a `MESSAGE` operation
/// pushed together with its own channel object, but *before* its writer
/// lane's own `OPENED` operation, must not lose that object just because it
/// could not be committed on the round that first saw it. `admit_batch`'s
/// pending buffer must carry it forward and commit it once the missing
/// `OPENED` reference finally arrives on a later round that resupplies only
/// the operation itself -- exactly the shape a real "chase"
/// `WantOps`/`OpsPush` round takes (see `super::sync`'s own module doc),
/// which never re-sends an object it already sent once. (K2b: the object is
/// the only companion evidence left to carry forward this way -- a channel
/// epoch key grant is never tied to one particular pending message; see
/// `admission`'s own module doc.)
#[test]
fn pending_message_keeps_object_until_admitted() {
    let owner = TestAccount::create("s10-owner-6");
    let importer = TestAccount::create("s10-importer-6");
    let owner_account = owner.account_id();
    let importer_account = importer.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        importer
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, importer_account, 1_020)
        .unwrap();
    let report = importer
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");

    let request = importer
        .app
        .scoped_rooms()
        .request_join(importer.device(), &ticket, 1_030)
        .unwrap();
    let accept_op = importer
        .app
        .scoped_rooms()
        .accept_join(importer.device(), &ticket, request, 1_040)
        .unwrap();
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();
    assert_eq!(report.admitted, vec![accept_op.unsigned.operation_id]);

    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: importer_account,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_050,
        )
        .unwrap();

    // `importer` learns the Space and the channel (so the message's own
    // authority resolves), but never learns anything about the writer lane
    // -- this test drives that scope's own admission directly, out of
    // causal order, through `admit_batch`.
    let report = importer
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_060)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello pending", 1_070)
        .unwrap();

    let lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, lane);
    let lane_ops = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read writer lane operations");
    let message_op = lane_ops
        .iter()
        .find(|op| op.unsigned.operation_id == sent.operation_id)
        .cloned()
        .expect("message operation exists");
    // What the lane holds before the message: its `OPENED` and the keys it
    // sealed, the importer's among them (ADR 0055 plan slice S46a).
    let preceding: Vec<SignedRoomScopedOperation> = lane_ops
        .iter()
        .filter(|op| op.unsigned.operation_id != sent.operation_id)
        .cloned()
        .collect();

    let publication = hub_core::channel_publication::decode_scoped_channel_publication(&message_op)
        .expect("decode channel publication");
    let object_id =
        hub_core::channel_object::derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object commitment digest");
    let object = owner
        .app
        .store()
        .room_scoped_object(object_id)
        .expect("read channel object")
        .expect("channel object is durable");

    // Round 1: push the `MESSAGE` alone, with its object, but *without* what
    // its lane holds before it. This is exactly the scenario the fix
    // targets: the message is pending on a missing reference, and the
    // object supplied alongside it must not be silently dropped just
    // because it cannot be committed yet.
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![message_op.clone()], vec![object])
        .unwrap();
    assert!(report.admitted.is_empty(), "{report:?}");
    assert!(report.rejected.is_empty(), "{report:?}");
    assert_eq!(report.pending.len(), 1);
    assert_eq!(
        report.pending[0].operation_id,
        message_op.unsigned.operation_id
    );
    assert!(matches!(
        report.pending[0].reason,
        admission::ScopedAdmissionPendingReason::MissingReference { .. }
    ));

    // Round 2: push only the lane's earlier operations -- no object, exactly
    // like a real "chase" `WantOps`/`OpsPush` round that names only the
    // missing references. The fix must resolve round 1's buffered object
    // from the pending entry itself and commit it alongside the
    // now-admitted message.
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, preceding, Vec::new())
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(report.pending.is_empty(), "{report:?}");
    assert!(report.admitted.contains(&message_op.unsigned.operation_id));

    let page = importer
        .app
        .scoped_rooms()
        .messages(
            importer.device(),
            room_id,
            channel_id,
            super::ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("importer reads messages");
    assert_eq!(page.messages.len(), 1, "{page:?}");
    assert_eq!(
        page.messages[0].content,
        super::ScopedMessageContent::Available {
            text: Some("hello pending".to_string()),
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
        }
    );
}

// ADR 0055 owner decision 20 (slice K2b): channel epoch keys instead of
// per-message key grants.

#[test]
fn channel_creation_announces_first_epoch_and_seals_it() {
    let owner = TestAccount::create("k2b-owner-1");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    let state = governance::state(&owner.app, room_id).unwrap();
    let epoch = state
        .channel_key_epoch(channel_id)
        .expect("create_channel must announce the channel's first epoch");
    assert_eq!(epoch.epoch, 1);
    let epoch_id = derive_channel_key_epoch_id(&epoch.epoch_id_body).unwrap();

    // The self-sealed grant is a `KEYS_SEALED` in the owner's own lane,
    // indexed as the key-grant rows it carries.
    let device = Some(owner.device().device_id());
    let grants = index::counted_key_grants(owner.app.store(), &state, epoch_id, device)
        .expect("read the owner's sealed keys");
    let grant = &grants
        .first()
        .expect("the owner's own device must already hold a self-sealed epoch key grant")
        .grant;
    let binding = epoch
        .audience
        .expect("a public channel binds the Space root");
    assert_eq!(grant.epoch_id, binding.epoch);
    assert_eq!(grant.audience_root, Some(binding.root_id));
    let key = owner
        .app
        .scoped_rooms()
        .resolve_channel_epoch_key(room_id, channel_id, owner.device(), epoch_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        hub_crypto::derive_channel_epoch_key_commitment(&key),
        epoch.key_commitment
    );
    assert_eq!(grant.device.device_id, owner.device().device_id());
}

#[test]
fn new_member_receives_the_current_epoch_key_and_reads_new_messages() {
    let owner = TestAccount::create("k2b-owner-2");
    let member = TestAccount::create("k2b-member-2");
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_020)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_030)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_040)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();

    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_050,
        )
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .unwrap();

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_060)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "welcome new member",
            1_070,
        )
        .unwrap();
    let owner_lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    move_message(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
        sent.operation_id,
    );

    let plaintext = open_stored_message(
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
        sent.operation_id,
        member.device(),
    );
    assert_eq!(plaintext, Some("welcome new member".to_string()));
}

#[test]
fn new_member_with_history_reads_earlier_messages() {
    let owner = TestAccount::create("k2b-owner-3");
    let member = TestAccount::create("k2b-member-3");
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    // Sent entirely before the member even exists to this room: nothing
    // about `member` is known here yet.
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "before you joined",
            1_030,
        )
        .unwrap();

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_040)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_050)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_060)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();

    // Sealing the current epoch is what lets the member decrypt a message
    // sent *before* it ever joined: this channel never rotated, so the one
    // grant this seals covers every retained message.
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_op.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_070,
        )
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .unwrap();

    let owner_lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    move_message(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
        sent.operation_id,
    );

    let plaintext = open_stored_message(
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
        sent.operation_id,
        member.device(),
    );
    assert_eq!(plaintext, Some("before you joined".to_string()));
}

/// Proves the scaling fix owner decision 20 exists for: five messages
/// authored into a channel with three authorized devices (the owner's own,
/// plus one each for two invited members) must leave exactly three stored
/// epoch key grants -- one per device -- never one per message.
#[test]
fn message_count_does_not_grow_key_grants() {
    let owner = TestAccount::create("k2b-owner-4");
    let member_a = TestAccount::create("k2b-member-4a");
    let member_b = TestAccount::create("k2b-member-4b");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    // Cross-register member_a's and member_b's own authorities with each
    // other too, not only with owner: owner's own space-scope operation
    // log is one append-only chain shared by every author, so by the time
    // member_b is invited below, that invite's own causal parent is
    // whichever operation owner most recently admitted into the scope --
    // here, member_a's own `TARGET_INVITE_ACCEPTED`. Admitting member_b's
    // invite therefore requires verifying member_a's signature too, even
    // though the two members never otherwise interact. Real production
    // resolves this through G11's account authority exchange; this test
    // stands in for it exactly the way it already stands in for owner's
    // own authority below.
    member_a.app.scoped_rooms().register_account_authority(
        member_b
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    member_b.app.scoped_rooms().register_account_authority(
        member_a
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    for (member, member_account, base_ms) in [
        (&member_a, member_a.account_id(), 1_100_u64),
        (&member_b, member_b.account_id(), 1_200_u64),
    ] {
        member.app.scoped_rooms().register_account_authority(
            owner
                .app
                .scoped_rooms()
                .local_account_authority(room_id)
                .unwrap(),
        );
        owner.app.scoped_rooms().register_account_authority(
            member
                .app
                .scoped_rooms()
                .local_account_authority(room_id)
                .unwrap(),
        );
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(owner.device(), room_id, member_account, base_ms)
            .unwrap();
        member
            .app
            .scoped_rooms()
            .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
            .unwrap();
        let request = member
            .app
            .scoped_rooms()
            .request_join(member.device(), &ticket, base_ms + 10)
            .unwrap();
        let accept_op = member
            .app
            .scoped_rooms()
            .accept_join(member.device(), &ticket, request, base_ms + 20)
            .unwrap();
        owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![accept_op.clone()], Vec::new())
            .unwrap();
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                owner.device(),
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member_account,
                    membership_operation_id: accept_op.unsigned.operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                base_ms + 30,
            )
            .unwrap();
    }

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_300)
        .unwrap();
    for (index, now_ms) in (1_310_u64..).step_by(10).take(5).enumerate() {
        owner
            .app
            .scoped_rooms()
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("message {index}"),
                now_ms,
            )
            .unwrap();
    }

    let state = governance::state(&owner.app, room_id).unwrap();
    let epoch = state.channel_key_epoch(channel_id).unwrap();
    let epoch_id = derive_channel_key_epoch_id(&epoch.epoch_id_body).unwrap();

    // ADR 0055 plan slice S46a: the grants are the key-grant rows of the
    // `KEYS_SEALED` operations in the owner's lane.
    let mut devices: Vec<DeviceId> =
        index::counted_key_grants(owner.app.store(), &state, epoch_id, None)
            .expect("read the sealed keys")
            .into_iter()
            .map(|counted| counted.target_device_id)
            .collect();
    // Holder rows are not kept in device order (kick cost B); the set is what counts.
    devices.sort_unstable();
    let mut expected = vec![
        owner.device().device_id(),
        member_a.device().device_id(),
        member_b.device().device_id(),
    ];
    expected.sort_unstable();
    assert_eq!(
        devices, expected,
        "exactly one epoch key grant per device, independent of the five messages just sent"
    );
}

/// ADR 0055 plan slices S27b2 and S46a: `grant_channel_access` commits the
/// `CHANNEL_ACCESS_GRANTED` and the new member's own sealed key, a
/// `KEYS_SEALED` in the granter's writer lane, in one atomic batch -- never
/// a later, separate delivery step. The member, after importing the channel
/// scope and the owner's lane, holds everything needed to resolve the epoch
/// key and read a message the owner sends afterwards.
#[test]
fn grant_channel_access_seals_the_members_device_in_the_same_batch() {
    let owner = TestAccount::create("s27b2-owner-2");
    let member = TestAccount::create("s27b2-member-2");
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_020)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_030)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_040)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .unwrap();

    let member_incarnation = accept_op.unsigned.operation_id;
    let owner_lane = channel_lane(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, owner_lane);
    let lane_before: BTreeSet<RoomOperationId> =
        authoring::fetch_scope_operations(owner.app.store(), writer)
            .expect("read the owner's writer lane")
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
    let access_grant_id = owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: member_incarnation,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_050,
        )
        .unwrap();

    // ADR 0055 plan slice S34b: the sealed key names the member's
    // membership incarnation, not the access grant it accompanies.
    let lane_operations = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read the owner's writer lane");
    let sealed: Vec<&SignedRoomScopedOperation> = lane_operations
        .iter()
        .filter(|operation| !lane_before.contains(&operation.unsigned.operation_id))
        .collect();
    assert_eq!(sealed.len(), 1, "the grant's batch seals once: {sealed:?}");
    let action = decode_room_scoped_writer_keys_sealed(sealed[0])
        .expect("grant_channel_access seals a KEYS_SEALED for the new grant");
    assert!(action.groups.as_slice().iter().any(|group| {
        group.target_account_id == member_account
            && group.recipient_membership_operation_id == member_incarnation
    }));
    assert!(
        channel_ops(&owner.app, room_id, channel_id)
            .iter()
            .any(|operation| operation.unsigned.operation_id == access_grant_id),
        "the access grant is committed with it"
    );

    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_060)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "hello new member",
            1_070,
        )
        .unwrap();
    move_message(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
        sent.operation_id,
    );

    let plaintext = open_stored_message(
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_lane,
        sent.operation_id,
        member.device(),
    );
    assert_eq!(plaintext, Some("hello new member".to_string()));
}

/// ADR 0055 plan slices S27b2 and S46a: this device's own epoch key is never
/// held anywhere but the process-local cache and its own durable
/// `KEYS_SEALED` in its lane -- there is no detached grant row left to fall
/// back to. A restart clears the cache
/// (`registry::ScopedRoomRuntime::channel_epoch_keys` lives only on the
/// `HubApp` instance the restart replaces), so the owner reading its own
/// message afterwards proves the key is resolved fresh from the sealed
/// operation alone.
#[test]
fn owner_resolves_epoch_key_from_sealed_operation_after_cache_clear() {
    let owner = TestAccount::create("s27b2-owner-3");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let account_id = owner.account_id();
    let lane = channel_lane(&owner.app, room_id, channel_id, account_id);
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "before restart, cache warm",
            1_030,
        )
        .unwrap();

    let owner = owner.restart(1_040);

    let plaintext = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        account_id,
        lane,
        sent.operation_id,
        owner.device(),
    );
    assert_eq!(plaintext, Some("before restart, cache warm".to_string()));
}

/// ADR 0055 plan slice S20: an owner creates a category, renames it, then
/// archives it, and each step's effect is visible in the owner's own
/// governance immediately.
#[test]
fn owner_creates_renames_and_archives_category() {
    let owner = TestAccount::create("s20-owner-1");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    let category_id = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "General", 1_010)
        .unwrap();
    let state = governance::state(&owner.app, room_id).unwrap();
    let category = state.category(category_id).expect("category admitted");
    assert_eq!(category.name.as_str(), "General");
    assert!(!category.archived);

    owner
        .app
        .scoped_rooms()
        .rename_category(owner.device(), room_id, category_id, "Renamed", 1_020)
        .unwrap();
    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(
        state.category(category_id).unwrap().name.as_str(),
        "Renamed"
    );

    owner
        .app
        .scoped_rooms()
        .archive_category(owner.device(), room_id, category_id, 1_030)
        .unwrap();
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.category(category_id).unwrap().archived);
}

/// ADR 0055 plan slice S20: `create_category`'s own "append at the end"
/// rule ([`super::authoring::next_category_placements`]) -- a second
/// category sorts strictly after the first with no neighbours supplied.
#[test]
fn categories_append_at_the_end_in_creation_order() {
    let owner = TestAccount::create("s20-owner-2");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;

    let first = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "First", 1_010)
        .unwrap();
    let second = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "Second", 1_020)
        .unwrap();

    let state = governance::state(&owner.app, room_id).unwrap();
    let first_key = state.category(first).unwrap().order_key.clone();
    let second_key = state.category(second).unwrap().order_key.clone();
    assert!(
        first_key < second_key,
        "second category must sort after the first"
    );
}

/// ADR 0055 plan slice S20: every one of the four new authoring methods is
/// gated on `manage_channels`, which an ordinary joined member (default
/// permissions: view plus send) does not hold -- each is refused with its
/// own exact reducer reason, not a generic denial.
#[test]
fn member_without_manage_channels_cannot_manage_categories_or_move_channels() {
    let owner = TestAccount::create("s20-owner-3");
    let member = TestAccount::create("s20-member-3");
    let room_id = setup_space_membership(&owner, &member, 1_000);

    let category_id = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "General", 1_040)
        .unwrap();
    // Renaming and archiving check the category exists before they check
    // the author's permission (`hub_room`'s `authorize_category_updated`/
    // `authorize_category_archived`, like `move_channel` below), so the
    // member must hold the owner's `CATEGORY_CREATED` locally or both
    // refusals below would be `UnknownCategory` and prove nothing about
    // permission. It lives in the Space governance scope.
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "space import rejected: {report:?}"
    );

    let error = member
        .app
        .scoped_rooms()
        .create_category(member.device(), room_id, "Member Category", 1_050)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::CategoryCreatePermissionDenied)
        ),
        "expected CategoryCreatePermissionDenied, got {error:?}"
    );

    let error = member
        .app
        .scoped_rooms()
        .rename_category(member.device(), room_id, category_id, "Renamed", 1_060)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::CategoryUpdatePermissionDenied)
        ),
        "expected CategoryUpdatePermissionDenied, got {error:?}"
    );

    let error = member
        .app
        .scoped_rooms()
        .archive_category(member.device(), room_id, category_id, 1_070)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::CategoryArchivePermissionDenied)
        ),
        "expected CategoryArchivePermissionDenied, got {error:?}"
    );

    // `move_channel`'s own permission check needs the channel to be known
    // locally first -- channel existence is checked before permission in
    // `hub_room::authorize_channel_placement_set` -- so the owner creates
    // one and the member imports its channel scope before attempting the
    // move.
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_080)
        .unwrap();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "channel import rejected: {report:?}"
    );

    let error = member
        .app
        .scoped_rooms()
        .move_channel(
            member.device(),
            room_id,
            channel_id,
            None,
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_090,
        )
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedRoomError::Rejected(ScopedRejectReason::ChannelPlacementPermissionDenied)
        ),
        "expected ChannelPlacementPermissionDenied, got {error:?}"
    );
}

/// ADR 0055 plan slice S18/S20: `create_category`/`rename_category`/
/// `archive_category` each publish only `Space { room_id }` (Space-wide
/// category-list organisation, no per-channel effect); `move_channel`
/// additionally publishes `SpaceChannel` for the one channel it moved --
/// see each method's own S18/S20 commit comment in `mod.rs` for the
/// reasoning, replayed here on a fresh subscription exactly like
/// `space_channel_and_message_authoring_publish_chosen_scopes_only` above.
#[test]
fn category_and_placement_authoring_publish_expected_scopes() {
    let owner = TestAccount::create("s20-owner-4");
    let owner_account = owner.account_id();
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    let mut invalidations = owner.app.subscribe_state_invalidations();

    let category_id = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "General", 1_020)
        .unwrap();
    let created = invalidations
        .try_recv()
        .expect("create_category invalidation");
    assert_eq!(created.account_id, owner_account);
    assert_eq!(
        created.scopes.as_ref(),
        &[StateInvalidationScope::Space { room_id }]
    );

    owner
        .app
        .scoped_rooms()
        .rename_category(owner.device(), room_id, category_id, "Renamed", 1_030)
        .unwrap();
    let renamed = invalidations
        .try_recv()
        .expect("rename_category invalidation");
    assert_eq!(
        renamed.scopes.as_ref(),
        &[StateInvalidationScope::Space { room_id }]
    );

    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_id,
            Some(category_id),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_040,
        )
        .unwrap();
    let moved = invalidations.try_recv().expect("move_channel invalidation");
    assert_eq!(
        moved.scopes.as_ref(),
        &[
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            },
        ]
    );

    owner
        .app
        .scoped_rooms()
        .archive_category(owner.device(), room_id, category_id, 1_050)
        .unwrap();
    let archived = invalidations
        .try_recv()
        .expect("archive_category invalidation");
    assert_eq!(
        archived.scopes.as_ref(),
        &[StateInvalidationScope::Space { room_id }]
    );

    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));
}

/// ADR 0055 plan slice S20: a named neighbour this device has never
/// admitted anything for at all is refused locally, before anything is
/// authored or signed -- [`ScopedRoomError::UnknownChannelNeighbor`], never
/// a `Pending` that would wait forever on an id that is simply wrong.
#[test]
fn move_channel_rejects_an_unknown_local_neighbor() {
    let owner = TestAccount::create("s20-owner-5");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();

    // A syntactically valid channel id this device has never admitted
    // anything for at all -- built the same way a genuine `CHANNEL_CREATED`
    // would be, but never authored or imported here.
    let unknown_channel_body = RoomChannelIdBody {
        version: WireVersion::new(),
        room_id,
        nonce: [9_u8; 32],
    };
    let unknown_channel_id = derive_room_channel_id(&unknown_channel_body).unwrap();

    let error = owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_id,
            None,
            ScopedChannelNeighbors {
                after: Some(unknown_channel_id),
                before: None,
            },
            1_020,
        )
        .unwrap_err();
    match error {
        ScopedRoomError::UnknownChannelNeighbor {
            room_id: error_room_id,
            neighbor_channel_id,
        } => {
            assert_eq!(error_room_id, room_id);
            assert_eq!(neighbor_channel_id, unknown_channel_id);
        }
        other => panic!("expected UnknownChannelNeighbor, got {other:?}"),
    }
}

/// ADR 0055 plan slice S20: a named neighbour that is a real, locally known
/// channel but currently resolves to a different bucket than the move
/// targets is refused -- [`ScopedRoomError::ChannelNeighborWrongBucket`],
/// never silently reinterpreted by dropping that side or borrowing its
/// bucket instead.
#[test]
fn move_channel_rejects_a_neighbor_in_a_different_bucket() {
    let owner = TestAccount::create("s20-owner-6");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let category_id = owner
        .app
        .scoped_rooms()
        .create_category(owner.device(), room_id, "General", 1_010)
        .unwrap();
    let categorised = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "categorised", 1_020)
        .unwrap();
    let uncategorised = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "uncategorised", 1_030)
        .unwrap();

    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            categorised,
            Some(category_id),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_040,
        )
        .unwrap();
    // `uncategorised` is never placed at all, so it defaults to the
    // uncategorised bucket -- a different bucket than `category_id`.

    let error = owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            categorised,
            Some(category_id),
            ScopedChannelNeighbors {
                after: Some(uncategorised),
                before: None,
            },
            1_050,
        )
        .unwrap_err();
    match error {
        ScopedRoomError::ChannelNeighborWrongBucket {
            room_id: error_room_id,
            neighbor_channel_id,
        } => {
            assert_eq!(error_room_id, room_id);
            assert_eq!(neighbor_channel_id, uncategorised);
        }
        other => panic!("expected ChannelNeighborWrongBucket, got {other:?}"),
    }
}

/// ADR 0055 plan slice S20: neighbours that are no longer strictly ordered
/// -- and not adjacent in the current `(key, id)` order either, so no
/// respacing can honour them -- are refused as
/// [`ScopedRoomError::OrderKeyBoundReached`]
/// (`authoring::plan_move`'s own doc explains why). Two
/// channels moved with no stated neighbours land on the identical seed key,
/// which is the cheapest way to reach this precondition failure for real
/// rather than only by assertion.
#[test]
fn move_channel_rejects_neighbors_that_are_no_longer_ordered() {
    let owner = TestAccount::create("s20-owner-7");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_x = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "x", 1_010)
        .unwrap();
    let channel_y = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "y", 1_020)
        .unwrap();
    let channel_z = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "z", 1_030)
        .unwrap();

    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_x,
            None,
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_040,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_y,
            None,
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_050,
        )
        .unwrap();

    let (low, high) = if channel_x < channel_y {
        (channel_x, channel_y)
    } else {
        (channel_y, channel_x)
    };
    let error = owner
        .app
        .scoped_rooms()
        .move_channel(
            owner.device(),
            room_id,
            channel_z,
            None,
            ScopedChannelNeighbors {
                after: Some(high),
                before: Some(low),
            },
            1_060,
        )
        .unwrap_err();
    match error {
        ScopedRoomError::OrderKeyBoundReached {
            room_id: error_room_id,
        } => {
            assert_eq!(error_room_id, room_id);
        }
        other => panic!("expected OrderKeyBoundReached, got {other:?}"),
    }
}

/// Test round 1, backlog item D: every new channel lands at the end of the
/// uncategorised channels, so the Space lists them in the order they were
/// made, text and voice alike, each on an order key of its own; so a new
/// channel moves above a voice channel made before it, which failed while
/// every new channel shared the seed key.
#[test]
fn new_channels_list_in_creation_order_and_move_past_a_voice_channel() {
    let owner = TestAccount::create("t1d-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms.create_space(device, "Space", 1_000).unwrap().room_id;
    let everyone = [(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
    )];
    let chat = rooms
        .create_channel(device, room_id, "chat", 1_010)
        .unwrap();
    let voice = rooms
        .create_voice_channel(device, room_id, "voice", &everyone, 1_020)
        .unwrap();
    let news = rooms
        .create_channel(device, room_id, "news", 1_030)
        .unwrap();
    let listed = || {
        rooms
            .channels(room_id)
            .unwrap()
            .into_iter()
            .map(|channel| (channel.channel_id, channel.category_id, channel.order_key))
            .collect::<Vec<_>>()
    };
    let order = |listed: &[(RoomChannelId, Option<RoomCategoryId>, OrderKey)]| {
        listed
            .iter()
            .map(|(channel_id, _, _)| *channel_id)
            .collect::<Vec<_>>()
    };
    let created = listed();
    assert_eq!(order(&created), vec![chat, voice, news]);
    assert!(
        created
            .iter()
            .all(|(_, category_id, _)| category_id.is_none())
    );
    assert!(created[0].2 < created[1].2 && created[1].2 < created[2].2);

    rooms
        .move_channel(
            device,
            room_id,
            news,
            None,
            ScopedChannelNeighbors {
                after: Some(chat),
                before: Some(voice),
            },
            1_040,
        )
        .expect("move the new channel above the voice channel");
    assert_eq!(order(&listed()), vec![chat, news, voice]);
    rooms
        .move_channel(
            device,
            room_id,
            voice,
            None,
            ScopedChannelNeighbors {
                after: None,
                before: Some(chat),
            },
            1_050,
        )
        .expect("move the voice channel to the top");
    assert_eq!(order(&listed()), vec![voice, chat, news]);

    // A channel made after the moves still lands last.
    let later = rooms
        .create_channel(device, room_id, "later", 1_060)
        .unwrap();
    assert_eq!(order(&listed()), vec![voice, chat, news, later]);
}

#[test]
fn move_channel_repairs_equal_keys_and_moves_in_every_direction() {
    let owner = TestAccount::create("batch-d-equal-keys");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms.create_space(device, "Space", 1_000).unwrap().room_id;
    let a = rooms.create_channel(device, room_id, "a", 1_010).unwrap();
    let b = rooms.create_channel(device, room_id, "b", 1_020).unwrap();
    let fresh = rooms
        .create_channel(device, room_id, "fresh", 1_030)
        .unwrap();
    for (index, channel_id) in [a, b].into_iter().enumerate() {
        rooms
            .move_channel(
                device,
                room_id,
                channel_id,
                None,
                ScopedChannelNeighbors {
                    after: None,
                    before: None,
                },
                1_040 + index as u64,
            )
            .unwrap();
    }
    let (low, high) = if a < b { (a, b) } else { (b, a) };
    let order = || {
        rooms
            .channels(room_id)
            .unwrap()
            .into_iter()
            .map(|channel| channel.channel_id)
            .collect::<Vec<_>>()
    };
    rooms
        .move_channel(
            device,
            room_id,
            fresh,
            None,
            ScopedChannelNeighbors {
                after: Some(low),
                before: Some(high),
            },
            1_050,
        )
        .expect("insert between equal-key siblings");
    assert_eq!(order(), vec![low, fresh, high]);
    let keys: Vec<_> = rooms
        .channels(room_id)
        .unwrap()
        .into_iter()
        .map(|channel| channel.order_key)
        .collect();
    assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
    for (after, before, expected, now) in [
        (None, Some(low), vec![fresh, low, high], 1_060),
        (Some(high), None, vec![low, high, fresh], 1_070),
        (Some(low), Some(high), vec![low, fresh, high], 1_080),
    ] {
        rooms
            .move_channel(
                device,
                room_id,
                fresh,
                None,
                ScopedChannelNeighbors { after, before },
                now,
            )
            .unwrap();
        assert_eq!(order(), expected);
    }
    let category = rooms
        .create_category(device, room_id, "Category", 1_090)
        .unwrap();
    rooms
        .move_channel(
            device,
            room_id,
            fresh,
            Some(category),
            ScopedChannelNeighbors {
                after: None,
                before: None,
            },
            1_100,
        )
        .unwrap();
    assert_eq!(
        rooms
            .channels(room_id)
            .unwrap()
            .iter()
            .find(|c| c.channel_id == fresh)
            .unwrap()
            .category_id,
        Some(category)
    );
    rooms
        .move_channel(
            device,
            room_id,
            fresh,
            None,
            ScopedChannelNeighbors {
                after: Some(low),
                before: Some(high),
            },
            1_110,
        )
        .unwrap();
    assert_eq!(order(), vec![low, fresh, high]);
}

/// External findings round 4, #1: a move toward the lower neighbour of a
/// fresh between-key, and a long run of moves to the top, both keep
/// working instead of locking the order.
#[test]
fn moves_never_run_out_of_order_keys() {
    let owner = TestAccount::create("order-key-exhaustion");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms.create_space(device, "Space", 1_000).unwrap().room_id;
    let [a, b, c, d] = ["a", "b", "c", "d"]
        .map(|name| rooms.create_channel(device, room_id, name, 1_010).unwrap());
    let order = || {
        rooms
            .channels(room_id)
            .unwrap()
            .into_iter()
            .map(|channel| channel.channel_id)
            .collect::<Vec<_>>()
    };
    let mut now = 1_100;
    let mut place = |channel_id, after, before| {
        now += 1;
        rooms
            .move_channel(
                device,
                room_id,
                channel_id,
                None,
                ScopedChannelNeighbors { after, before },
                now,
            )
            .unwrap();
    };
    place(c, Some(a), Some(b));
    place(d, Some(a), Some(c));
    assert_eq!(order(), vec![a, d, c, b]);

    for _ in 0..120 {
        let listed = order();
        let last = *listed.last().unwrap();
        place(last, None, Some(listed[0]));
        let mut expected = vec![last];
        expected.extend_from_slice(&listed[..listed.len() - 1]);
        assert_eq!(order(), expected);
    }
}

/// Review follow-up: respacing re-places siblings only to move their keys.
/// A sibling whose stored category is archived (so it reads as
/// uncategorised) keeps that stored category rather than being rewritten
/// to the bucket the move targets.
#[test]
fn respacing_keeps_each_siblings_stored_category() {
    let owner = TestAccount::create("order-key-respace-category");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms.create_space(device, "Space", 1_000).unwrap().room_id;
    let [x, y, z] =
        ["x", "y", "z"].map(|name| rooms.create_channel(device, room_id, name, 1_010).unwrap());
    let category = rooms
        .create_category(device, room_id, "Old", 1_020)
        .unwrap();
    let anywhere = ScopedChannelNeighbors {
        after: None,
        before: None,
    };
    rooms
        .move_channel(device, room_id, x, Some(category), anywhere, 1_030)
        .unwrap();
    rooms
        .archive_category(device, room_id, category, 1_040)
        .unwrap();
    // x now reads as uncategorised on the seed key; so does y: a tie.
    rooms
        .move_channel(device, room_id, y, None, anywhere, 1_050)
        .unwrap();
    let (low, high) = if x < y { (x, y) } else { (y, x) };
    rooms
        .move_channel(
            device,
            room_id,
            z,
            None,
            ScopedChannelNeighbors {
                after: Some(low),
                before: Some(high),
            },
            1_060,
        )
        .expect("respace the tied pair");
    let listed: Vec<_> = rooms
        .channels(room_id)
        .unwrap()
        .into_iter()
        .map(|channel| channel.channel_id)
        .collect();
    assert_eq!(listed, vec![low, z, high]);
    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(
        state
            .channel_placement(x)
            .and_then(|placement| placement.category_id),
        Some(category),
        "x was re-placed only to move its key"
    );
    assert_eq!(
        state
            .channel_placement(y)
            .and_then(|placement| placement.category_id),
        None
    );
}

/// ADR 0055 plan slice S21/S18: `edit_text` and `delete_message` each
/// publish exactly `[SpaceChannel]` -- the one scope `send_text` publishes
/// for the identical reason (an edit or a delete changes this channel's own
/// message list, and nothing the Space scope stands for, MC3 F1-d). Each
/// subscription starts right before the one action under test, matching
/// `cancel_invite_publishes_expected_scope`'s own convention, so the
/// plumbing around it cannot leave a leftover event for the assertion below
/// to accidentally pick up.
#[test]
fn edit_and_delete_publish_expected_scopes() {
    let owner = TestAccount::create("s21-owner-7");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Owner Space", 1_000)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello", 1_030)
        .unwrap();
    let owner_account = owner.account_id();

    let mut invalidations = owner.app.subscribe_state_invalidations();
    owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            "hi",
            &[],
            1_040,
        )
        .unwrap();
    let edited = invalidations.try_recv().expect("edit_text invalidation");
    assert_eq!(edited.account_id, owner_account);
    assert_eq!(
        edited.scopes.as_ref(),
        &[StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        }]
    );
    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));

    let mut invalidations = owner.app.subscribe_state_invalidations();
    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            1_050,
        )
        .unwrap();
    let deleted = invalidations
        .try_recv()
        .expect("delete_message invalidation");
    assert_eq!(deleted.account_id, owner_account);
    assert_eq!(
        deleted.scopes.as_ref(),
        &[StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        }]
    );
    assert!(matches!(invalidations.try_recv(), Err(TryRecvError::Empty)));
}

// ADR 0055 plan slices S46d and S46m: admission folds nothing; the tests'
// fold oracle (plan slice S46h) folds what the store holds.

/// Creates a Space with one channel, opens the owner's writer lane there and
/// sends `messages` messages, returning the Space, the channel, and the three
/// scopes its content lives in: Space, channel and the owner's own writer
/// lane. Consumes `1_000 .. 1_030 + 10 * messages`.
fn setup_channel_with_messages(
    owner: &TestAccount,
    messages: u64,
) -> (RoomId, RoomChannelId, [RoomScopeIdBody; 3]) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .unwrap()
        .room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .unwrap();
    for index in 0..messages {
        owner
            .app
            .scoped_rooms()
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                "hello",
                1_030 + 10 * index,
            )
            .unwrap();
    }
    let lane = channel_lane(&owner.app, room_id, channel_id, owner.account_id());
    let scopes = [
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
        authoring::writer_scope(room_id, channel_id, owner.account_id(), lane),
    ];
    (room_id, channel_id, scopes)
}

/// Every operation `app` holds in `scopes`, reduced from scratch.
fn full_fold(
    app: &Arc<HubApp>,
    room_id: RoomId,
    scopes: &[RoomScopeIdBody],
) -> hub_room::ScopedSpaceReduction {
    let mut operations = Vec::new();
    for scope in scopes {
        operations.extend(authoring::fetch_scope_operations(app.store(), *scope).unwrap());
    }
    hub_room::reduce_scoped_space_extensible(room_id, &operations).unwrap()
}

/// `owner`'s operations in `scopes` that `importer` does not hold yet.
fn missing_operations(
    owner: &TestAccount,
    importer: &TestAccount,
    scopes: &[RoomScopeIdBody],
) -> Vec<SignedRoomScopedOperation> {
    let mut missing = Vec::new();
    for scope in scopes {
        let mut held = BTreeSet::new();
        for stored in authoring::fetch_scope_operations(importer.app.store(), *scope).unwrap() {
            held.insert(stored.unsigned.operation_id);
        }
        for operation in authoring::fetch_scope_operations(owner.app.store(), *scope).unwrap() {
            if !held.contains(&operation.unsigned.operation_id) {
                missing.push(operation);
            }
        }
    }
    missing
}

/// Creates `owner`'s Space with one channel and `messages` messages (see
/// [`setup_channel_with_messages`]) and has `importer` admit all of it in
/// one batch, returning the Space, the channel and its three scopes.
fn import_channel_with_messages(
    owner: &TestAccount,
    importer: &TestAccount,
    messages: u64,
) -> (RoomId, RoomChannelId, [RoomScopeIdBody; 3]) {
    let (room_id, channel_id, scopes) = setup_channel_with_messages(owner, messages);
    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let history = missing_operations(owner, importer, &scopes);
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, history, Vec::new())
        .unwrap();
    assert!(report.pending.is_empty(), "{report:?}");
    assert!(report.rejected.is_empty(), "{report:?}");
    (room_id, channel_id, scopes)
}

/// ADR 0055 plan slice S46d: a message waiting for its predecessor is
/// neither stored nor folded: a fold of its channel's content while it
/// waits holds none of it, and once the predecessor arrives and the pending
/// buffer admits it, a fold holds both.
#[test]
fn a_pending_message_is_neither_stored_nor_folded_until_its_predecessor_arrives() {
    let owner = TestAccount::create("p2-owner-2");
    let importer = TestAccount::create("p2-importer-2");
    let (room_id, channel_id, scopes) = import_channel_with_messages(&owner, &importer, 8);
    let writer = scopes[2];
    let mut sent = Vec::new();
    for index in 0..2_u64 {
        let message = owner
            .app
            .scoped_rooms()
            .send_text(owner.device(), room_id, channel_id, "chain", 2_000 + index)
            .unwrap();
        let operation =
            authoring::find_scope_operation(owner.app.store(), writer, message.operation_id)
                .unwrap()
                .expect("sent message is stored");
        sent.push(operation);
    }
    let first_id = sent[0].unsigned.operation_id;
    let second_id = sent[1].unsigned.operation_id;

    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![sent[1].clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty(), "{report:?}");
    assert_eq!(report.pending.len(), 1, "{report:?}");
    assert!(
        authoring::find_scope_operation(importer.app.store(), writer, second_id)
            .unwrap()
            .is_none()
    );
    let waiting = full_fold(&importer.app, room_id, &scopes);
    assert!(!waiting.contains(second_id));

    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![sent[0].clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&first_id), "{report:?}");
    assert!(report.admitted.contains(&second_id), "{report:?}");
    let released = full_fold(&importer.app, room_id, &scopes);
    assert!(released.state().is_admitted(first_id));
    assert!(released.state().is_admitted(second_id));
}

// ADR 0055 plan slice P3: authoring's next author step from the store's
// author chain tips.

/// The scan `authoring::next_author_step` made before plan slice P3, kept
/// only here to check its replacement against: the highest `author_seq` of
/// `device_id` at `device_generation` among every operation of `account_id`
/// that `app` admitted into `scope`.
fn scanned_author_step(
    app: &Arc<HubApp>,
    scope: RoomScopeIdBody,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
) -> (u64, Option<RoomOperationId>) {
    let operations = authoring::fetch_scope_operations(app.store(), scope).unwrap();
    let last = operations
        .iter()
        .filter(|operation| {
            let body = &operation.unsigned.id_body;
            body.author_account_id == account_id
                && body.author_device_id == device_id
                && body.author_device_generation == device_generation
        })
        .max_by_key(|operation| operation.unsigned.id_body.author_seq);
    match last {
        Some(operation) => (
            operation.unsigned.id_body.author_seq + 1,
            Some(operation.unsigned.operation_id),
        ),
        None => (1, None),
    }
}

/// `authoring::next_author_step` answers from the store's author chain tips
/// exactly what the scan it replaced found: for both accounts' devices, in
/// every scope either store holds -- the Space, a channel and both writer
/// lanes -- on the store that authored each chain and on the one that
/// admitted it from the other, their operations interleaved. A device's next
/// generation starts a chain of its own.
#[test]
fn next_author_step_from_the_chain_tips_matches_the_scope_scan() {
    let owner = TestAccount::create("p3-owner-1");
    let member = TestAccount::create("p3-member-1");
    let room_id = setup_space_membership(&owner, &member, 1_000);
    let member_account = member.account_id();
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    let membership = governance::state(&owner.app, room_id)
        .unwrap()
        .membership(member_account)
        .expect("the member joined");
    let channel_id = owner_rooms
        .create_channel(owner.device(), room_id, "general", 1_100)
        .unwrap();
    owner_rooms
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: membership,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_110,
        )
        .unwrap();
    member_rooms
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
                .unwrap(),
            Vec::new(),
        )
        .unwrap();
    let report = member_rooms
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
        )
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    // The member's key rides the owner's lane (ADR 0055 plan slice S46a).
    let owner_lane = channel_lane(&owner.app, room_id, channel_id, owner.account_id());
    let owner_writer = authoring::writer_scope(room_id, channel_id, owner.account_id(), owner_lane);
    let report = member_rooms
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(owner.app.store(), owner_writer).unwrap(),
            Vec::new(),
        )
        .unwrap();
    assert!(report.rejected.is_empty(), "{report:?}");
    owner_rooms
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_120)
        .unwrap();
    member_rooms
        .ensure_writer_lane(member.device(), room_id, channel_id, 1_130)
        .unwrap();
    for index in 0..3_u64 {
        owner_rooms
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                "from owner",
                1_200 + 20 * index,
            )
            .unwrap();
        member_rooms
            .send_text(
                member.device(),
                room_id,
                channel_id,
                "from member",
                1_210 + 20 * index,
            )
            .unwrap();
    }
    owner_rooms
        .create_category(owner.device(), room_id, "Topics", 1_300)
        .unwrap();

    let owner_store = owner.app.store();
    let member_store = member.app.store();
    let mut scopes = owner_store.room_scoped_known_scopes(room_id).unwrap();
    for scope in member_store.room_scoped_known_scopes(room_id).unwrap() {
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }
    for (from, to) in [(&owner, &member), (&member, &owner)] {
        let missing = missing_operations(from, to, &scopes);
        let rooms = to.app.scoped_rooms();
        let report = rooms
            .import_operations(room_id, missing, Vec::new())
            .unwrap();
        assert!(report.pending.is_empty(), "{report:?}");
        assert!(report.rejected.is_empty(), "{report:?}");
    }

    for holder in [&owner, &member] {
        let mut chains = 0;
        for scope in &scopes {
            for author in [&owner, &member] {
                let device = author.device();
                for generation in [device.generation(), device.generation() + 1] {
                    let indexed = authoring::next_author_step(
                        holder.app.store(),
                        *scope,
                        author.account_id(),
                        device.device_id(),
                        generation,
                    )
                    .unwrap();
                    let scanned = scanned_author_step(
                        &holder.app,
                        *scope,
                        author.account_id(),
                        device.device_id(),
                        generation,
                    );
                    assert_eq!(
                        indexed,
                        scanned,
                        "{scope:?} by {:?} at generation {generation}",
                        author.account_id()
                    );
                    if generation != device.generation() {
                        assert_eq!(indexed, (1, None), "a new generation starts afresh");
                    }
                    chains += usize::from(indexed.1.is_some());
                }
            }
        }
        assert!(chains >= 5, "every device's chains are indexed: {chains}");
    }
}

// ADR 0055 plan slice PB-B: relayed admissions reach the disk off the
// admission path, through the relayed flusher.

/// Has `owner` send `messages` messages to `channel_id`, starting at
/// `base_ms`, and `importer` admit what it lacks of them in `scopes` one
/// operation per batch -- one relayed commit each -- in each scope's author
/// chain order.
fn relay_new_messages(
    owner: &TestAccount,
    importer: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    scopes: &[RoomScopeIdBody],
    messages: u64,
    base_ms: u64,
) {
    for index in 0..messages {
        owner
            .app
            .scoped_rooms()
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                "relayed",
                base_ms + 10 * index,
            )
            .unwrap();
    }
    for scope in scopes {
        let mut missing = missing_operations(owner, importer, std::slice::from_ref(scope));
        missing.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
        for operation in missing {
            let operation_id = operation.unsigned.operation_id;
            let report = importer
                .app
                .scoped_rooms()
                .import_operations(room_id, vec![operation], Vec::new())
                .unwrap();
            assert!(report.admitted.contains(&operation_id), "{report:?}");
        }
    }
}

/// Waits, a tenth of the flush interval at a time, until `app`'s store
/// holds no relayed admission off the disk.
async fn wait_until_flushed(app: &Arc<HubApp>) {
    for _ in 0..100 {
        if app.store().relayed_dirty_since().is_none() {
            return;
        }
        tokio::time::sleep(relayed_flush::RELAYED_FLUSH_INTERVAL / 10).await;
    }
    panic!("the relayed flusher never flushed");
}

/// A relayed admission leaves the store dirty, and the flusher puts it on
/// disk on its interval's first tick: not before, since nothing woke it,
/// and not much after.
#[tokio::test(start_paused = true)]
async fn the_flusher_puts_a_relayed_admission_on_disk_within_its_interval() {
    let interval = relayed_flush::RELAYED_FLUSH_INTERVAL;
    let owner = TestAccount::create("pbb-owner-1");
    let importer = TestAccount::create("pbb-importer-1");
    let (room_id, channel_id, scopes) = import_channel_with_messages(&owner, &importer, 0);
    let store = importer.app.store();
    store.flush_relayed_admissions().unwrap();
    let cancel = CancellationToken::new();
    let flusher = relayed_flush::spawn(Arc::clone(&importer.app), cancel.clone());

    relay_new_messages(&owner, &importer, room_id, channel_id, &scopes, 1, 2_000);
    assert!(store.relayed_dirty_since().is_some());
    let started = tokio::time::Instant::now();
    tokio::time::sleep(interval / 2).await;
    assert!(
        store.relayed_dirty_since().is_some(),
        "nothing flushes before the tick"
    );
    wait_until_flushed(&importer.app).await;
    assert!(started.elapsed() <= interval + interval / 5);
    assert_eq!(store.relayed_unflushed_commits(), 0);

    cancel.cancel();
    flusher.await.unwrap();
}

/// [`ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS`] relayed commits wake the
/// flusher, which puts them on disk at once rather than on its next tick.
#[tokio::test(start_paused = true)]
async fn the_flusher_flushes_at_once_after_the_bound_of_relayed_commits() {
    let owner = TestAccount::create("pbb-owner-2");
    let importer = TestAccount::create("pbb-importer-2");
    let (room_id, channel_id, scopes) = import_channel_with_messages(&owner, &importer, 0);
    let store = importer.app.store();
    store.flush_relayed_admissions().unwrap();
    let cancel = CancellationToken::new();
    let flusher = relayed_flush::spawn(Arc::clone(&importer.app), cancel.clone());

    relay_new_messages(
        &owner,
        &importer,
        room_id,
        channel_id,
        &scopes,
        ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS,
        2_000,
    );
    assert!(store.relayed_unflushed_commits() >= ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS);
    let started = tokio::time::Instant::now();
    wait_until_flushed(&importer.app).await;
    assert!(
        started.elapsed() < relayed_flush::RELAYED_FLUSH_INTERVAL,
        "woken, not ticked"
    );
    assert_eq!(store.relayed_unflushed_commits(), 0);

    cancel.cancel();
    flusher.await.unwrap();
}

/// Cancelling the flusher ends it at once, after a last flush of what still
/// waits for the disk.
#[tokio::test(start_paused = true)]
async fn the_flusher_stops_on_cancel_after_a_last_flush() {
    let owner = TestAccount::create("pbb-owner-3");
    let importer = TestAccount::create("pbb-importer-3");
    let (room_id, channel_id, scopes) = import_channel_with_messages(&owner, &importer, 0);
    let cancel = CancellationToken::new();
    let flusher = relayed_flush::spawn(Arc::clone(&importer.app), cancel.clone());
    relay_new_messages(&owner, &importer, room_id, channel_id, &scopes, 1, 2_000);
    assert!(importer.app.store().relayed_dirty_since().is_some());

    cancel.cancel();
    tokio::time::timeout(relayed_flush::RELAYED_FLUSH_INTERVAL / 10, flusher)
        .await
        .expect("the flusher stops at once")
        .unwrap();
    assert_eq!(importer.app.store().relayed_dirty_since(), None);
    assert_eq!(importer.app.store().relayed_unflushed_commits(), 0);
}

/// An authored commit is on disk at once, and takes every relayed
/// admission committed before it there with it; the author's own store
/// never waits for the disk.
#[test]
fn an_authored_commit_is_durable_at_once_and_flushes_what_was_relayed() {
    let owner = TestAccount::create("pbb-owner-4");
    let importer = TestAccount::create("pbb-importer-4");
    let (room_id, channel_id, scopes) = import_channel_with_messages(&owner, &importer, 0);
    relay_new_messages(&owner, &importer, room_id, channel_id, &scopes, 1, 2_000);
    assert_eq!(owner.app.store().relayed_dirty_since(), None);
    let store = importer.app.store();
    assert!(store.relayed_dirty_since().is_some());
    assert!(store.relayed_unflushed_commits() > 0);

    importer
        .app
        .scoped_rooms()
        .create_space(importer.device(), "Own", 3_000)
        .unwrap();
    assert_eq!(store.relayed_dirty_since(), None);
    assert_eq!(store.relayed_unflushed_commits(), 0);
}

mod send_request_tests;

#[path = "group_app_tests.rs"]
mod group_app_tests;
