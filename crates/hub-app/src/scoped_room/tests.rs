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

use super::{ScopedRoomError, admission, authoring};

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
/// `author_manifest_id` must be the author's real current manifest so the
/// historical signature check passes and authorization is what rejects it.
fn build_bogus_message(
    author_device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    author_manifest_id: ManifestId,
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

    // A real, admitted operation id that simply is not `outsider`'s grant.
    let owners_own_grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner.account_id());
    let outsider_manifest_id = outsider
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap()
        .current_manifest()
        .manifest_id;
    let bogus = build_bogus_message(
        outsider.device(),
        room_id,
        channel_id,
        outsider.account_id(),
        outsider_manifest_id,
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

// ADR 0055 plan slice S10 (inbound admission): `admit_batch` and the
// `send_text` grant-sequence change it depends on.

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

    let grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, grant_id);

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
        .admit_batch(room_id, ops.clone(), Vec::new(), Vec::new())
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
        .admit_batch(room_id, vec![forged.clone()], Vec::new(), Vec::new())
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
        .admit_batch(room_id, vec![genesis_op.clone()], Vec::new(), Vec::new())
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
        .import_operations(
            room_id,
            space_ops(&owner.app, room_id),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
    importer
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            channel_ops(&owner.app, room_id, channel_id),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();

    let grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, grant_id);
    let writer_ops = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read writer lane operations");
    let opened_op = writer_ops
        .iter()
        .find(|op| op.unsigned.id_body.operation_kind == RoomOperationKind::WRITER_LANE_CONTROL)
        .cloned()
        .expect("writer lane OPENED operation exists");
    let first_op = writer_ops
        .iter()
        .find(|op| op.unsigned.operation_id == first.operation_id)
        .cloned()
        .expect("first message operation exists");
    let second_op = writer_ops
        .iter()
        .find(|op| op.unsigned.operation_id == second.operation_id)
        .cloned()
        .expect("second message operation exists");

    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![second_op.clone()], Vec::new(), Vec::new())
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
        .admit_batch(room_id, vec![opened_op, first_op], Vec::new(), Vec::new())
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

    let grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, grant_id);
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
    let grant = owner
        .app
        .store()
        .room_scoped_key_grant(object_id, owner.device().device_id())
        .expect("read key grant")
        .expect("owner device has a self key grant");

    let mut ops = space_ops(&owner.app, room_id);
    ops.extend(channel_ops(&owner.app, room_id, channel_id));
    ops.extend(writer_ops);

    let first = importer
        .app
        .scoped_rooms()
        .admit_batch(
            room_id,
            ops.clone(),
            vec![object.clone()],
            vec![grant.clone()],
        )
        .unwrap();
    assert!(first.rejected.is_empty(), "{first:?}");
    assert!(first.pending.is_empty(), "{first:?}");
    let revision_after_first = importer.app.store().room_scoped_revision(room_id).unwrap();
    assert!(revision_after_first > 0);

    let second = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, ops, vec![object], vec![grant])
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

#[test]
fn key_grant_for_unadmitted_object_is_not_stored() {
    let owner = TestAccount::create("s10-owner-6");
    let importer = TestAccount::create("s10-importer-6");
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

    let grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, grant_id);
    let message_op = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read writer lane operations")
        .into_iter()
        .find(|op| op.unsigned.operation_id == sent.operation_id)
        .expect("message operation exists");
    let publication = hub_core::channel_publication::decode_scoped_channel_publication(&message_op)
        .expect("decode channel publication");
    let object_id =
        hub_core::channel_object::derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object commitment digest");
    let grant = owner
        .app
        .store()
        .room_scoped_key_grant(object_id, owner.device().device_id())
        .expect("read key grant")
        .expect("owner device has a self key grant");

    // Import only the detached key grant, deliberately omitting both the
    // message operation and its channel object, so the object this grant
    // names is never admitted at the importer.
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, Vec::new(), Vec::new(), vec![grant])
        .unwrap();
    assert!(report.admitted.is_empty());
    assert!(report.pending.is_empty());
    assert!(report.rejected.is_empty());

    assert_eq!(
        importer
            .app
            .store()
            .room_scoped_key_grant(object_id, owner.device().device_id())
            .unwrap(),
        None,
        "a key grant for an unadmitted object must never be stored"
    );
}

