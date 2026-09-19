//! In-process tests for ADR 0055 plan slice S6: two `HubApp` instances of
//! different accounts author, sign, admit and exchange scoped operations
//! through [`super::ScopedRoomUseCases`] alone, moving data between them
//! with [`super::ScopedRoomUseCases::import_operations`]. No network
//! session, iroh endpoint bind, or account network runtime is started
//! anywhere in this file.

use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::{ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody},
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, ManifestId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::{Ed25519PublicKey, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{ScopedRoomError, authoring};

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

fn channel_grant_id(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> RoomOperationId {
    let state = authoring::fetch_state(
        app.store(),
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold Space and channel state");
    state
        .channel_access_grant(channel_id, account_id)
        .expect("account holds a channel access grant")
}

/// Reads the message `operation_id` back out of `app`'s own writer-lane
/// scope, opens its detached key grant for `recipient_device` (signed by
/// `author_signing_public_key`), and decrypts the channel object.
fn open_stored_message(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    author_grant_id: RoomOperationId,
    operation_id: RoomOperationId,
    recipient_device: &DeviceKeyBundle,
    author_signing_public_key: Ed25519PublicKey,
) -> Vec<u8> {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, author_grant_id);
    let message_op = authoring::fetch_scope_operations(app.store(), writer)
        .expect("read writer lane operations")
        .into_iter()
        .find(|operation| operation.unsigned.operation_id == operation_id)
        .expect("message operation is durably admitted");
    let publication = hub_core::channel_publication::decode_scoped_channel_publication(&message_op)
        .expect("decode channel publication");
    let object_id =
        hub_core::channel_object::derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object commitment digest");
    let object = app
        .store()
        .room_scoped_object(object_id)
        .expect("read channel object")
        .expect("channel object is durable");
    let grant = app
        .store()
        .room_scoped_key_grant(object_id, recipient_device.device_id())
        .expect("read key grant")
        .expect("recipient device has a key grant");
    let content_key = hub_crypto::open_channel_object_key_grant(
        recipient_device,
        author_signing_public_key,
        &grant,
    )
    .expect("open key grant");
    hub_crypto::open_channel_object(&publication.commitment, &object.ciphertext, &content_key)
        .expect("decrypt channel object")
}

/// Moves one author's complete writer lane (its `OPENED` control operation
/// plus every message so far, including `operation_id`) from `from_app` to
/// `to_app`, along with the target message's channel object and the
/// detached key grants naming `recipient_devices`. Moving the whole lane
/// (not just the target message) carries the `OPENED` operation the
/// message's own `previous_operation_id` depends on.
fn move_message(
    from_app: &Arc<HubApp>,
    to_app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    author_grant_id: RoomOperationId,
    operation_id: RoomOperationId,
    recipient_devices: &[DeviceId],
) {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, author_grant_id);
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
    let grants = recipient_devices
        .iter()
        .filter_map(|device_id| {
            from_app
                .store()
                .room_scoped_key_grant(object_id, *device_id)
                .expect("read key grant")
        })
        .collect::<Vec<_>>();
    let report = to_app
        .scoped_rooms()
        .import_operations(room_id, lane_ops, vec![object], grants)
        .expect("import writer lane");
    assert!(report.rejected.is_empty(), "lane rejected: {report:?}");
    assert!(report.pending.is_empty(), "lane still pending: {report:?}");
}

/// Builds a validly signed, but authorizationally forged, `MESSAGE`
/// operation: `author_device` genuinely signs it, but `grant_operation_id`
/// names a channel-access grant that does not belong to `author_account_id`.
fn build_bogus_message(
    author_device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    grant_operation_id: RoomOperationId,
    now_ms: u64,
) -> SignedRoomScopedOperation {
    let writer =
        authoring::writer_scope(room_id, channel_id, author_account_id, grant_operation_id);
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
        version: WireVersion::new(),
        kind: ChannelPublicationKind::MESSAGE_CREATED,
        commitment: encrypted.commitment,
        original_create_operation_id: None,
    };
    let authority = authoring::writer_authority(room_id, channel_id, grant_operation_id)
        .expect("build writer authority");
    let id_body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope: writer,
        author_account_id,
        author_device_id: author_device.device_id(),
        author_device_generation: author_device.generation(),
        author_manifest_id: ManifestId::from_bytes([5; 32]),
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

    let grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner.account_id());
    let plaintext = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        owner.account_id(),
        grant_id,
        sent.operation_id,
        owner.device(),
        owner.device().signing_key().public_key(),
    );
    assert_eq!(plaintext, b"hello space");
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
        .import_operations(
            room_id,
            space_ops(&owner.app, room_id),
            Vec::new(),
            Vec::new(),
        )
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
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .unwrap();
    assert_eq!(report.admitted, vec![accept_op.unsigned.operation_id]);

    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            member_account,
            accept_op.unsigned.operation_id,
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
            Vec::new(),
        )
        .unwrap();
    assert!(report.rejected.is_empty());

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

    let owner_grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner_account);
    let member_grant_id = channel_grant_id(&member.app, room_id, channel_id, member_account);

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
        owner_grant_id,
        owner_sent.operation_id,
        &[member.device().device_id()],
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
        member_grant_id,
        member_sent.operation_id,
        &[owner.device().device_id()],
    );

    let owner_text = open_stored_message(
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_grant_id,
        owner_sent.operation_id,
        member.device(),
        owner.device().signing_key().public_key(),
    );
    assert_eq!(owner_text, b"hi from owner");

    let member_text = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        member_account,
        member_grant_id,
        member_sent.operation_id,
        owner.device(),
        member.device().signing_key().public_key(),
    );
    assert_eq!(member_text, b"hi from member");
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
        .import_operations(
            room_id,
            space_ops(&owner.app, room_id),
            Vec::new(),
            Vec::new(),
        )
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

    // A real, admitted operation id that simply is not `outsider`'s grant.
    let owners_own_grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner.account_id());
    let bogus = build_bogus_message(
        outsider.device(),
        room_id,
        channel_id,
        outsider.account_id(),
        owners_own_grant_id,
        2_000,
    );

    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![bogus.clone()], Vec::new(), Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.pending.is_empty());
    assert_eq!(report.rejected.len(), 1);
    assert_eq!(report.rejected[0].operation_id, bogus.unsigned.operation_id);
    assert_eq!(
        report.rejected[0].reason,
        ScopedRejectReason::WriterGrantMismatch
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
        .import_operations(
            room_id,
            space_ops(&owner.app, room_id),
            Vec::new(),
            Vec::new(),
        )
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
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.rejected.is_empty());
    assert_eq!(report.pending, vec![accept_op.unsigned.operation_id]);

    let report = third
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            space_ops(&owner.app, room_id),
            Vec::new(),
            Vec::new(),
        )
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

    let grant_id = channel_grant_id(&owner.app, room_id, channel_id, account_id);
    let plaintext = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        account_id,
        grant_id,
        sent.operation_id,
        owner.device(),
        owner.device().signing_key().public_key(),
    );
    assert_eq!(plaintext, b"before restart");

    let sent_after = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "after restart", 2_010)
        .unwrap();
    assert_ne!(sent_after.operation_id, sent.operation_id);
    assert!(owner.app.store().room_scoped_revision(room_id).unwrap() > revision_after);
}

#[test]
fn message_key_grant_opens_for_recipient_device() {
    let owner = TestAccount::create("s6-owner-7");
    let member = TestAccount::create("s6-member-7");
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
    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            space_ops(&owner.app, room_id),
            Vec::new(),
            Vec::new(),
        )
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
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            member_account,
            accept_op.unsigned.operation_id,
            1_050,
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
        .send_text(owner.device(), room_id, channel_id, "grant check", 1_070)
        .unwrap();

    // The grant and its object are verified directly out of the author's
    // own store: `send_text` already sealed a grant for every current
    // member's every current device, including a member the author's app
    // never received anything from directly (only its registered account
    // authority, above).
    let owner_grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner_account);
    let plaintext = open_stored_message(
        &owner.app,
        room_id,
        channel_id,
        owner_account,
        owner_grant_id,
        sent.operation_id,
        member.device(),
        owner.device().signing_key().public_key(),
    );
    assert_eq!(plaintext, b"grant check");
}