#[test]
fn grant_sequence_increases_without_clock() {
    let owner = TestAccount::create("s10-owner-7");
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
        .send_text(owner.device(), room_id, channel_id, "first", 5_000)
        .unwrap();
    // The same or an earlier `now_ms` than the previous send: the grant
    // sequence must still strictly increase.
    let second = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "second", 1_000)
        .unwrap();

    let grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, grant_id);
    let writer_ops = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read writer lane operations");
    let first_op = writer_ops
        .iter()
        .find(|op| op.unsigned.operation_id == first.operation_id)
        .expect("first message operation exists");
    let second_op = writer_ops
        .iter()
        .find(|op| op.unsigned.operation_id == second.operation_id)
        .expect("second message operation exists");

    let first_publication =
        hub_core::channel_publication::decode_scoped_channel_publication(first_op)
            .expect("decode first channel publication");
    let second_publication =
        hub_core::channel_publication::decode_scoped_channel_publication(second_op)
            .expect("decode second channel publication");
    let first_object_id = hub_core::channel_object::derive_channel_object_commitment_digest(
        &first_publication.commitment,
    )
    .unwrap();
    let second_object_id = hub_core::channel_object::derive_channel_object_commitment_digest(
        &second_publication.commitment,
    )
    .unwrap();

    let first_grant = owner
        .app
        .store()
        .room_scoped_key_grant(first_object_id, owner.device().device_id())
        .unwrap()
        .expect("owner device has a self key grant for the first message");
    let second_grant = owner
        .app
        .store()
        .room_scoped_key_grant(second_object_id, owner.device().device_id())
        .unwrap()
        .expect("owner device has a self key grant for the second message");

    assert_eq!(first_grant.unsigned.aad.grant_sequence, 1);
    assert_eq!(second_grant.unsigned.aad.grant_sequence, 2);
    assert!(second_grant.unsigned.aad.grant_sequence > first_grant.unsigned.aad.grant_sequence);

    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_key_grant_sequence(owner.device().device_id(), owner.device().device_id())
            .unwrap(),
        Some(2)
    );
}

/// Regression test for the S11b1 pending-buffer fix: a `MESSAGE` operation
/// pushed together with its own channel object and detached key grant, but
/// *before* its writer lane's own `OPENED` operation, must not lose that
/// object/grant just because they could not be committed on the round that
/// first saw them. `admit_batch`'s pending buffer must carry them forward
/// and commit them once the missing `OPENED` reference finally arrives on
/// a later round that resupplies only the operation itself -- exactly the
/// shape a real "chase" `WantOps`/`OpsPush` round takes (see
/// `super::sync`'s own module doc), which never re-sends an object or key
/// grant it already sent once.
#[test]
fn pending_message_keeps_object_and_key_grant_until_admitted() {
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
        .import_operations(
            room_id,
            space_ops(&owner.app, room_id),
            Vec::new(),
            Vec::new(),
        )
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
            importer_account,
            accept_op.unsigned.operation_id,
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

    let grant_id = channel_grant_id(&owner.app, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, grant_id);
    let lane_ops = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read writer lane operations");
    let opened_op = lane_ops
        .iter()
        .find(|op| op.unsigned.id_body.operation_kind == RoomOperationKind::WRITER_LANE_CONTROL)
        .cloned()
        .expect("writer lane OPENED operation exists");
    let message_op = lane_ops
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
    let grant = owner
        .app
        .store()
        .room_scoped_key_grant(object_id, importer.device().device_id())
        .expect("read key grant")
        .expect("importer device has a key grant");

    // Round 1: push the `MESSAGE` alone, with its object and key grant, but
    // *without* its lane's own `OPENED` operation. This is exactly the
    // scenario the fix targets: the message is pending on a missing
    // reference, and the object/key grant supplied alongside it must not
    // be silently dropped just because they cannot be committed yet.
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![message_op.clone()], vec![object], vec![grant])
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

    // Round 2: push only the `OPENED` operation -- no object, no key grant,
    // exactly like a real "chase" `WantOps`/`OpsPush` round that names only
    // the missing reference. The fix must resolve round 1's buffered
    // object/grant from the pending entry itself and commit them alongside
    // the now-admitted message.
    let report = importer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![opened_op], Vec::new(), Vec::new())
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
        super::ScopedMessageContent::Text("hello pending".to_string())
    );
}
