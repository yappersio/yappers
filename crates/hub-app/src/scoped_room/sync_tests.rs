//! In-process tests for ADR 0055 plan slice S11b1: the scoped session sync
//! loop, over `hub_net::scoped_link::MemoryNetwork` with a paused clock. No
//! real network, iroh endpoint bind (beyond the throwaway one
//! `TestAccount::create`/`TestAccount::restart` bind purely to extract an
//! `Arc<DeviceKeyBundle>`; see that struct's own doc), or account network
//! runtime is started anywhere in this file. `TestAccount` is trimmed from
//! `scoped_room::tests::TestAccount` to exactly what this file needs, per
//! that module's own doc comment about copying rather than sharing across
//! sibling test modules.
//!
//! Every multi-account scenario below bootstraps a Space and (where needed)
//! a channel through the exact S6/S10 in-process authoring/import path
//! `scoped_room::tests`/`scoped_room::projection_tests` already use --
//! never through this slice's own sync loop, and never through S11b2's
//! (not-yet-built) invitee join exchange. `join_space` deliberately imports
//! only the Space-governance operations the invitee needs to construct and
//! get its own `TARGET_INVITE_ACCEPTED` admitted by the owner; the channel,
//! its access grant, and every message are authored by the owner alone and
//! never handed to the other account any other way, so a test asserting the
//! other account "learns" them is provably exercising the sync loop under
//! test, not the bootstrap helpers.

use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn unadmitted_authority_cap_evicts_oldest_and_accepts_it_again() {
    let account = TestAccount::create("as7-unadmitted").await;
    let room = |index: u64| {
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&index.to_be_bytes());
        RoomId::from_bytes(bytes)
    };
    let runtime = &account.app.scoped_room_runtime;
    for index in 1..=257 {
        let authority = account
            .app
            .scoped_rooms()
            .local_account_authority(room(index))
            .unwrap();
        runtime.hold_unadmitted(authority);
    }
    assert!(
        runtime
            .take_unadmitted(room(1), account.account_id())
            .is_none()
    );
    for index in 2..=257 {
        assert!(
            runtime
                .take_unadmitted(room(index), account.account_id())
                .is_some()
        );
    }
    let refetched = account
        .app
        .scoped_rooms()
        .local_account_authority(room(1))
        .unwrap();
    runtime.hold_unadmitted(Arc::clone(&refetched));
    runtime.hold_unadmitted(Arc::clone(&refetched));
    assert!(Arc::ptr_eq(
        &runtime
            .take_unadmitted(room(1), account.account_id())
            .unwrap(),
        &refetched
    ));
    assert!(
        runtime
            .take_unadmitted(room(1), account.account_id())
            .is_none(),
        "replacement does not consume two slots"
    );
}

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_message_payload::CHANNEL_MESSAGE_TEXT_BYTES,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::{decode_canonical_body, encode_canonical_body},
    content::ContentFileName,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::{ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES, ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH},
    message::MessageType,
    room_operation::RoomOperationKind,
    room_scope::{
        RoomScopeIdBody, RoomScopeKind, RoomScopedWriterLaneIdBody, derive_room_scope_id,
    },
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedAdmittedOpsList, RoomScopedAttachmentPermitGrant,
        RoomScopedAttachmentPermitRefusal, RoomScopedAttachmentPermitResult,
        RoomScopedAuthorityEnvelopes, RoomScopedAuthorityRequestNonce,
        RoomScopedAuthorityResponsePage, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedObjectBatch, RoomScopedObjectPush, derive_room_scoped_gossip_topic,
    },
    room_scoped_writer::{
        RoomScopedSegmentIdBody, RoomScopedWriterActionKind, RoomScopedWriterOpenedAction,
    },
    space_blob_get::{SpaceBlobChunkRange, SpaceBlobChunkRanges},
    wire::{ContentType, RoomScopedAttachmentPermitNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, FilesystemBlobStore, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    read_frame_generic, translate_space_blob_get, write_frame_generic,
};
use hub_store::{LocalIdentity, RoomScopedAdmissionObject};
use iroh_blobs::protocol::{ChunkRanges, ChunkRangesExt, GetRequest};

use crate::{HubApp, InitialVaultProtector};

use super::{
    MAX_SCOPED_MESSAGE_PAGE_MESSAGES, ScopedAttachmentPermitRequestError,
    ScopedMessageAttachmentReference, ScopedMessageContent, ScopedMessageDelivery,
    ScopedMessagePageRequest, ScopedMessageSent, ScopedMessageView, ScopedOutgoingAttachment,
    admission::ScopedNewlyAdmitted, attachment_permit::ScopedAttachmentPermitOutcome, authoring,
    delivery, governance, index, scoped_session_accept, scoped_session_initiate, sync,
};

// P6-S1: permit authorization and request rate, on this file's helpers.
#[path = "attachment_permit_tests.rs"]
mod attachment_permit_tests;

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Unlike this struct's own pre-S23c2a shape, `device` is an owned
/// `Arc<DeviceKeyBundle>` (obtained the same way `session_runtime_tests.rs`'s
/// own `TestAccount` already does, by binding one throwaway `LocalOnly`
/// endpoint purely to move the device out of its vault session) rather than
/// a borrow through `UnlockedLocalDevice`: `sync::spawn_scoped_sync`/
/// `sync::spawn_from_established_stream` must move a device into the
/// session task they spawn, and `DeviceKeyBundle` has no `Clone`, so an
/// `Arc` is the only way to share it. `.device()` keeps returning a bare
/// `&DeviceKeyBundle` for every call site here that only ever needs to
/// borrow it. `restart` (needed only by this file's own cold-epoch-key-cache
/// test) is a trimmed copy of `tests.rs`'s own same-named method, adapted to
/// re-bind afterward the same way `create` does.
struct TestAccount {
    dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    password: String,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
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
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        Self {
            dir,
            app,
            identity,
            device,
            password: password.to_owned(),
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        &self.device
    }

    fn device_arc(&self) -> Arc<DeviceKeyBundle> {
        Arc::clone(&self.device)
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    /// The account's root, unlocked with its password: the ceremony an ownership
    /// offer or acceptance asks for (ADR 0063 F7).
    fn root(&self) -> hub_crypto::RootVaultSession {
        self.app
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(self.account_id(), hub_crypto::VaultRecordKind::Root),
                &VaultPassword::new(&self.password),
                1_000,
            )
            .expect("unlock the account root")
    }

    /// The iroh endpoint this device's manifest entry names (TH-35).
    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }

    /// Closes this account's `HubApp` and reopens it from the same
    /// directory, exactly like a process restart -- ADR 0055 plan slice
    /// S23c2a's own cold-cache test needs this: reopening constructs a
    /// brand new `registry::ScopedRoomRuntime`, so its in-process channel
    /// epoch key cache starts genuinely empty, while every durable fact
    /// (the channel's self-sealed epoch key grant, custody, the attachment
    /// origin and the message referencing it) survives on disk. Mirrors
    /// `tests.rs`'s own `restart`, plus re-binding a fresh throwaway
    /// endpoint for the reopened device's own `Arc`, the same way `create`
    /// does.
    async fn restart(self, now_ms: u64) -> Self {
        let TestAccount {
            dir, password, app, ..
        } = self;
        // Release the data directory lock exactly like a process exit
        // before reopening; `device` (and the endpoint node it came from)
        // is already dropped by the destructuring above.
        drop(app);
        Self::reopen(dir, password, now_ms).await
    }

    /// SP-4: [`Self::restart`] after a crash rather than a clean exit. The
    /// app goes on a thread that is panicking, so its store's database
    /// writes nothing as it closes -- redb skips its closing commit and
    /// header -- and what was committed without waiting for the disk is
    /// lost, as a killed process loses it.
    async fn crash_and_restart(self, now_ms: u64) -> Self {
        let TestAccount {
            dir,
            password,
            app,
            device,
            ..
        } = self;
        drop(device);
        assert_eq!(Arc::strong_count(&app), 1, "nothing else holds the app");
        let crashed = std::thread::spawn(move || {
            let _app = app;
            panic!("simulated crash: the app goes without closing its store");
        })
        .join();
        assert!(crashed.is_err());
        Self::reopen(dir, password, now_ms).await
    }

    /// Opens the account kept in `dir` again, unlocked with `password`.
    async fn reopen(dir: tempfile::TempDir, password: String, now_ms: u64) -> Self {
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
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        Self {
            dir,
            app,
            identity,
            device,
            password,
        }
    }
}

/// TH-35: one connected pair of `ScopedLink`s between two given endpoints --
/// the ones two devices' manifest entries name, as a session requires.
async fn dial_between(
    network: &MemoryNetwork,
    dialer_id: hub_core::ids::IrohEndpointId,
    listener_id: hub_core::ids::IrohEndpointId,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let listener_public =
        iroh::EndpointId::from_bytes(listener_id.as_bytes()).expect("a valid endpoint key");
    let listener = network.listen(listener_id, ROOM_SCOPED_SESSION_ALPN);
    let dialer = network.dialer(dialer_id);
    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(
            iroh::EndpointAddr::new(listener_public),
            ROOM_SCOPED_SESSION_ALPN
        ),
        listener.accept()
    );
    (
        dial_result.expect("dial scoped link"),
        accept_result.expect("accept scoped link"),
    )
}

/// Attachment serving checks the current manifest's authenticated device
/// endpoint, so these MemoryNetwork links use the actual account identities.
async fn dial_account_pair(
    network: &MemoryNetwork,
    dialer_account: &TestAccount,
    listener_account: &TestAccount,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let listener_id = listener_account.identity.iroh_endpoint_id();
    let listener_public = iroh::EndpointId::from_bytes(listener_id.as_bytes())
        .expect("the authorized device endpoint is valid");
    let listener = network.listen(listener_id, ROOM_SCOPED_SESSION_ALPN);
    let dialer = network.dialer(dialer_account.identity.iroh_endpoint_id());
    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(
            iroh::EndpointAddr::new(listener_public),
            ROOM_SCOPED_SESSION_ALPN
        ),
        listener.accept()
    );
    (
        dial_result.expect("dial the authorized account endpoint"),
        accept_result.expect("accept the authorized account endpoint"),
    )
}

fn space_ops(app: &Arc<HubApp>, room_id: RoomId) -> Vec<SignedRoomScopedOperation> {
    authoring::fetch_scope_operations(app.store(), authoring::space_scope(room_id))
        .expect("read space scope operations")
}

/// Every account in `accounts` registers the current account authority of every other, so a
/// membership or title record it later imports verifies against a known manifest.
fn register_all(accounts: &[&TestAccount], room_id: RoomId) {
    for from in accounts {
        let authority = from
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("local account authority");
        for to in accounts {
            if from.account_id() != to.account_id() {
                to.app
                    .scoped_rooms()
                    .register_account_authority(authority.clone());
            }
        }
    }
}

/// Imports `from`'s whole Space scope into `to`.
fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&from.app, room_id), Vec::new())
        .expect("import the Space scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// The Space's folded governance as `account` holds it.
fn space_state(account: &TestAccount, room_id: RoomId) -> Arc<hub_room::GovernanceState> {
    governance::state(&account.app, room_id).expect("read the Space governance")
}

/// `owner` offers the Space to `heir`, which accepts; both hold the handover.
fn hand_over(owner: &TestAccount, heir: &TestAccount, room_id: RoomId, at: u64) {
    let offer = owner
        .app
        .scoped_rooms()
        .offer_ownership(
            owner.device(),
            owner.root().root(),
            room_id,
            heir.account_id(),
            at,
        )
        .expect("the owner offers the Space");
    import_space(owner, heir, room_id);
    heir.app
        .scoped_rooms()
        .accept_ownership(heir.device(), heir.root().root(), room_id, offer, at + 5)
        .expect("the heir accepts the Space");
    import_space(heir, owner, room_id);
}

/// Creates a Space as `owner`, invites `member`, and admits exactly the
/// S6/S10 bootstrapping needed for `member` to exist as a Space member from
/// `owner`'s own point of view: `member` imports only the Space-governance
/// operations required to construct and get its own `TARGET_INVITE_ACCEPTED`
/// admitted into `owner`'s store. Returns the room id and that acceptance's
/// operation id (the exact membership incarnation a channel-access grant
/// must name). No channel exists yet.
fn join_space(
    owner: &TestAccount,
    member: &TestAccount,
    base_ms: u64,
) -> (RoomId, RoomOperationId) {
    let member_account = member.account_id();
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("member local authority"),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, base_ms + 10)
        .expect("invite member");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 20)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 30)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    (room_id, accept_op.unsigned.operation_id)
}

/// [`join_space`]'s own invite/import/request/accept steps, minus creating
/// the Space itself -- ADR 0055 plan slice S27a -- so a *second* (or third)
/// member can join a room `join_space` (or an earlier call to this same
/// helper) already created. Returns the acceptance's own operation id.
fn invite_and_join(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    base_ms: u64,
) -> RoomOperationId {
    let member_account = member.account_id();

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("member local authority"),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, base_ms + 10)
        .expect("invite member");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 20)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 30)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    accept_op.unsigned.operation_id
}

/// [`join_space`], plus a channel `owner` creates, grants `member` access
/// to, and opens its own writer lane in. `member` is told about none of
/// this directly -- the sync loop under test is what must deliver it.
fn setup_pending_channel(
    owner: &TestAccount,
    member: &TestAccount,
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let member_account = member.account_id();
    let (room_id, accept_operation_id) = join_space(owner, member, base_ms);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 40)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            base_ms + 50,
        )
        .expect("grant member channel access");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, base_ms + 60)
        .expect("open owner's writer lane");
    (room_id, channel_id)
}

/// Like [`setup_pending_channel`], but for `owner` plus every account in
/// `members` (ADR 0055 plan slice S27c): one Space and one channel, each
/// member invited and admitted through [`invite_and_join`] and granted the
/// channel, all into `owner`'s own store only. Every pair registers the
/// other's own account authority before anyone joins: each join imports the
/// Space scope, which already holds the earlier members' acceptances, and
/// admitting those needs their authors' authority. Adapted from
/// `session_runtime_tests.rs`'s own helper of the same name, per this
/// file's copying convention (see the module doc).
fn join_space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() == b.account_id() {
                continue;
            }
            a.app.scoped_rooms().register_account_authority(
                b.app
                    .scoped_rooms()
                    .local_account_authority(room_id)
                    .expect("peer local authority"),
            );
        }
    }
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, base_ms + 20)
        .expect("open owner's writer lane");

    let mut step_ms = base_ms + 100;
    for member in members {
        let accept_operation_id = invite_and_join(owner, member, room_id, step_ms);
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                owner.device(),
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: accept_operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 40,
            )
            .expect("grant member channel access");
        step_ms += 100;
    }
    (room_id, channel_id)
}

/// The membership incarnation `subject_account_id` writes under in
/// `channel_id` -- its writer lane there (ADR 0055 plan slice S34b) -- read
/// back out of `account`'s own folded state. Mirrors `tests.rs`'s own
/// `channel_lane` helper.
fn channel_lane(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject_account_id: AccountId,
) -> RoomOperationId {
    let state = governance::state(&account.app, room_id).expect("read the Space's governance");
    state
        .channel_lane_basis(channel_id, subject_account_id)
        .expect("account holds access to the channel")
}

/// `author_account_id`'s complete writer lane for `channel_id` (its
/// `OPENED` control operation plus every message so far), alongside each
/// message's channel object, in exactly the shape
/// [`sync::process_inbound_ops_push`] takes. Mirrors `projection_tests.rs`'s
/// own `move_writer_lane`, returning the payload instead of importing it
/// through a different app.
fn writer_lane_payload(
    app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    lane: RoomOperationId,
) -> (Vec<SignedRoomScopedOperation>, Vec<RoomScopedObjectPush>) {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, lane);
    let ops = authoring::fetch_scope_operations(app.store(), writer).expect("read writer lane");
    let mut objects = Vec::new();
    for operation in &ops {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication = decode_scoped_channel_publication(operation).expect("decode publication");
        let object_id =
            derive_channel_object_commitment_digest(&publication.commitment).expect("object id");
        if let Some(object) = app
            .store()
            .room_scoped_object(object_id)
            .expect("read object")
        {
            objects.push(RoomScopedObjectPush {
                commitment: object.commitment,
                ciphertext: BoundedBytes::new(object.ciphertext).expect("bound ciphertext"),
            });
        }
    }
    (ops, objects)
}

/// A signed writer-lane `OPENED` at `seq` under `membership`, after
/// `previous`: the sync tests' copy of the index tests' forged-operation
/// helper, for building real forks without a second device.
fn forged_lane_opened(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    membership: RoomOperationId,
    seq: u64,
    previous: Option<RoomOperationId>,
    nonce: [u8; 32],
) -> SignedRoomScopedOperation {
    let writer = authoring::writer_scope(room_id, channel_id, account.account_id(), membership);
    let segment = RoomScopedSegmentIdBody {
        version: WireVersion::new(),
        writer_lane: RoomScopedWriterLaneIdBody {
            version: WireVersion::new(),
            scope: writer,
            device_id: account.device.device_id(),
            device_generation: account.device.generation(),
        },
        segment_sequence: 1,
        predecessor_segment_ids: BoundedVec::new(Vec::new()).expect("no predecessor"),
        branch_nonce: nonce,
    };
    let action = RoomScopedWriterOpenedAction {
        version: WireVersion::new(),
        kind: RoomScopedWriterActionKind::OPENED,
        next_segment: segment,
        ext: Default::default(),
    };
    let manifest_id = account
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("the account's authority")
        .current_manifest()
        .manifest_id;
    let id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope: writer,
        author_account_id: account.account_id(),
        author_device_id: account.device.device_id(),
        author_device_generation: account.device.generation(),
        author_manifest_id: manifest_id,
        author_seq: seq,
        previous_operation_id: previous,
        causal_parents: BoundedVec::new(Vec::new()).expect("no causal parents"),
        authority: authoring::writer_authority(room_id, channel_id, membership)
            .expect("the lane's authority"),
        created_at_ms: 1_150 + seq,
        operation_kind: RoomOperationKind::WRITER_LANE_CONTROL,
        operation_body: BoundedBytes::new(encode_canonical_body(&action).expect("encode"))
            .expect("bound the body"),
    };
    let operation_id = derive_room_scoped_operation_id(&id_body).expect("derive the id");
    account
        .device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })
        .expect("sign the forged operation")
}

/// S3: two peers holding different forks above one floor digest the channel
/// topic alike.
#[tokio::test]
async fn peers_holding_different_forks_of_one_lane_have_equal_digests() {
    let owner = TestAccount::create("s3-sync-digest-owner").await;
    let member = TestAccount::create("s3-sync-digest-member").await;
    let observer = TestAccount::create("s3-sync-digest-observer").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &observer], 1_000);
    let channel_history = authoring::fetch_scope_operations(
        owner.app.store(),
        authoring::channel_scope(room_id, channel_id),
    )
    .expect("read the channel history");
    for account in [&member, &observer] {
        account
            .app
            .scoped_rooms()
            .import_operations(room_id, channel_history.clone(), Vec::new())
            .expect("import the channel history");
    }
    let owner_lane = channel_lane(&owner, room_id, channel_id, owner.account_id());
    let owner_lane_ops = writer_lane_payload(
        &owner.app,
        room_id,
        channel_id,
        owner.account_id(),
        owner_lane,
    )
    .0;
    observer
        .app
        .scoped_rooms()
        .import_operations(room_id, owner_lane_ops, Vec::new())
        .expect("import the owner's lane");
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1_100)
        .expect("open the member's lane");
    let lane = channel_lane(&member, room_id, channel_id, member.account_id());
    let base = writer_lane_payload(&member.app, room_id, channel_id, member.account_id(), lane).0;
    for account in [&owner, &observer] {
        let report = account
            .app
            .scoped_rooms()
            .import_operations(room_id, base.clone(), Vec::new())
            .expect("import the member's lane");
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    let first = base
        .iter()
        .find(|operation| operation.unsigned.id_body.author_seq == 1)
        .expect("the lane's opening")
        .unsigned
        .operation_id;
    let mut chain = vec![first];
    let mut operations = Vec::new();
    for seq in 2_u64..=10 {
        let mut nonce = [0x61; 32];
        nonce[..8].copy_from_slice(&seq.to_le_bytes());
        let operation = forged_lane_opened(
            &member,
            room_id,
            channel_id,
            lane,
            seq,
            chain.last().copied(),
            nonce,
        );
        chain.push(operation.unsigned.operation_id);
        operations.push(operation);
    }
    let fork = |seq: u64, byte: u8| {
        forged_lane_opened(
            &member,
            room_id,
            channel_id,
            lane,
            seq,
            Some(chain[usize::try_from(seq).unwrap() - 2]),
            [byte; 32],
        )
    };
    let low = fork(3, 0x62);
    let high_a = fork(9, 0x63);
    let high_b = fork(8, 0x64);
    for account in [&owner, &observer] {
        account
            .app
            .scoped_rooms()
            .admit_batch(room_id, operations.clone(), Vec::new())
            .expect("admit the shared chain");
        account
            .app
            .scoped_rooms()
            .admit_batch(room_id, vec![low.clone()], Vec::new())
            .expect("admit the shared floor");
    }
    owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![high_a], Vec::new())
        .expect("admit the owner's fork");
    observer
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![high_b], Vec::new())
        .expect("admit the observer's fork");
    let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)).unwrap();
    assert_eq!(
        sync::topic_heads_digest(owner.app.store(), room_id, topic).unwrap(),
        sync::topic_heads_digest(observer.app.store(), room_id, topic).unwrap()
    );
}

/// S3: the heads frame names a forked chain's floor proof, and a peer that
/// pulls it ends on the same floor and digest.
#[tokio::test]
async fn a_peer_that_does_not_know_a_fork_learns_its_floor() {
    let owner = TestAccount::create("s3-sync-learn-owner").await;
    let member = TestAccount::create("s3-sync-learn-member").await;
    let observer = TestAccount::create("s3-sync-learn-observer").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&member, &observer], 1_000);
    let channel_history = authoring::fetch_scope_operations(
        owner.app.store(),
        authoring::channel_scope(room_id, channel_id),
    )
    .expect("read the channel history");
    for account in [&member, &observer] {
        account
            .app
            .scoped_rooms()
            .import_operations(room_id, channel_history.clone(), Vec::new())
            .expect("import the channel history");
    }
    let owner_lane = channel_lane(&owner, room_id, channel_id, owner.account_id());
    let owner_lane_ops = writer_lane_payload(
        &owner.app,
        room_id,
        channel_id,
        owner.account_id(),
        owner_lane,
    )
    .0;
    observer
        .app
        .scoped_rooms()
        .import_operations(room_id, owner_lane_ops, Vec::new())
        .expect("import the owner's lane");
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 1_100)
        .expect("open the member's lane");
    let lane = channel_lane(&member, room_id, channel_id, member.account_id());
    let scope = authoring::writer_scope(room_id, channel_id, member.account_id(), lane);
    let scope_id = derive_room_scope_id(&scope).unwrap();
    let base = writer_lane_payload(&member.app, room_id, channel_id, member.account_id(), lane).0;
    for account in [&owner, &observer] {
        let report = account
            .app
            .scoped_rooms()
            .import_operations(room_id, base.clone(), Vec::new())
            .expect("import the member's lane");
        assert!(report.rejected.is_empty(), "{report:?}");
    }
    let first = base
        .iter()
        .find(|operation| operation.unsigned.id_body.author_seq == 1)
        .expect("the lane's opening")
        .unsigned
        .operation_id;
    let mut chain = vec![first];
    let mut operations = Vec::new();
    for seq in 2_u64..=6 {
        let mut nonce = [0x71; 32];
        nonce[..8].copy_from_slice(&seq.to_le_bytes());
        let operation = forged_lane_opened(
            &member,
            room_id,
            channel_id,
            lane,
            seq,
            chain.last().copied(),
            nonce,
        );
        chain.push(operation.unsigned.operation_id);
        operations.push(operation);
    }
    let fork = forged_lane_opened(
        &member,
        room_id,
        channel_id,
        lane,
        5,
        Some(chain[3]),
        [0x72; 32],
    );
    for account in [&owner, &observer] {
        account
            .app
            .scoped_rooms()
            .admit_batch(room_id, operations.clone(), Vec::new())
            .expect("admit the shared chain");
    }
    owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![fork], Vec::new())
        .expect("the owner admits the fork");
    assert!(
        index::lane_sync_heads(observer.app.store(), room_id, scope_id)
            .expect("read the observer's lane")
            .is_none(),
        "the observer does not know the fork yet"
    );
    let frames = sync::heads_frames(owner.app.store(), scope).expect("the owner's heads frame");
    let proof: Vec<RoomOperationId> = frames
        .iter()
        .flat_map(|frame| match &frame.kind {
            RoomScopedFrameKind::Heads { heads, .. } => heads.as_slice().to_vec(),
            _ => Vec::new(),
        })
        .collect();
    let missing: Vec<SignedRoomScopedOperation> = proof
        .iter()
        .filter_map(|operation_id| {
            owner
                .app
                .store()
                .room_scoped_durable_operation(scope_id, *operation_id)
                .expect("read the owner's operation")
        })
        .filter(|operation| {
            observer
                .app
                .store()
                .room_scoped_durable_operation(scope_id, operation.unsigned.operation_id)
                .expect("read the observer's operation")
                .is_none()
        })
        .collect();
    assert!(!missing.is_empty(), "the heads frame names no fork proof");
    observer
        .app
        .scoped_rooms()
        .admit_batch(room_id, missing, Vec::new())
        .expect("the observer pulls the proof");
    let owner_heads = index::lane_sync_heads(owner.app.store(), room_id, scope_id)
        .expect("read the owner's lane")
        .expect("the owner's chain is forked");
    let observer_heads = index::lane_sync_heads(observer.app.store(), room_id, scope_id)
        .expect("read the observer's lane")
        .expect("the observer learned the fork");
    assert_eq!(owner_heads.digest, observer_heads.digest);
    let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)).unwrap();
    assert_eq!(
        sync::topic_heads_digest(owner.app.store(), room_id, topic).unwrap(),
        sync::topic_heads_digest(observer.app.store(), room_id, topic).unwrap()
    );
}

/// S10: an `Objects` frame loses only the objects of a withheld topic, not
/// the whole frame; a frame carrying nothing else is still withheld.
#[tokio::test]
async fn objects_frame_withholds_only_the_lost_topics_objects() {
    let owner = TestAccount::create("s10-objects-owner").await;
    let member = TestAccount::create("s10-objects-member").await;
    let (room_id, channel_a) = join_space_with_members(&owner, &[&member], 1_000);
    let channel_b = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "second", 1_500)
        .expect("create the second channel");
    for (channel_id, text, at) in [(channel_a, "first", 2_000), (channel_b, "second", 2_010)] {
        owner
            .app
            .scoped_rooms()
            .send_text(owner.device(), room_id, channel_id, text, at)
            .expect("the owner sends");
    }
    let payload = |channel_id: RoomChannelId| {
        let lane = channel_lane(&owner, room_id, channel_id, owner.account_id());
        writer_lane_payload(&owner.app, room_id, channel_id, owner.account_id(), lane).1
    };
    let objects_a = payload(channel_a);
    let objects_b = payload(channel_b);
    assert!(!objects_a.is_empty() && !objects_b.is_empty());
    let lost = derive_room_scoped_gossip_topic(&authoring::channel_scope(room_id, channel_a))
        .expect("derive the lost channel's topic")
        .expect("the channel has a gossip topic");
    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    queue.withhold_topics(&[lost]);
    let objects =
        RoomScopedObjectBatch::new([objects_a.clone(), objects_b.clone()].concat()).unwrap();
    assert!(
        queue
            .enqueue_bulk(RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::Objects { objects },
            })
            .unwrap()
    );
    let written = frames.try_recv().expect("the partial frame is queued");
    let RoomScopedFrameKind::Objects { objects } = &written.frame.kind else {
        panic!("expected Objects");
    };
    assert_eq!(objects.len(), objects_b.len());
    assert_eq!(
        objects
            .as_slice()
            .iter()
            .map(|object| &object.commitment)
            .collect::<Vec<_>>(),
        objects_b
            .iter()
            .map(|object| &object.commitment)
            .collect::<Vec<_>>()
    );
    let only_lost = RoomScopedObjectBatch::new(objects_a).unwrap();
    assert!(
        !queue
            .enqueue_bulk(RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::Objects { objects: only_lost },
            })
            .unwrap(),
        "a frame of only withheld objects is dropped whole"
    );
}

fn has_message_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> bool {
    let Ok(page) = account.app.scoped_rooms().messages(
        account.device(),
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    ) else {
        return false;
    };
    page.messages.iter().any(|message| {
        matches!(
            &message.content,
            ScopedMessageContent::Available { text: Some(value), .. } if value == text
        )
    })
}

/// ADR 0055 plan slice S21: like [`has_message_text`], but also requires
/// [`super::ScopedMessageView::edited`] -- so a convergence check waiting
/// on an edit's *new* text cannot be satisfied by a coincidence (a second,
/// unrelated message that happens to carry the same text and was never
/// edited at all).
fn has_edited_message_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
) -> bool {
    let Ok(page) = account.app.scoped_rooms().messages(
        account.device(),
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    ) else {
        return false;
    };
    page.messages.iter().any(|message| {
        message.edited
            && matches!(
                &message.content,
                ScopedMessageContent::Available { text: Some(value), .. } if value == text
            )
    })
}

/// ADR 0055 plan slice S21: whether `create_operation_id`'s own message
/// currently projects as deleted for `account`.
fn has_deleted_message(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> bool {
    let Ok(page) = account.app.scoped_rooms().messages(
        account.device(),
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    ) else {
        return false;
    };
    page.messages.iter().any(|message| {
        message.create_operation_id == create_operation_id
            && matches!(message.content, ScopedMessageContent::Deleted)
    })
}

/// Hard ceiling embedded in [`wait_for`] itself (virtual time), so it can
/// never hang unboundedly regardless of caller. A caller that wants a
/// tighter, more specific bound (to fail fast while debugging a particular
/// scenario) wraps its own call in a shorter `tokio::time::timeout` on top
/// of this.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// Polls `condition`, sleeping between checks with [`tokio::time::sleep`]
/// rather than cooperatively yielding. This matters under a paused clock:
/// a `yield_now`-based loop keeps the whole runtime "busy" (something is
/// always immediately runnable), which prevents Tokio's own auto-advance
/// from ever kicking in, so a genuinely stalled condition is only
/// discovered after this function's own loop bound is exhausted --
/// spinning through `condition()` (here, a real store/projection query)
/// for however many iterations that takes in *real* wall-clock time. A
/// `sleep`-based wait instead registers a timer each round: once every
/// task in the runtime is truly idle, auto-advance jumps the virtual clock
/// straight to the next deadline, so a stall surfaces in milliseconds of
/// real time bounded by [`WAIT_FOR_HARD_BOUND`] of virtual time, and real
/// progress (frame IO, broadcast wake-ups) still preempts the sleep the
/// moment it happens.
async fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if condition() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition never became true within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Cooperatively yields long enough for any already-queued, non-timer work
/// (frame IO, broadcast delivery) to settle, without advancing the clock.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn member_catches_up_missing_history_on_connect() {
    let owner = TestAccount::create("s11b1-owner-1").await;
    let member = TestAccount::create("s11b1-member-1").await;

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "hello from owner",
            1_100,
        )
        .expect("owner sends text");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );

    // Bounded overall (30 virtual seconds, well under `WAIT_FOR_HARD_BOUND`)
    // so a stall here fails fast with a clear error instead of spinning to
    // `wait_for`'s own much longer ceiling.
    let converged = tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| has_message_text(&member, room_id, channel_id, "hello from owner")),
    )
    .await;
    converged.expect("member converged on owner's pre-existing history within 30 virtual seconds");

    let page = member
        .app
        .scoped_rooms()
        .messages(
            member.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("member reads messages");
    assert_eq!(
        page.messages.len(),
        1,
        "no duplicate or extra messages: {page:?}"
    );

    let _ = owner_handle.stop().await;
    let _ = member_handle.stop().await;
}

/// OWN-01: a member that was offline for a handover fetches and applies the title records on
/// catch-up, so it sees the new owner.
#[tokio::test(start_paused = true)]
async fn an_offline_member_learns_the_new_owner_on_catch_up() {
    let owner = TestAccount::create("own01-owner").await;
    let heir = TestAccount::create("own01-heir").await;
    let member = TestAccount::create("own01-member").await;
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create the Space")
        .room_id;
    register_all(&[&owner, &heir, &member], room_id);
    invite_and_join(&owner, &heir, room_id, 1_100);
    invite_and_join(&owner, &member, room_id, 1_200);
    hand_over(&owner, &heir, room_id, 2_000);

    assert_eq!(
        space_state(&member, room_id).owner_account_id(),
        Some(owner.account_id()),
        "the member starts with the old owner"
    );
    assert_eq!(
        space_state(&heir, room_id).owner_account_id(),
        Some(heir.account_id())
    );

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), heir.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            4_000
        ),
        scoped_session_accept(&heir.app, acceptor_link.clone(), heir.device(), 4_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let heir_handle = sync::spawn_scoped_sync(
        Arc::clone(&heir.app),
        acceptor_link,
        acc.expect("heir accepts"),
        heir.device_arc(),
    );

    let converged = tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| space_state(&member, room_id).owner_account_id() == Some(heir.account_id())),
    )
    .await;
    converged.expect("the offline member applied the handover on catch-up");

    let _ = member_handle.stop().await;
    let _ = heir_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn live_message_reaches_connected_peer() {
    let owner = TestAccount::create("s11b1-owner-2").await;
    let member = TestAccount::create("s11b1-member-2").await;

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );

    // Let the initial (empty) catch-up round settle before authoring
    // anything, so the assertion below is unambiguously about live push,
    // never the on-connect exchange.
    settle().await;

    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "live hello", 2_500)
        .expect("owner sends text");

    // No `tokio::time::advance` anywhere in this test: convergence here can
    // only come from real (non-timer) work, i.e. the live broadcast, since
    // the 30s anti-entropy interval never fires under a paused clock that
    // nothing here advances.
    wait_for(|| has_message_text(&member, room_id, channel_id, "live hello")).await;

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn partition_then_heal_recovers_via_anti_entropy() {
    let owner = TestAccount::create("s11b1-owner-3").await;
    let member = TestAccount::create("s11b1-member-3").await;

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let member_core_id = member.endpoint_id();
    let owner_core_id = owner.endpoint_id();

    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    settle().await;

    // `MemoryNetwork::partition` closes the link (new dials fail, and every
    // session watching `ScopedLink::closed` ends); it does not, by its own
    // documented behaviour, tear down an already-open stream's bytes, which
    // is exactly why `run_scoped_sync_loop` races `link.closed()` directly
    // rather than only ever discovering this through a stream read/write
    // failure.
    network.partition(member_core_id, owner_core_id);
    settle().await;

    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "during partition",
            3_000,
        )
        .expect("owner sends text while partitioned");
    settle().await;
    assert!(
        !has_message_text(&member, room_id, channel_id, "during partition"),
        "must not have reached member while partitioned"
    );

    // Both sessions' own links already ended on their own once partitioned;
    // this just drains their (already-stored, `LinkClosed`) results.
    let _ = owner_handle.stop().await;
    let _ = member_handle.stop().await;

    network.heal(member_core_id, owner_core_id);
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            4_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 4_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member re-initiates after heal"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner re-accepts after heal"),
        owner.device_arc(),
    );

    // The new session's own "on start" heads round reconciles both sides;
    // advancing past one full interval also runs an anti-entropy round of
    // heads digests (ADR 0055 plan slice M11e), proving the periodic path
    // itself never panics or stalls, on top of the convergence `wait_for`
    // checks.
    tokio::time::advance(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + Duration::from_millis(1)).await;
    wait_for(|| has_message_text(&member, room_id, channel_id, "during partition")).await;

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

#[tokio::test]
async fn peer_without_channel_access_gets_no_channel_heads() {
    let owner = TestAccount::create("s11b1-owner-4").await;
    let member = TestAccount::create("s11b1-member-4").await;
    let member_account = member.account_id();

    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);
    owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room_id, "general", &[], 1_040)
        .expect("create a private channel");

    let visible = sync::visible_scopes_for_peer(&owner.app, room_id, member_account)
        .expect("compute visibility");
    assert!(
        visible
            .iter()
            .any(|scope| scope.kind == RoomScopeKind::SPACE_GOVERNANCE),
        "a Space member always sees the Space scope: {visible:?}"
    );
    assert!(
        !visible
            .iter()
            .any(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY),
        "no channel access grant must mean no channel scope is visible: {visible:?}"
    );
}

/// ADR 0055 plan slice S27c: one device serves three inbound member
/// sessions for the same room at once and keeps every one of them. Each
/// responder session used to hold one of its room's two legacy
/// recovery-budget permits for its whole life, so the third was closed
/// `BUSY` right after its handshake; decision 24's inbound cap is now the
/// only admission limit on a member session, and it lives in the session
/// runtime, never in this loop (see `sync.rs`'s own "Inbound admission
/// control"). Each member dials the owner, the owner serves all three, and
/// one live message the owner then sends reaches all three. Arrival is a
/// cheap point lookup of the message's own operation in each member's store,
/// raced against every session on both sides, so a session that ends fails
/// this test at once with its own error instead of waiting out a bound.
#[tokio::test(start_paused = true)]
async fn owner_serves_three_inbound_member_sessions_at_once() {
    let owner = TestAccount::create("s27c-owner-1").await;
    let member_1 = TestAccount::create("s27c-member-1").await;
    let member_2 = TestAccount::create("s27c-member-2").await;
    let member_3 = TestAccount::create("s27c-member-3").await;
    let owner_account = owner.account_id();
    let members = [&member_1, &member_2, &member_3];
    let (room_id, channel_id) = join_space_with_members(&owner, &members, 1_000);

    let network = MemoryNetwork::new();
    let mut handles: Vec<(String, sync::ScopedSyncHandle)> = Vec::new();
    for (index, member) in members.iter().enumerate() {
        // Every member dials the same listener seed: one device accepting
        // every dial.
        let (dialer_link, acceptor_link) =
            dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
        let (init, acc) = tokio::join!(
            scoped_session_initiate(
                &member.app,
                dialer_link.clone(),
                room_id,
                member.device(),
                2_000
            ),
            scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
        );
        handles.push((
            format!("member {index}'s own session"),
            sync::spawn_scoped_sync(
                Arc::clone(&member.app),
                dialer_link,
                init.expect("member initiates"),
                member.device_arc(),
            ),
        ));
        handles.push((
            format!("the owner's session with member {index}"),
            sync::spawn_scoped_sync(
                Arc::clone(&owner.app),
                acceptor_link,
                acc.expect("owner accepts"),
                owner.device_arc(),
            ),
        ));
    }

    let text = "one owner, three inbound sessions";
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, text, 3_000)
        .expect("owner sends text");
    let owner_membership = channel_lane(&owner, room_id, channel_id, owner_account);
    let owner_lane = derive_room_scope_id(&authoring::writer_scope(
        room_id,
        channel_id,
        owner_account,
        owner_membership,
    ))
    .expect("derive the owner's writer lane scope id");
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if let Some(index) = handles.iter().position(|(_, handle)| handle.is_finished()) {
            let (label, handle) = handles.swap_remove(index);
            let result = handle.stop().await;
            panic!("{label} ended while the owner served three members at once: {result:?}");
        }
        let delivered = members.iter().all(|member| {
            member
                .app
                .store()
                .room_scoped_durable_operation(owner_lane, sent.operation_id)
                .ok()
                .flatten()
                .is_some()
        });
        if delivered {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the owner's message never reached all three members within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    wait_for(|| {
        members
            .iter()
            .all(|member| has_message_text(member, room_id, channel_id, text))
    })
    .await;

    // Check every session before stopping any: stopping one side sends its
    // peer a clean close, which would end the other side of that pair.
    for (label, handle) in &handles {
        assert!(!handle.is_finished(), "{label} must still be running");
    }
    for (_, handle) in handles {
        let _ = handle.stop().await;
    }
}

/// SYNC-ROBUST: a chase past its bounds backs off for the rest of the
/// anti-entropy interval instead of ending the session, and chases again
/// once the next interval starts.
#[tokio::test]
async fn unknown_reference_rounds_back_off_instead_of_closing() {
    let owner = TestAccount::create("s11b1-owner-6").await;
    let importer = TestAccount::create("s11b1-importer-6").await;
    let owner_account = owner.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_020)
        .expect("open writer lane");
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "first", 1_030)
        .expect("send first");
    let second = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "second", 1_040)
        .expect("send second");

    importer.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );

    let lane = channel_lane(&owner, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, lane);
    let second_op = authoring::fetch_scope_operations(owner.app.store(), writer)
        .expect("read writer lane")
        .into_iter()
        .find(|operation| operation.unsigned.operation_id == second.operation_id)
        .expect("second message operation exists");

    // Round 1: the dangling `second` message itself (its `OPENED` and
    // `first` predecessors are never supplied). This importer never
    // admits anything across any round below -- a peer that makes no
    // progress at all -- so `rounds_without_progress` climbs in lockstep
    // with `total_rounds` and the no-progress bound (the smaller of the
    // two) is what stops the chase.
    let mut chase_budget = sync::ChaseBudget::default();
    // ADR 0055 plan slice S26: `process_inbound_ops_push` now needs the
    // peer this batch is attributed to arriving from -- `owner_account` is
    // exactly right, since this whole test simulates operations importer
    // receives from owner's own session.
    let outcome = sync::process_inbound_ops_push(
        &importer.app,
        room_id,
        owner_account,
        vec![second_op],
        Vec::new(),
        &mut chase_budget,
        |_| true,
        |_| false,
    )
    .expect("round 1 stays pending, not an error");
    assert!(!outcome.missing.is_empty());
    assert_eq!(chase_budget.rounds_without_progress(), 1);
    assert_eq!(chase_budget.total_rounds(), 1);

    // Every further round re-chases the exact same still-pending operation
    // out of the room's own bounded pending buffer, supplying nothing new,
    // until the no-progress bound is exceeded.
    for expected_round in 2..=sync::SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS {
        let outcome = sync::process_inbound_ops_push(
            &importer.app,
            room_id,
            owner_account,
            Vec::new(),
            Vec::new(),
            &mut chase_budget,
            |_| true,
            |_| false,
        )
        .unwrap_or_else(|error| {
            panic!("round {expected_round} must still be pending, got {error:?}")
        });
        assert!(!outcome.missing.is_empty());
        assert_eq!(chase_budget.rounds_without_progress(), expected_round);
        assert_eq!(chase_budget.total_rounds(), expected_round);
    }

    let outcome = sync::process_inbound_ops_push(
        &importer.app,
        room_id,
        owner_account,
        Vec::new(),
        Vec::new(),
        &mut chase_budget,
        |_| true,
        |_| false,
    )
    .expect("a round past the bound backs off, never an error");
    assert!(
        outcome.missing.is_empty(),
        "past the bound nothing is chased: {outcome:?}"
    );
    assert!(
        !outcome.parked_references.is_empty(),
        "what the parked operation waits for still goes to the room's repairs: {outcome:?}"
    );

    // The next interval chases again, its counts started afresh.
    tokio::time::pause();
    tokio::time::advance(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL).await;
    let outcome = sync::process_inbound_ops_push(
        &importer.app,
        room_id,
        owner_account,
        Vec::new(),
        Vec::new(),
        &mut chase_budget,
        |_| true,
        |_| false,
    )
    .expect("the next interval's round stays pending, not an error");
    assert!(!outcome.missing.is_empty());
    assert_eq!(chase_budget.rounds_without_progress(), 1);
    assert_eq!(chase_budget.total_rounds(), 1);
}

#[tokio::test]
async fn duplicate_push_is_idempotent() {
    let owner = TestAccount::create("s11b1-owner-7").await;
    let member = TestAccount::create("s11b1-member-7").await;
    let owner_account = owner.account_id();

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "hello twice", 1_100)
        .expect("owner sends text");

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );

    let lane = channel_lane(&owner, room_id, channel_id, owner_account);
    // The batch must be self-contained: `writer_lane_payload` alone only
    // covers the writer lane's own `OPENED`/`MESSAGE` operations, but their
    // access to the channel (ADR 0055 plan slice S34b) resolves against the
    // channel scope's own `CHANNEL_CREATED` and `CHANNEL_ACCESS_GRANTED`
    // operations, which `member` (unlike in `setup_pending_channel`'s other
    // callers) never separately imported. Without them, `admit_batch`'s
    // reducer fold correctly reports the writer lane as pending on a
    // missing reference -- not a bug in the chase logic, a genuinely
    // incomplete fixture.
    let channel_ops = authoring::fetch_scope_operations(
        owner.app.store(),
        authoring::channel_scope(room_id, channel_id),
    )
    .expect("read channel scope operations");
    let (writer_ops, objects) =
        writer_lane_payload(&owner.app, room_id, channel_id, owner_account, lane);
    let mut ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .unwrap();
    ops.extend(channel_ops);
    ops.extend(writer_ops);

    // `ops` carries the channel's own `CHANNEL_KEY_EPOCH` announcement
    // alongside `CHANNEL_CREATED`/`CHANNEL_ACCESS_GRANTED`, and the owner's
    // lane carries member's own sealed key as a `KEYS_SEALED_V2` (ADR 0055 plan
    // slice S46a: `setup_pending_channel`'s own `grant_channel_access` call
    // committed it into the lane `writer_ops` reads back) -- no separate
    // epoch key grant to push alongside this batch.
    let mut chase_rounds = sync::ChaseBudget::default();
    // ADR 0055 plan slice S26: `owner_account` is this batch's own real
    // origin -- member is importing exactly what owner authored.
    let first = sync::process_inbound_ops_push(
        &member.app,
        room_id,
        owner_account,
        ops.clone(),
        objects.clone(),
        &mut chase_rounds,
        |_| true,
        |_| false,
    )
    .expect("first push admits");
    assert!(first.missing.is_empty());
    assert!(first.unknown_author_authorities.is_empty());
    let second = sync::process_inbound_ops_push(
        &member.app,
        room_id,
        owner_account,
        ops,
        objects,
        &mut chase_rounds,
        |_| true,
        |_| false,
    )
    .expect("duplicate push is idempotent, not an error");
    assert!(second.missing.is_empty());
    assert!(second.unknown_author_authorities.is_empty());
    assert_eq!(
        chase_rounds.total_rounds(),
        0,
        "a fully resolved push never chases anything"
    );

    let page = member
        .app
        .scoped_rooms()
        .messages(
            member.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("member reads messages");
    assert_eq!(page.messages.len(), 1, "no duplicate message: {page:?}");
    assert_eq!(
        page.messages[0].content,
        ScopedMessageContent::Available {
            text: Some("hello twice".to_string()),
            attachments: Vec::new(),
        }
    );
}

/// ADR 0055 plan slice S16: granting a member access to a channel that
/// already holds messages must deliver those messages promptly, without
/// waiting on the next anti-entropy round -- the exact gap the plan's own
/// S16 paragraph names ("a member who has just been added to a channel
/// should read it immediately"). Unlike `setup_pending_channel`'s other
/// callers, this test grants access only *after* the session is already
/// live, so the grant's own admission -- not the on-connect round
/// `member_catches_up_missing_history_on_connect` already covers -- is
/// what must trigger the gossip driver's immediate heads round for a peer
/// whose visible scopes grew (see `sync.rs`'s module doc step 6).
#[tokio::test(start_paused = true)]
async fn grant_after_connect_delivers_existing_channel_history_promptly() {
    let owner = TestAccount::create("s16-owner-1").await;
    let member = TestAccount::create("s16-member-1").await;
    let member_account = member.account_id();

    let (room_id, accept_operation_id) = join_space(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room_id, "general", &[], 1_040)
        .expect("create a private channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_050)
        .expect("open owner's writer lane");
    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "already here before access",
            1_060,
        )
        .expect("owner sends text before member has any channel access");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );

    // Settle the on-connect round first: member has no channel access yet,
    // so this must see nothing of "general" at all -- proving what follows
    // is about granting access on an *already-live* session, never the
    // on-connect catch-up.
    settle().await;
    assert!(
        !has_message_text(&member, room_id, channel_id, "already here before access"),
        "member must not see the channel before being granted access"
    );

    let before_grant = tokio::time::Instant::now();
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            2_100,
        )
        .expect("grant member channel access on the live session");

    // No `tokio::time::advance` anywhere in this test, past the
    // anti-entropy interval or otherwise -- that is the whole point (see
    // this test's own doc comment). Convergence must come from the S16
    // immediate heads round owner's gossip driver fires the instant this
    // grant's own admission grows what owner judges member may see, never
    // from `sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`'s tick.
    wait_for(|| has_message_text(&member, room_id, channel_id, "already here before access")).await;
    assert!(
        tokio::time::Instant::now() - before_grant < sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
        "the pre-existing message must arrive well inside one anti-entropy interval, proving \
         delivery came from the S16 immediate round rather than the anti-entropy tick"
    );

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// ADR 0055 plan slice S16: an ordinary message carries no control action
/// at all, so it must never grow what a peer may see, and therefore must
/// never trigger the gossip driver's immediate heads round for grown
/// visibility. Compares `visible_scopes_for_peer`, the set that round is
/// gated on, before and after the message against a real, already-granted
/// fixture -- the same style `unknown_reference_rounds_are_bounded`/
/// `duplicate_push_is_idempotent` already use for a `sync.rs` internal a
/// real wire round trip cannot easily observe a *negative* about (there is
/// no black-box way to prove an extra `Heads` frame was *not* sent, short
/// of instrumenting the transport).
#[tokio::test]
async fn ordinary_message_does_not_grow_visible_scopes() {
    let owner = TestAccount::create("s16-owner-3").await;
    let member = TestAccount::create("s16-member-3").await;
    let member_account = member.account_id();

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let visible_before = sync::visible_scopes_for_peer(&owner.app, room_id, member_account)
        .expect("compute visibility before the ordinary message");

    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "ordinary", 1_100)
        .expect("owner sends an ordinary message");

    let visible_after = sync::visible_scopes_for_peer(&owner.app, room_id, member_account)
        .expect("compute visibility after the ordinary message");

    assert_eq!(
        visible_after, visible_before,
        "an ordinary message must never grow what a peer may see, so it must never trigger \
         the S16 immediate heads round"
    );
}

/// B9: an anti-entropy round digests the same topics the peer's visible
/// scopes span -- a member with access, one without, a stranger, before and
/// after a channel and the Space are deleted -- without listing a lane.
#[tokio::test]
async fn digest_topics_equal_the_visible_scopes_topics_and_read_no_lane() {
    use crate::scoped_room::index;
    let owner = TestAccount::create("b9-owner").await;
    let member = TestAccount::create("b9-member").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let private = rooms
        .create_channel_with_access(owner.device(), room_id, "private", &[], 1_100)
        .expect("create a private channel");
    rooms
        .ensure_writer_lane(owner.device(), room_id, private, 1_110)
        .expect("open a lane there");
    let stranger = AccountId::from_bytes([0xee; 32]);
    let peers = [owner.account_id(), member.account_id(), stranger];
    let check = |label: &str| {
        for peer in peers {
            let reads = index::CHANNEL_LANES_READS.with(std::cell::Cell::get);
            let topics = sync::digest_topics(&owner.app, room_id, peer).expect("digest topics");
            assert_eq!(
                index::CHANNEL_LANES_READS.with(std::cell::Cell::get),
                reads,
                "{label}: no lane read"
            );
            let mut expected = std::collections::BTreeSet::new();
            for scope in sync::visible_scopes_for_peer(&owner.app, room_id, peer).unwrap() {
                expected.extend(
                    hub_core::room_scoped_session::derive_room_scoped_gossip_topic(&scope).unwrap(),
                );
            }
            assert_eq!(topics, expected, "{label}: {peer:?}");
        }
    };
    check("live");
    rooms
        .archive_channel(owner.device(), room_id, channel_id, 1_200)
        .expect("delete a channel");
    check("channel deleted");
    rooms
        .archive_space(owner.device(), room_id, 1_300)
        .expect("delete the Space");
    check("Space deleted");
}

/// A message whose text sits exactly at `CHANNEL_MESSAGE_TEXT_BYTES` -- the
/// largest text `send_text` will ever accept now that a message's plaintext
/// is a framed `ChannelMessagePayload` rather than bare UTF-8 (ADR 0055 plan
/// slice S23, owner decision 21), so this is the largest message a user can
/// actually author -- must still reach a live peer and be readable there.
/// Before the wire's own per-object ceiling
/// (`ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES`) was derived from the
/// object's own plaintext ceiling (plus the identity prefix and
/// content-container framing encryption always adds), an object this size
/// encrypted and committed to the store just fine, but
/// `resolve_object_for_operation`'s `BoundedBytes::new(stored.ciphertext)`
/// then refused it on every push -- ending the session and wedging sync
/// with that peer permanently, since the oversized object never left the
/// store. Before S23's framing, this test sized its text straight from
/// `MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES` (the object's own ceiling, 16 KiB) to
/// reach that regression; `CHANNEL_MESSAGE_TEXT_BYTES` is smaller (space is
/// reserved in the payload's own ceiling for up to eight attachment
/// references this slice never authors), but it is still `send_text`'s own
/// tightest bound today, and a text-only payload at that bound still
/// encrypts to an object comfortably larger than most ordinary messages --
/// large enough to keep exercising the same wire path this test was written
/// to guard. Mirrors `live_message_reaches_connected_peer`'s own shape.
#[tokio::test(start_paused = true)]
async fn maximum_plaintext_message_reaches_connected_peer() {
    let owner = TestAccount::create("s11b1-owner-8").await;
    let member = TestAccount::create("s11b1-member-8").await;

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );

    // Let the initial (empty) catch-up round settle before authoring
    // anything, so the assertion below is unambiguously about the live
    // push path, never the on-connect exchange.
    settle().await;

    let text = super::test_support::text_of_bytes("", CHANNEL_MESSAGE_TEXT_BYTES);
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, &text, 2_500)
        .expect("owner sends a maximum-length text message");

    // No `tokio::time::advance` anywhere in this test: convergence here can
    // only come from real (non-timer) work, i.e. the live broadcast, since
    // the 30s anti-entropy interval never fires under a paused clock that
    // nothing here advances -- so this fails the same way it used to before
    // the wire ceiling was fixed, rather than passing on a later
    // anti-entropy retry that this bug never actually recovers from either.
    wait_for(|| has_message_text(&member, room_id, channel_id, &text)).await;

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

// ---------------------------------------------------------------------
// ADR 0055 plan slice S26: bidirectional flow-control deadlock
// reproduction. See that plan slice's own paragraph in
// `docs/mvp-implementation-plans/10-scoped-vertical-slice.md` for the full
// three-ingredient account of the bug these two tests reproduce; each
// test's own doc names exactly which ingredients it exercises. Neither
// test changes `sync.rs`/`registry.rs`/`admission.rs` behaviour -- both are
// expected to fail on today's code, deterministically, by hitting
// `SCOPED_SYNC_FRAME_WRITE_TIMEOUT` rather than by hanging.
// ---------------------------------------------------------------------

/// The reproduction's own bounded window (ADR 0055 plan slice S26), small
/// enough that not even one burst message's `OpsPush` frame can cross the
/// wire in a single write, let alone the whole burst below -- so blocking
/// begins on the very first byte-bounded write rather than depending on
/// exactly how much of one message happens to fit first. A quarter of
/// [`ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES`], the largest one
/// message's encrypted channel object can ever be on the wire -- the same
/// per-object ceiling `real_iroh_tests.rs`'s own `LARGE_MESSAGE_TEXT_BYTES`
/// is sized against. Real QUIC's own default per-stream receive window is
/// far larger (`noq::TransportConfig::default`, about 1.19 MiB -- see that
/// file's `FLOW_CONTROL_MESSAGE_COUNT` for the derivation), which is why
/// S14 needed a real multi-megabyte burst to exhaust it even once;
/// `MemoryNetwork::with_stream_window` (ADR 0055 plan slice S26) lets this
/// file pick a window instead of needing one.
const S26_STREAM_WINDOW_BYTES: usize = ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES / 4;

/// One full legitimate `OpsPush` batch's worth of burst messages (ADR 0055
/// plan slice S26): sized from [`ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH`] so
/// the reproduction's own burst is, by construction, never something the
/// protocol itself would refuse to send in one go -- it is only
/// [`S26_STREAM_WINDOW_BYTES`] that makes it overwhelming.
const S26_BURST_MESSAGES: usize = ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH;

/// Builds the `index`th message of an ADR 0055 plan slice S26 burst: a
/// short, unique, orderable marker padded with filler up to
/// [`CHANNEL_MESSAGE_TEXT_BYTES`] -- `send_text`'s own text ceiling now that
/// a message's plaintext is a framed `ChannelMessagePayload` rather than
/// bare UTF-8 (ADR 0055 plan slice S23, owner decision 21), and so the
/// largest channel object every one of [`S26_BURST_MESSAGES`] can produce
/// through this slice's own (attachment-free) authoring today. Smaller than
/// the object's own raw ceiling (`MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES`, 16
/// KiB) this function sized against before S23 framed the plaintext, but
/// still comfortably larger than [`S26_STREAM_WINDOW_BYTES`] per message, so
/// the burst as a whole still overwhelms that window exactly as this
/// reproduction needs. Mirrors `real_iroh_tests.rs`'s own
/// `flow_control_message_text`.
fn s26_burst_message_text(prefix: &str, index: usize) -> String {
    super::test_support::largest_text(&format!("{prefix}{index:04}-"))
}

/// Every message `account` currently sees in `channel_id`, oldest first --
/// paginated via `next_cursor` since an ADR 0055 plan slice S26 burst can
/// exceed one page. Mirrors `real_iroh_tests.rs`'s own
/// `collect_all_message_texts`; panics on anything not yet a fully resolved
/// `Text`, since every call site here only reads after already waiting for
/// the specific message it cares about.
fn collect_all_message_texts(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<String> {
    let mut newest_first = Vec::new();
    let mut before = None;
    loop {
        let page = account
            .app
            .scoped_rooms()
            .messages(
                account.device(),
                room_id,
                channel_id,
                ScopedMessagePageRequest {
                    before,
                    limit: MAX_SCOPED_MESSAGE_PAGE_MESSAGES,
                },
            )
            .expect("read a page of messages");
        for message in &page.messages {
            let ScopedMessageContent::Available {
                text: Some(text), ..
            } = &message.content
            else {
                panic!(
                    "expected fully resolved text content, found {:?}",
                    message.content
                );
            };
            newest_first.push(text.clone());
        }
        match page.next_cursor {
            Some(cursor) => before = Some(cursor),
            None => break,
        }
    }
    newest_first.reverse();
    newest_first
}

/// Cadence [`race_convergence`] checks each handle's cheap, non-blocking
/// `is_finished` at -- independent of, and far finer than, that function's
/// own `condition_poll_interval` argument (which gates a caller's much
/// more expensive `condition`; see that function's own doc). A session
/// that has already ended is therefore always caught within this much
/// smaller bound, never held up behind the next expensive-condition tick.
const DEATH_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// [`race_convergence`]'s own `condition_poll_interval` for a
/// `has_message_text` condition specifically: deliberately coarse, since
/// every such check decrypts the whole channel (see that helper's own
/// doc). Both ADR 0055 plan slice S26 reproductions below use this same
/// cadence for their own convergence checks.
const S26_MESSAGE_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// What ended [`race_convergence`]'s wait first.
enum ConvergenceRace {
    /// `condition` became true.
    Converged,
    /// The owner's session finished (for any reason) before `condition`
    /// ever did.
    OwnerEnded,
    /// The member's session finished (for any reason) before `condition`
    /// ever did.
    MemberEnded,
}

/// ADR 0055 plan slice S26: races `condition` against both sessions' own
/// termination, instead of polling `condition` alone against an outer
/// bound the way `wait_for` does. That distinction matters specifically
/// for these two reproductions: on today's buggy code the deadlock ends
/// both sessions deterministically, around ten virtual seconds in
/// (`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`), after which `condition` -- here,
/// always `has_message_text`, which decrypts the *whole* channel -- can
/// never become true again, since nothing will ever deliver another frame.
/// `wait_for` alone cannot tell that apart from "still genuinely
/// converging": both look identical to a bare condition poll, so it just
/// keeps polling every 10ms of virtual time until its own much larger
/// outer bound elapses, paying `condition`'s real (non-virtual, debug-build)
/// decryption cost on every one of the thousands of polls in between --
/// minutes of real CPU for an outcome that was already decided. Racing the
/// handles turns that into a bounded, fast failure that also names its own
/// cause: `condition` is checked only every `condition_poll_interval`
/// (coarser than `wait_for`'s fixed 10ms on purpose, since it alone is
/// what makes each poll expensive here), while each handle's own cheap
/// `is_finished` is checked every [`DEATH_POLL_INTERVAL`] -- much finer,
/// since it costs nothing -- so a session that ends is caught within
/// roughly that bound, not the next `condition_poll_interval` boundary.
/// Callers still wrap this in their own outer `tokio::time::timeout` (this
/// function has no bound of its own), the same backstop role `wait_for`'s
/// own hard bound plays, for the case where neither outcome ever happens.
async fn race_convergence(
    mut condition: impl FnMut() -> bool,
    condition_poll_interval: Duration,
    owner_handle: &sync::ScopedSyncHandle,
    member_handle: &sync::ScopedSyncHandle,
) -> ConvergenceRace {
    let mut next_condition_check = tokio::time::Instant::now();
    loop {
        if owner_handle.is_finished() {
            return ConvergenceRace::OwnerEnded;
        }
        if member_handle.is_finished() {
            return ConvergenceRace::MemberEnded;
        }
        if tokio::time::Instant::now() >= next_condition_check {
            if condition() {
                return ConvergenceRace::Converged;
            }
            next_condition_check = tokio::time::Instant::now() + condition_poll_interval;
        }
        tokio::time::sleep(DEATH_POLL_INTERVAL).await;
    }
}

/// ADR 0055 plan slice S26: [`race_convergence`], wrapped in a reasonable
/// outer bound and turned into either "converged" (`condition` held, both
/// handles handed back so the caller can keep driving the session) or an
/// immediate, descriptive panic naming whichever session ended first and
/// its own error -- exactly the bug's own signature, and, per the
/// coordinator's own diagnosis, the only way a red run on today's code
/// (which always ends both sessions and never converges) stays fast
/// instead of spinning `condition` until the outer bound elapses regardless.
/// Takes the handles by value, not by reference, because reporting the
/// dead session's own error needs [`sync::ScopedSyncHandle::stop`], which
/// consumes it -- `race_convergence` itself only ever borrows them, so
/// ownership stays here, one level up, where it can be handed back on the
/// converged path and consumed on the dead-session path. `context` names
/// what `condition` was waiting for, for the panic message alone.
async fn expect_convergence_or_report_session_death(
    condition: impl FnMut() -> bool,
    context: &str,
    owner_handle: sync::ScopedSyncHandle,
    member_handle: sync::ScopedSyncHandle,
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let race = tokio::time::timeout(
        Duration::from_secs(30),
        race_convergence(
            condition,
            S26_MESSAGE_POLL_INTERVAL,
            &owner_handle,
            &member_handle,
        ),
    )
    .await
    .expect(
        "convergence race must not hang past its own outer bound (today's code is expected to \
         fail fast, above, once a session ends -- never by reaching this bound)",
    );
    match race {
        ConvergenceRace::Converged => (owner_handle, member_handle),
        ConvergenceRace::OwnerEnded => {
            let result = owner_handle.stop().await;
            panic!("owner session ended before convergence ({context}): {result:?}");
        }
        ConvergenceRace::MemberEnded => {
            let result = member_handle.stop().await;
            panic!("member session ended before convergence ({context}): {result:?}");
        }
    }
}

/// ADR 0055 plan slice S26, ingredients 1 (echo) and 2 (a reader that
/// stops), under 3 (real flow control): the owner alone authors
/// [`S26_BURST_MESSAGES`] messages back to back, with no `.await` anywhere
/// in the loop -- exactly `real_iroh_tests.rs`'s own tight-loop authoring
/// style -- so the whole burst is already queued on the owner's live
/// broadcast (`commit_one`'s own `publish_live`, once per message) before
/// either side's sync-loop task gets to touch the network at all.
///
/// Today's code deadlocks here even though only one side ever authors
/// anything: the member admits the owner's first pushed operation, and
/// `admit_batch`'s own `publish_live` -- never recording which session a
/// batch arrived on -- immediately re-queues that same operation on the
/// member's own live broadcast for the exact session it just arrived on.
/// The member's sync loop, now with its own batch to push back to the
/// owner, spends its turn writing that echo instead of looping back to
/// `spawn_frame_reader`'s one-slot channel to drain more of the owner's
/// still-arriving burst -- and the owner, still working through its own
/// queued burst, never returns to read the member's echo either. Both
/// writes block on the other side's silence over [`S26_STREAM_WINDOW_BYTES`]
/// until `SCOPED_SYNC_FRAME_WRITE_TIMEOUT` fires and both sessions end.
///
/// What must actually happen instead: every message arrives, and neither
/// session dies to a write timeout it was never supposed to hit.
#[tokio::test(start_paused = true)]
async fn owner_burst_converges_under_flow_control_pressure() {
    let owner = TestAccount::create("s26-owner-1").await;
    let member = TestAccount::create("s26-member-1").await;

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::with_stream_window(S26_STREAM_WINDOW_BYTES);
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );

    // Let the initial (empty) catch-up round settle before the burst, so
    // what follows is unambiguously about live-push flow control, never
    // the on-connect exchange.
    settle().await;

    let texts: Vec<String> = (0..S26_BURST_MESSAGES)
        .map(|index| s26_burst_message_text("s26-owner-burst-", index))
        .collect();
    // Tight loop, no `.await` anywhere in it (see this test's own doc): the
    // whole burst is queued on the owner's live broadcast before its own
    // sync-loop task gets to write even the first of them.
    for (index, text) in texts.iter().enumerate() {
        owner
            .app
            .scoped_rooms()
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                text,
                2_100 + index as u64,
            )
            .unwrap_or_else(|error| panic!("owner sends burst message {index}: {error:?}"));
    }

    let last_text = texts.last().expect("burst is non-empty");
    let (owner_handle, member_handle) = expect_convergence_or_report_session_death(
        || has_message_text(&member, room_id, channel_id, last_text),
        "member never received the owner's whole burst",
        owner_handle,
        member_handle,
    )
    .await;

    assert!(
        !owner_handle.is_finished(),
        "the owner's session must survive the burst, not die to a flow-control write timeout"
    );
    assert!(
        !member_handle.is_finished(),
        "the member's session must survive the burst, not die to a flow-control write timeout"
    );

    let received = collect_all_message_texts(&member, room_id, channel_id);
    assert_eq!(
        received, texts,
        "every burst message must arrive, in authorship order, with no duplicates"
    );

    let _ = owner_handle.stop().await;
    let _ = member_handle.stop().await;
}

/// ADR 0055 plan slice S26, all three ingredients at once, independent of
/// the echo: both the owner and the member author their own burst of
/// [`S26_BURST_MESSAGES`] messages "at the same moment" -- one tight,
/// non-`.await`ing loop per side, back to back with no `.await` between the
/// two loops either, so both bursts are fully queued on their own author's
/// live broadcast before either sync-loop task runs even once.
///
/// Unlike [`owner_burst_converges_under_flow_control_pressure`], removing
/// the echo alone cannot fix this one: even with no echo at all, each side
/// genuinely has its own large batch of brand-new live pushes to write to
/// the other at the same time, so each side's sync loop spends its turn
/// writing its own burst instead of looping back to drain
/// `spawn_frame_reader`'s one-slot channel for the other's incoming burst
/// (ingredient 2) -- and over [`S26_STREAM_WINDOW_BYTES`] (ingredient 3)
/// both writes block on the other's silence until
/// `SCOPED_SYNC_FRAME_WRITE_TIMEOUT` fires and both sessions end. This is
/// the scenario the coordinator needs proven separately from the one above.
///
/// What must actually happen instead: every message from both authors
/// reaches both peers, and neither session dies to a write timeout.
#[tokio::test(start_paused = true)]
async fn simultaneous_bursts_converge_under_flow_control_pressure() {
    let owner = TestAccount::create("s26-owner-2").await;
    let member = TestAccount::create("s26-member-2").await;
    // A burst past the rate limit on purpose; the pacing rules have tests of their own.
    for account in [&owner, &member] {
        account.app.scoped_room_runtime.index_knobs().pace_freely();
    }

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::with_stream_window(S26_STREAM_WINDOW_BYTES);
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );

    // `setup_pending_channel` deliberately never hands the member anything
    // about the channel directly (see this file's own module doc), so the
    // member's local state only learns of its own channel access grant --
    // which opening its writer lane below needs -- through this same sync
    // loop's initial catch-up round. Waited for robustly (never a bare
    // `settle`) since this is a correctness precondition for the burst
    // below, not itself part of what either reproduction is exercising.
    let member_account_id = member.account_id();
    let caught_up_on_own_access = tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| {
            let Ok(state) = governance::state(&member.app, room_id) else {
                return false;
            };
            state
                .channel_lane_basis(channel_id, member_account_id)
                .is_some()
        }),
    )
    .await;
    caught_up_on_own_access
        .expect("member must catch up on its own channel access grant before opening its lane");

    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, 2_050)
        .expect("open member's writer lane now that it has caught up on channel access");
    // Let this settle too, so admitting burst messages never has to chase
    // a missing writer-lane dependency mid-burst.
    settle().await;

    let owner_texts: Vec<String> = (0..S26_BURST_MESSAGES)
        .map(|index| s26_burst_message_text("s26-owner-burst-", index))
        .collect();
    let member_texts: Vec<String> = (0..S26_BURST_MESSAGES)
        .map(|index| s26_burst_message_text("s26-member-burst-", index))
        .collect();
    // Both loops, back to back, with no `.await` anywhere in or between
    // them (see this test's own doc): both bursts are queued on their own
    // author's live broadcast before either sync-loop task touches the
    // network.
    for (index, text) in owner_texts.iter().enumerate() {
        owner
            .app
            .scoped_rooms()
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                text,
                2_100 + index as u64,
            )
            .unwrap_or_else(|error| panic!("owner sends burst message {index}: {error:?}"));
    }
    for (index, text) in member_texts.iter().enumerate() {
        member
            .app
            .scoped_rooms()
            .send_text(
                member.device(),
                room_id,
                channel_id,
                text,
                2_100 + index as u64,
            )
            .unwrap_or_else(|error| panic!("member sends burst message {index}: {error:?}"));
    }

    let owner_last = owner_texts.last().expect("owner burst is non-empty");
    let member_last = member_texts.last().expect("member burst is non-empty");
    let (owner_handle, member_handle) = expect_convergence_or_report_session_death(
        || has_message_text(&member, room_id, channel_id, owner_last),
        "member never received the owner's whole burst",
        owner_handle,
        member_handle,
    )
    .await;
    let (owner_handle, member_handle) = expect_convergence_or_report_session_death(
        || has_message_text(&owner, room_id, channel_id, member_last),
        "owner never received the member's whole burst",
        owner_handle,
        member_handle,
    )
    .await;

    assert!(
        !owner_handle.is_finished(),
        "the owner's session must survive simultaneous bursts, not die to a write timeout"
    );
    assert!(
        !member_handle.is_finished(),
        "the member's session must survive simultaneous bursts, not die to a write timeout"
    );

    let mut expected: Vec<String> = owner_texts
        .iter()
        .chain(member_texts.iter())
        .cloned()
        .collect();
    expected.sort();

    let mut member_view = collect_all_message_texts(&member, room_id, channel_id);
    member_view.sort();
    assert_eq!(
        member_view, expected,
        "the member must see every message from both authors, with no duplicates"
    );

    let mut owner_view = collect_all_message_texts(&owner, room_id, channel_id);
    owner_view.sort();
    assert_eq!(
        owner_view, expected,
        "the owner must see every message from both authors, with no duplicates"
    );

    let _ = owner_handle.stop().await;
    let _ = member_handle.stop().await;
}

/// ADR 0055 plan slice S21: an edit and a delete, both authored on the
/// owner's side after the member has already converged on the two
/// original messages, reach the member purely through the live sync loop.
///
/// Both are the owner editing/deleting its *own* messages -- deliberately,
/// not a moderator deleting someone else's: an edit's own writer-lane
/// scope is always its create's own (only the original author ever
/// edits), and a self-delete's tombstone is written through that same
/// author's lane too, so both admit in a single round the moment the
/// owner's push arrives, exactly like an ordinary new message already
/// does. A moderator's delete of *another* member's message is a genuine
/// cross-writer-lane reference (see
/// `hub_room::scoped_space::authorize_moderation`'s own doc comment) that
/// this device's admission fold does not always resolve on the very first
/// attempt -- it still converges, through the same unknown-reference chase
/// this session already runs for every other cross-scope reference, but
/// over more than one round. That permission shape (who *may* delete whose
/// message) is already proven without a network session at all
/// (`projection_tests::owner_deletes_members_message`/
/// `member_cannot_delete_owners_message`), so this test stays on the
/// single-round path deliberately, per the S26 poll-cost trap: a
/// `has_message_text`-style condition decrypts the whole channel on every
/// check, and there is nothing this test would learn from a slower path
/// that the in-process tests have not already proven.
#[tokio::test(start_paused = true)]
async fn live_edit_and_delete_reach_connected_peer() {
    let owner = TestAccount::create("s21-owner-sync-1").await;
    let member = TestAccount::create("s21-member-sync-1").await;

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );

    // Let the initial (empty) catch-up round settle before authoring
    // anything, so what follows is unambiguously about live push, never
    // the on-connect exchange.
    settle().await;

    let keep = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "keep me", 2_500)
        .expect("owner sends the message it will edit");
    let doomed = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "doomed", 2_510)
        .expect("owner sends the message it will delete");

    // Both original messages must actually reach the member first, so the
    // edit/delete below are provably updates to something already synced,
    // not just an artifact of the member never having seen the create at
    // all.
    wait_for(|| has_message_text(&member, room_id, channel_id, "keep me")).await;
    wait_for(|| has_message_text(&member, room_id, channel_id, "doomed")).await;

    owner
        .app
        .scoped_rooms()
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            keep.operation_id,
            "kept",
            &[],
            2_600,
        )
        .expect("owner edits its own message");
    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            doomed.operation_id,
            2_610,
        )
        .expect("owner deletes its own message");

    // No `tokio::time::advance` anywhere in this test: convergence here can
    // only come from real (non-timer) work, i.e. the live broadcast, since
    // the 30s anti-entropy interval never fires under a paused clock that
    // nothing here advances.
    wait_for(|| has_edited_message_text(&member, room_id, channel_id, "kept")).await;
    wait_for(|| has_deleted_message(&member, room_id, channel_id, doomed.operation_id)).await;

    let page = member
        .app
        .scoped_rooms()
        .messages(
            member.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("member reads messages");
    assert_eq!(
        page.messages.len(),
        2,
        "the edit must not appear as a third, separate message: {page:?}"
    );

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S23c1, owner decision 21: the provider side of a
// scoped attachment permit, driven directly over a raw stream -- one side
// runs the real sync loop (`sync::spawn_scoped_sync`, the provider under
// test), the other keeps its own `sync::establish_sync_stream` result raw
// and writes/reads `AttachmentPermitRequest`/`AttachmentPermitResponse`
// frames directly. The requesting side (awaiting a response through its own
// public API, fetching, pinning) is S23c2 and is not exercised here beyond
// this bare frame drive.
// ---------------------------------------------------------------------------

/// Authors one message with a single attachment through
/// [`super::ScopedRoomUseCases::send_with_attachments`], in a fresh source
/// file under its own temp directory.
// Keep source bytes, staging storage and the independently controlled author timestamp explicit.
#[allow(clippy::too_many_arguments)]
async fn send_attachment_message(
    account: &TestAccount,
    blobs: &FilesystemBlobStore,
    staging_dir: &std::path::Path,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    bytes: &[u8],
    now_ms: u64,
) -> ScopedMessageSent {
    let source_dir = tempfile::tempdir().expect("create attachment source directory");
    let source_path = source_dir.path().join("attachment.bin");
    std::fs::write(&source_path, bytes).expect("write attachment source file");
    let attachment = ScopedOutgoingAttachment {
        source_path,
        file_name: ContentFileName::new("attachment.bin".to_owned()).expect("attachment name"),
        media_type: ContentType::new("application/octet-stream".to_owned())
            .expect("attachment media type"),
    };
    // `source_dir` is dropped when this call returns; `send_with_attachments`
    // has already finished encrypting, importing and pinning the ciphertext
    // by then, so the plaintext source file is no longer needed afterward.
    account
        .app
        .scoped_rooms()
        .send_with_attachments(
            account.device(),
            blobs,
            room_id,
            channel_id,
            text,
            vec![attachment],
            staging_dir,
            now_ms,
        )
        .await
        .expect("send message with attachment")
}

/// `create_operation_id`'s own single attachment reference, read back out of
/// `account`'s own projection -- the same view a real caller would resolve
/// `origin_operation_id`/`content_id`/`ciphertext_blob_hash`/`ciphertext_bytes`
/// from. Panics if the message is not available with exactly one attachment,
/// which every caller here controls by construction.
fn attachment_reference(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> ScopedMessageAttachmentReference {
    let page = account
        .app
        .scoped_rooms()
        .messages(
            account.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("read messages");
    let view = page
        .messages
        .iter()
        .find(|view| view.create_operation_id == create_operation_id)
        .expect("sent message is present in its own author's page");
    let ScopedMessageContent::Available { attachments, .. } = &view.content else {
        panic!(
            "expected available content for the just-sent message, got {:?}",
            view.content
        );
    };
    attachments
        .first()
        .expect("message was sent with exactly one attachment")
        .clone()
}

/// The chunk ranges of a Blob GET for a blob nothing of which is held locally
/// yet: one unbounded range from the first chunk.
fn whole_blob_ranges() -> SpaceBlobChunkRanges {
    SpaceBlobChunkRanges::new(vec![
        SpaceBlobChunkRange::new(0, None).expect("an unbounded range is well-shaped"),
    ])
    .expect("one range is within the bound")
}

/// Writes one whole-blob `AttachmentPermitRequest` on `send`, then reads
/// frames off `recv` -- skipping this session's own ordinary `Heads`/`OpsPush`
/// traffic, which interleaves on the same stream -- until the matching
/// `AttachmentPermitResponse` arrives. Bounded to a generous but finite
/// number of frames so a genuinely stuck exchange fails fast rather than
/// hanging forever; every scenario below settles in one or two frames.
async fn request_attachment_permit(
    send: &mut hub_net::ScopedSendStream,
    recv: &mut hub_net::ScopedRecvStream,
    origin_operation_id: RoomOperationId,
    nonce: RoomScopedAttachmentPermitNonce,
) -> RoomScopedAttachmentPermitResult {
    let request = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::AttachmentPermitRequest {
            origin_operation_id,
            nonce,
            chunk_ranges: whole_blob_ranges(),
        },
    };
    write_frame_generic(
        send,
        MessageType::RoomScoped,
        &encode_canonical_body(&request).expect("encode attachment permit request"),
        TEST_TIMEOUT,
    )
    .await
    .expect("write attachment permit request");

    for _ in 0..32 {
        let frame = read_frame_generic(recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
            .await
            .expect("read frame while awaiting attachment permit response");
        let decoded: RoomScopedFrame =
            decode_canonical_body(frame.body()).expect("decode room scoped frame");
        if let RoomScopedFrameKind::AttachmentPermitResponse {
            origin_operation_id: response_origin,
            nonce: response_nonce,
            result,
        } = decoded.kind
        {
            assert_eq!(
                response_origin, origin_operation_id,
                "response echoes the request's own origin id"
            );
            assert_eq!(
                response_nonce, nonce,
                "response echoes the request's own nonce"
            );
            return result;
        }
    }
    panic!("no attachment permit response within 32 frames");
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_grants_member_with_channel_access() {
    let owner = TestAccount::create("s23c1-owner-1").await;
    let member = TestAccount::create("s23c1-member-1").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"hello attachment",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let (mut send, mut recv) =
        sync::establish_sync_stream(&dialer_link, &init.expect("member initiates"))
            .await
            .expect("member establishes its own stream");

    let nonce = RoomScopedAttachmentPermitNonce::from_bytes([7; 32]);
    let result =
        request_attachment_permit(&mut send, &mut recv, reference.origin_operation_id, nonce).await;
    match result {
        RoomScopedAttachmentPermitResult::Granted(grant) => {
            assert_eq!(grant.content_id, reference.content_id);
            assert_eq!(grant.ciphertext_blob_hash, reference.ciphertext_blob_hash);
            assert_eq!(grant.ciphertext_bytes, reference.ciphertext_bytes);
        }
        other => panic!("expected a grant, got {other:?}"),
    }

    drop(send);
    drop(recv);
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_refuses_member_without_channel_access() {
    let owner = TestAccount::create("s23c1-owner-2").await;
    let member = TestAccount::create("s23c1-member-2").await;
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room_id, "general", &[], 1_040)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_050)
        .unwrap();

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "hidden",
        b"no access",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let (mut send, mut recv) =
        sync::establish_sync_stream(&dialer_link, &init.expect("member initiates"))
            .await
            .expect("member establishes its own stream");

    let nonce = RoomScopedAttachmentPermitNonce::from_bytes([8; 32]);
    let result =
        request_attachment_permit(&mut send, &mut recv, reference.origin_operation_id, nonce).await;
    assert_eq!(
        result,
        RoomScopedAttachmentPermitResult::Refused(
            RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE
        )
    );

    drop(send);
    drop(recv);
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_refuses_non_attachment_origin() {
    let owner = TestAccount::create("s23c1-owner-3").await;
    let member = TestAccount::create("s23c1-member-3").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "just text", 1_100)
        .expect("owner sends a plain text message");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let (mut send, mut recv) =
        sync::establish_sync_stream(&dialer_link, &init.expect("member initiates"))
            .await
            .expect("member establishes its own stream");

    let nonce = RoomScopedAttachmentPermitNonce::from_bytes([9; 32]);
    let result = request_attachment_permit(&mut send, &mut recv, sent.operation_id, nonce).await;
    assert_eq!(
        result,
        RoomScopedAttachmentPermitResult::Refused(
            RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT
        )
    );

    drop(send);
    drop(recv);
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_refuses_when_not_custodied() {
    let owner = TestAccount::create("s23c1-owner-4").await;
    let member = TestAccount::create("s23c1-member-4").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "owner's file",
        b"owner only",
        1_100,
    )
    .await;
    let origin_operation_id =
        attachment_reference(&owner, room_id, channel_id, sent.operation_id).origin_operation_id;

    // First session: an ordinary sync round, so `member` admits the origin
    // and its referencing message the normal way -- never itself calling
    // `send_with_attachments`, so it never custodies the blob (S23c2's own
    // fetch/pin path does not exist yet). This is exactly the state any
    // non-authoring member is in today, immediately after sync.
    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    wait_for(|| has_message_text(&member, room_id, channel_id, "owner's file")).await;
    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;

    // Second session, roles reversed: `member` is now the provider under
    // test (it holds the admitted origin but no custody), `owner` the
    // (manual) requester.
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &owner, &member).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &owner.app,
            dialer_link.clone(),
            room_id,
            owner.device(),
            3_000
        ),
        scoped_session_accept(&member.app, acceptor_link.clone(), member.device(), 3_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        acceptor_link,
        acc.expect("member accepts"),
        member.device_arc(),
    );
    let (mut send, mut recv) =
        sync::establish_sync_stream(&dialer_link, &init.expect("owner initiates"))
            .await
            .expect("owner establishes its own stream");

    let nonce = RoomScopedAttachmentPermitNonce::from_bytes([10; 32]);
    let result = request_attachment_permit(&mut send, &mut recv, origin_operation_id, nonce).await;
    assert_eq!(
        result,
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED)
    );

    drop(send);
    drop(recv);
    let _ = member_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_refuses_after_message_deleted() {
    let owner = TestAccount::create("s23c1-owner-5").await;
    let member = TestAccount::create("s23c1-member-5").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "going away",
        b"will be deleted",
        1_100,
    )
    .await;
    let origin_operation_id =
        attachment_reference(&owner, room_id, channel_id, sent.operation_id).origin_operation_id;
    owner
        .app
        .scoped_rooms()
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            sent.operation_id,
            1_200,
        )
        .expect("owner deletes its own message");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let (mut send, mut recv) =
        sync::establish_sync_stream(&dialer_link, &init.expect("member initiates"))
            .await
            .expect("member establishes its own stream");

    let nonce = RoomScopedAttachmentPermitNonce::from_bytes([11; 32]);
    let result = request_attachment_permit(&mut send, &mut recv, origin_operation_id, nonce).await;
    assert_eq!(
        result,
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::NOT_LIVE)
    );

    drop(send);
    drop(recv);
    let _ = owner_handle.stop().await;
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S23c2a, owner decision 21: the requester side of
// attachment transfer -- sending an `AttachmentPermitRequest` on a live
// session through `sync::ScopedSyncHandle::request_attachment_permit`/
// `sync::AttachmentPermitRequester`, and closing S23c1's own recorded
// cold-epoch-key-cache limit. `request_attachment_permit` above (this
// file's own hand-rolled wire helper) drove only the provider side, S23c1's
// whole job; every test below drives the real requester-side production API
// on at least one side of its own session, the way a real caller now would.
// ---------------------------------------------------------------------------

/// Reads frames off `recv` -- skipping this session's own ordinary
/// `Heads`/`OpsPush` traffic, which interleaves on the same stream -- until
/// an `AttachmentPermitRequest` arrives, returning its own
/// `origin_operation_id`/`nonce`. The mirror image of this file's own
/// `request_attachment_permit`'s read loop (which waits for a *response*
/// instead); bounded the same generous but finite way.
async fn read_attachment_permit_request(
    recv: &mut hub_net::ScopedRecvStream,
) -> (RoomOperationId, RoomScopedAttachmentPermitNonce) {
    for _ in 0..32 {
        let frame = read_frame_generic(recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
            .await
            .expect("read frame while awaiting an attachment permit request");
        let decoded: RoomScopedFrame =
            decode_canonical_body(frame.body()).expect("decode room scoped frame");
        if let RoomScopedFrameKind::AttachmentPermitRequest {
            origin_operation_id,
            nonce,
            ..
        } = decoded.kind
        {
            return (origin_operation_id, nonce);
        }
    }
    panic!("no attachment permit request within 32 frames");
}

/// R04: real authenticated MemoryNetwork peer sustains inbound digest traffic
/// while a new visible topic and a caller's permit command must both progress.
#[tokio::test]
async fn inbound_flood_does_not_starve_topic_gain_or_attachment_permit() {
    let owner = TestAccount::create("r04-owner").await;
    let member = TestAccount::create("r04-member").await;
    let (room_id, _) = setup_pending_channel(&owner, &member, 1_000);
    let network = MemoryNetwork::new();
    let (dialer, acceptor) = dial_account_pair(&network, &owner, &member).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(&owner.app, dialer.clone(), room_id, owner.device(), 2_000),
        scoped_session_accept(&member.app, acceptor.clone(), member.device(), 2_000),
    );
    let handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        dialer,
        init.unwrap(),
        owner.device_arc(),
    );
    let (mut send, mut recv) = sync::establish_sync_stream(&acceptor, &acc.unwrap())
        .await
        .unwrap();
    let stop = tokio_util::sync::CancellationToken::new();
    let flooding = tokio::spawn({
        let stop = stop.clone();
        async move {
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::HeadsDigest {
                    topic: derive_room_scope_id(&authoring::space_scope(room_id)).unwrap(),
                    digest: hub_core::room_scoped_session::RoomScopedHeadsDigest::from_bytes(
                        [1; 32],
                    ),
                    request: false,
                },
            };
            let bytes = encode_canonical_body(&frame).unwrap();
            while !stop.is_cancelled() {
                // Finish a frame before reusing the stream for the response;
                // cancelling a partial framed write would corrupt that stream.
                if write_frame_generic(&mut send, MessageType::RoomScoped, &bytes, TEST_TIMEOUT)
                    .await
                    .is_err()
                {
                    break;
                }
            }
            send
        }
    });
    let channel = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "fairness", 2_010)
        .unwrap();
    let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel)).unwrap();
    let origin = RoomOperationId::from_bytes([77; 32]);
    let request = handle.attachment_permit_requester();
    let pending = tokio::spawn(async move { request.request(origin, whole_blob_ranges()).await });
    let (nonce, gained) = tokio::time::timeout(TEST_TIMEOUT, async {
        let mut nonce = None;
        let mut gained = false;
        while nonce.is_none() || !gained {
            let frame = read_frame_generic(&mut recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
                .await
                .unwrap();
            let frame: RoomScopedFrame = decode_canonical_body(frame.body()).unwrap();
            match frame.kind {
                RoomScopedFrameKind::AttachmentPermitRequest {
                    origin_operation_id,
                    nonce: found,
                    ..
                } if origin_operation_id == origin => nonce = Some(found),
                RoomScopedFrameKind::HeadsDigest { topic: found, .. } if found == topic => {
                    gained = true
                }
                _ => {}
            }
        }
        (nonce.unwrap(), gained)
    })
    .await
    .expect("ready inbound frames must not starve topic gains or permit commands");
    assert!(gained);
    stop.cancel();
    let mut send = flooding.await.unwrap();
    write_bare_attachment_permit_response(
        &mut send,
        origin,
        nonce,
        RoomScopedAttachmentPermitResult::Refused(
            RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE,
        ),
    )
    .await;
    assert_eq!(
        tokio::time::timeout(TEST_TIMEOUT, pending)
            .await
            .unwrap()
            .unwrap(),
        Err(ScopedAttachmentPermitRequestError::Refused(
            RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE
        ))
    );
    assert!(!handle.is_finished());
    let _ = handle.stop().await;
}

/// Writes one bare `AttachmentPermitResponse` on `send`, naming whatever
/// `origin_operation_id`/`nonce`/`result` the caller supplies -- used by
/// tests that hand-drive a session's peer to inject a response the real
/// requester on the other end never actually asked for (unsolicited), or to
/// replay one it already consumed (duplicate).
async fn write_bare_attachment_permit_response(
    send: &mut hub_net::ScopedSendStream,
    origin_operation_id: RoomOperationId,
    nonce: RoomScopedAttachmentPermitNonce,
    result: RoomScopedAttachmentPermitResult,
) {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::AttachmentPermitResponse {
            origin_operation_id,
            nonce,
            result,
        },
    };
    write_frame_generic(
        send,
        MessageType::RoomScoped,
        &encode_canonical_body(&frame).expect("encode attachment permit response"),
        TEST_TIMEOUT,
    )
    .await
    .expect("write attachment permit response");
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_request_grants_with_provider_endpoint() {
    let owner = TestAccount::create("s23c2a-owner-1").await;
    let member = TestAccount::create("s23c2a-member-1").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"hello attachment",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    // The provider endpoint is this session's authenticated owner device.
    let owner_endpoint_id = owner.identity.iroh_endpoint_id();
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );

    let grant = member_handle
        .request_attachment_permit(reference.origin_operation_id, whole_blob_ranges())
        .await
        .expect("member's request for the owner's live attachment is granted");
    assert_eq!(grant.grant.content_id, reference.content_id);
    assert_eq!(
        grant.grant.ciphertext_blob_hash,
        reference.ciphertext_blob_hash
    );
    assert_eq!(grant.grant.ciphertext_bytes, reference.ciphertext_bytes);
    assert_eq!(
        grant.provider_endpoint_id, owner_endpoint_id,
        "the grant's own provider endpoint must be exactly this session's authenticated peer"
    );

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// SW-18: a session that grants its peer an attachment permit is in use
/// for the transfer it admits -- marked before the grant leaves, for
/// [`sync::SCOPED_SYNC_SERVING_HOLD`] -- so the session runtime never ends
/// it for another session's sake meanwhile; the requesting side's own
/// session serves nothing.
#[tokio::test(start_paused = true)]
async fn a_granted_attachment_permit_marks_its_session_serving_until_its_hold_ends() {
    let owner = TestAccount::create("sw18-serving-owner").await;
    let member = TestAccount::create("sw18-serving-member").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"hello attachment",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    assert!(
        !owner_handle
            .serving_window()
            .in_use(tokio::time::Instant::now()),
        "a session serves nothing before a grant"
    );

    let before = tokio::time::Instant::now();
    member_handle
        .request_attachment_permit(reference.origin_operation_id, whole_blob_ranges())
        .await
        .expect("member's request for the owner's live attachment is granted");
    let granted = tokio::time::Instant::now();
    assert!(
        owner_handle.serving_window().in_use(granted),
        "the granting session is in use once its grant arrives"
    );
    assert!(
        owner_handle
            .serving_window()
            .in_use(before + sync::SCOPED_SYNC_SERVING_HOLD - Duration::from_millis(1)),
        "it stays in use for the transfer the permit admits"
    );
    assert!(
        !owner_handle
            .serving_window()
            .in_use(granted + sync::SCOPED_SYNC_SERVING_HOLD),
        "a transfer that asks no further permit lets the session go"
    );
    assert!(
        !member_handle.serving_window().in_use(granted),
        "the requesting side serves nothing"
    );

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// SW-18: the session runtime never ends a session busy serving its peer a
/// transfer. At an outbound target of zero, the owner's runtime dials the
/// member for a moment's service demand alone, which would end that session
/// once the demand's grace passed (the off-screen excess path); the member
/// asks a permit over it, and the owner's grant keeps it until the grant's
/// own hold passes.
#[tokio::test(start_paused = true)]
async fn a_session_serving_its_peer_a_transfer_outlives_the_zero_target_reconcile() {
    use super::session_runtime::{ScopedRoomSessionRuntime, ScopedSessionFanout};

    let owner = TestAccount::create("sw18-busy-owner").await;
    let member = TestAccount::create("sw18-busy-member").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    // This test isolates the transfer deadline; the new public root is already known,
    // while the channel's content remains pending exactly as in the original fixture.
    member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
                .unwrap(),
            Vec::new(),
        )
        .unwrap();
    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"hello attachment",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);

    let network = MemoryNetwork::new();
    let listener =
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>;
    let member_app = Arc::clone(&member.app);
    let member_device = member.device_arc();
    let (handle_tx, handle_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let link = listener.accept().await.expect("the owner dials");
        let now_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        let accepted =
            scoped_session_accept(&member_app, Arc::clone(&link), &member_device, now_ms)
                .await
                .expect("the member accepts");
        let _ = handle_tx.send(sync::spawn_scoped_sync(
            Arc::clone(&member_app),
            link,
            accepted,
            member_device,
        ));
    });
    let runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        owner.device_arc(),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        ScopedSessionFanout {
            outbound_target_per_room: 0,
            inbound_limit_per_room: 15,
        },
    );
    settle().await;
    assert!(
        runtime
            .ensure_session_with(room_id, member.account_id())
            .await
    );
    let member_handle = handle_rx.await.expect("the member's session runs");
    member_handle
        .request_attachment_permit(reference.origin_operation_id, whole_blob_ranges())
        .await
        .expect("the owner grants the member's request");

    tokio::time::advance(Duration::from_secs(6)).await;
    settle().await;
    assert_eq!(
        runtime.outbound_session_count(room_id).await,
        1,
        "a session serving its peer a transfer outlives the demand that dialed it"
    );
    tokio::time::advance(sync::SCOPED_SYNC_SERVING_HOLD).await;
    settle().await;
    assert_eq!(
        runtime.outbound_session_count(room_id).await,
        0,
        "a transfer past its own deadline keeps its session no longer"
    );

    let _ = member_handle.stop().await;
    runtime.shutdown().await.unwrap();
    server.abort();
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_request_returns_typed_refusal() {
    let owner = TestAccount::create("s23c2a-owner-2").await;
    let member = TestAccount::create("s23c2a-member-2").await;
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(owner.device(), room_id, "general", &[], 1_040)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_050)
        .unwrap();

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "hidden",
        b"no access",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );

    let error = member_handle
        .request_attachment_permit(reference.origin_operation_id, whole_blob_ranges())
        .await
        .expect_err("member has no access to owner's channel, so this must be refused");
    assert_eq!(
        error,
        ScopedAttachmentPermitRequestError::Refused(
            RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE
        )
    );

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_request_fails_promptly_when_session_ends() {
    let owner = TestAccount::create("s23c2a-owner-3").await;
    let member = TestAccount::create("s23c2a-member-3").await;
    let (room_id, _channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    // Member's session is spawned first because it is the initiator: it
    // opens the second stream, and the owner's side below only accepts it,
    // so awaiting the owner's establishment before this spawn would leave
    // each side waiting on the other until establishment timed out.
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    // Owner's own second stream is established but deliberately never
    // driven by a real loop and never answers: this test needs the request
    // to genuinely still be outstanding when member's own session ends,
    // which a real (possibly near-instant, in-process) grant or refusal
    // could otherwise race. Kept alive (never dropped) for the rest of this
    // test so member's own link never simply looks closed instead.
    let (_owner_send, _owner_recv) =
        sync::establish_sync_stream(&acceptor_link, &acc.expect("owner accepts"))
            .await
            .expect("owner establishes its own stream");

    let requester = member_handle.attachment_permit_requester();
    let bogus_origin_id = RoomOperationId::from_bytes([77; 32]);
    let ranges = whole_blob_ranges();
    let request_task =
        tokio::spawn(async move { requester.request(bogus_origin_id, ranges).await });
    // Lets the loop actually receive and process the `Request` command
    // (encode and enqueue the wire frame, record the pending waiter) before
    // this session ends -- see this test's own name: the case under test is
    // specifically a request that is still *pending*, not one that never
    // got as far as being sent.
    settle().await;
    let _ = member_handle.stop().await;

    let result = request_task
        .await
        .expect("the permit request task itself must not panic");
    assert_eq!(
        result,
        Err(ScopedAttachmentPermitRequestError::SessionEnded),
        "a session that ends while a request is pending must fail it promptly with \
         `SessionEnded`, never leaving it to its own much longer request timeout"
    );
}

#[tokio::test(start_paused = true)]
async fn unsolicited_and_duplicate_attachment_permit_responses_are_ignored() {
    let owner = TestAccount::create("s23c2a-owner-4").await;
    let member = TestAccount::create("s23c2a-member-4").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"hello",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);

    let network = MemoryNetwork::new();
    // Owner drives the real requester-side production API under test;
    // member is hand-fed so this test can inject responses the requester
    // never actually asked for, and replay one it already consumed.
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &owner, &member).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &owner.app,
            dialer_link.clone(),
            room_id,
            owner.device(),
            2_000
        ),
        scoped_session_accept(&member.app, acceptor_link.clone(), member.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        dialer_link,
        init.expect("owner initiates"),
        owner.device_arc(),
    );
    let (mut member_send, mut member_recv) =
        sync::establish_sync_stream(&acceptor_link, &acc.expect("member accepts"))
            .await
            .expect("member establishes its own stream");

    // Entirely unsolicited: no request was ever sent under this nonce, so
    // this must be silently dropped, never an error that ends the session.
    write_bare_attachment_permit_response(
        &mut member_send,
        reference.origin_operation_id,
        RoomScopedAttachmentPermitNonce::from_bytes([201; 32]),
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::NOT_LIVE),
    )
    .await;
    settle().await;
    assert!(
        !owner_handle.is_finished(),
        "an unsolicited attachment permit response must not end the session"
    );

    // A genuine request, answered once...
    let requester = owner_handle.attachment_permit_requester();
    let origin_operation_id = reference.origin_operation_id;
    let ranges = whole_blob_ranges();
    let request_task =
        tokio::spawn(async move { requester.request(origin_operation_id, ranges).await });
    let (request_origin, request_nonce) = read_attachment_permit_request(&mut member_recv).await;
    assert_eq!(
        request_origin, reference.origin_operation_id,
        "owner's own request names the origin it actually asked about"
    );
    let genuine_result =
        RoomScopedAttachmentPermitResult::Granted(RoomScopedAttachmentPermitGrant {
            content_id: reference.content_id,
            ciphertext_blob_hash: reference.ciphertext_blob_hash,
            ciphertext_bytes: reference.ciphertext_bytes,
        });
    write_bare_attachment_permit_response(
        &mut member_send,
        request_origin,
        request_nonce,
        genuine_result,
    )
    .await;
    let outcome = request_task
        .await
        .expect("the permit request task itself must not panic");
    assert!(
        outcome.is_ok(),
        "the genuine, first response for this nonce must still grant: {outcome:?}"
    );

    // ...then replayed as a duplicate: this nonce's own entry is already
    // gone from the loop's own pending table (the first response already
    // consumed and removed it), so this must also be silently dropped.
    let duplicate_result =
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED);
    write_bare_attachment_permit_response(
        &mut member_send,
        request_origin,
        request_nonce,
        duplicate_result,
    )
    .await;
    settle().await;
    assert!(
        !owner_handle.is_finished(),
        "a duplicate attachment permit response must not end the session either"
    );

    drop(member_send);
    drop(member_recv);
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn attachment_permit_grant_survives_a_cold_epoch_key_cache() {
    let owner = TestAccount::create("s23c2a-owner-5").await;
    let member = TestAccount::create("s23c2a-member-5").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "still here",
        b"after a restart",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);

    // ADR 0055 plan slice S23c2a: reopen owner's own `HubApp` -- a brand new
    // `registry::ScopedRoomRuntime`, so its in-process channel epoch key
    // cache starts genuinely empty, exactly the "device that restarted and
    // has not opened the channel" scenario S23c1's own commit recorded as a
    // known limit. Every durable fact the grant needs survives on disk: the
    // channel's self-sealed epoch key grant, custody, the attachment origin
    // and the still-undeleted message referencing it -- so, with the S23c2a
    // fix, this must still grant rather than refuse `NOT_LIVE`.
    let owner = owner.restart(1_900).await;

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );

    let grant = member_handle
        .request_attachment_permit(reference.origin_operation_id, whole_blob_ranges())
        .await
        .expect(
            "owner's freshly restarted process must still grant a live attachment: its \
             liveness check now opens the durable epoch key grant instead of refusing on a \
             cold cache",
        );
    assert_eq!(grant.grant.content_id, reference.content_id);
    assert_eq!(
        grant.grant.ciphertext_blob_hash,
        reference.ciphertext_blob_hash
    );
    assert_eq!(grant.grant.ciphertext_bytes, reference.ciphertext_bytes);

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// A permit is reserved for exactly the chunk ranges its request names (ADR
/// 0055 owner decision 21), so a retry after a partial download -- whose Blob
/// GET asks for the missing remainder alone -- redeems the fresh permit it
/// requested for those ranges, while the first attempt's whole-blob permit
/// (spent by its own GET) is of no use to it, and the new permit is of none
/// to a whole-blob GET.
#[tokio::test(start_paused = true)]
async fn retry_after_partial_download_still_redeems_a_fresh_permit() {
    let owner = TestAccount::create("av1-owner-1").await;
    let member = TestAccount::create("av1-member-1").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"delivered in two attempts",
        1_100,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);
    let hash = iroh_blobs::Hash::from_bytes(reference.ciphertext_blob_hash.into_bytes());

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    // Every permit is bound to the authenticated current member device.
    let member_endpoint_id = member.identity.iroh_endpoint_id();
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );

    // What owner's serve path does with a Blob GET that arrives: translates it
    // to its intent and consumes the permit reserved under that exact intent,
    // at the real wall-clock time the permit's own window is judged by.
    let redeem = |get: &GetRequest| {
        let intent = translate_space_blob_get(get).expect("a raw single-blob GET translates");
        let digest = intent.digest().expect("an intent has a digest");
        let now_ms = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the wall clock is after the epoch")
                .as_millis(),
        )
        .expect("the wall clock fits in u64 milliseconds");
        owner.app.scoped_room_runtime.attachment_permits().consume(
            member_endpoint_id,
            digest,
            &intent,
            now_ms,
        )
    };

    // First attempt: nothing is held locally, so the GET asks for the whole
    // blob. Its permit is spent when that GET arrives; the transfer then dies
    // part way through.
    let first_get = GetRequest::blob(hash);
    let first_ranges = translate_space_blob_get(&first_get)
        .expect("a whole-blob GET translates")
        .chunk_ranges;
    member_handle
        .request_attachment_permit(reference.origin_operation_id, first_ranges)
        .await
        .expect("the whole-blob permit is granted");
    redeem(&first_get).expect("the whole-blob GET redeems its permit");

    // Retry: the store now holds a prefix, so its GET asks for the missing
    // remainder alone. Nothing entitles that GET yet.
    let retry_get = GetRequest::blob_ranges(hash, ChunkRanges::chunks(32..));
    let retry_ranges = translate_space_blob_get(&retry_get)
        .expect("a narrowed GET translates")
        .chunk_ranges;
    assert!(
        redeem(&retry_get).is_err(),
        "the spent whole-blob permit must not entitle the narrowed GET"
    );
    member_handle
        .request_attachment_permit(reference.origin_operation_id, retry_ranges)
        .await
        .expect("a fresh permit for the missing remainder is granted");
    assert!(
        redeem(&first_get).is_err(),
        "a permit is redeemed only by the GET it was reserved for"
    );
    let authority = redeem(&retry_get).expect("the narrowed GET redeems the fresh permit");
    assert_eq!(authority.requester_account_id, member.account_id());
    assert_eq!(authority.requester_endpoint_id, member_endpoint_id);
    assert_eq!(authority.origin_operation_id, reference.origin_operation_id);
    assert_eq!(
        authority.ciphertext_blob_hash,
        reference.ciphertext_blob_hash
    );

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S24b, owner decision 22: the Space-avatar counterpart
// of the scoped attachment permit tests above
// (`attachment_permit::ScopedRoomUseCases::resolve_scoped_attachment_permit`'s
// own avatar branch), reached once `origin_operation_id` fails to resolve to
// an admitted `ATTACHMENT` origin. No channel exists in any test below: the
// avatar lives in `SPACE_GOVERNANCE` alone, so `join_space`'s own Space-only
// bootstrap is every test's entire setup, and delivering the avatar
// operation to the member needs only a direct `import_operations` of the
// current Space scope (no writer lane involved, unlike an attachment's own
// origin), the same way `join_space` itself delivers the invite.
// ---------------------------------------------------------------------------

/// A deterministic 2x3 RGBA8 PNG, distinct per `marker`. Copied from
/// `scoped_room::space_avatar_tests`'s own identically-named helper.
fn space_avatar_png(marker: u8) -> Vec<u8> {
    use image::ImageEncoder;

    let mut encoded = Vec::new();
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(&[marker; 24], 2, 3, image::ExtendedColorType::Rgba8)
        .expect("encode deterministic avatar png");
    encoded
}

#[tokio::test(start_paused = true)]
async fn space_avatar_permit_grants_member_with_no_channel() {
    let owner = TestAccount::create("s24b-owner-1").await;
    let member = TestAccount::create("s24b-member-1").await;
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let avatar_operation_id = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &blobs,
            room_id,
            space_avatar_png(1),
            staging_dir.path(),
            1_100,
        )
        .await
        .expect("owner sets the space avatar");
    let avatar_reference = owner
        .app
        .scoped_rooms()
        .current_space_avatar_reference(room_id)
        .expect("resolve owner's own current avatar reference")
        .expect("space has a current avatar");

    // Deliver the avatar operation to the member exactly the way
    // `join_space` delivers everything before it: a direct import of the
    // current Space-governance scope, no network round needed for it.
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports the avatar operation");
    assert!(report.admitted.contains(&avatar_operation_id), "{report:?}");

    // Unit-level: the internal resolution names no channel for the avatar.
    let outcome = owner
        .app
        .scoped_rooms()
        .resolve_scoped_attachment_permit(room_id, member.account_id(), avatar_operation_id, None)
        .expect("resolve the avatar permit locally");
    let ScopedAttachmentPermitOutcome::Granted {
        channel_id,
        content_id,
        ciphertext_blob_hash,
        ciphertext_bytes,
    } = outcome
    else {
        panic!("expected a grant, got {outcome:?}");
    };
    assert!(channel_id.is_none(), "{outcome:?}");
    assert_eq!(content_id, avatar_reference.content_id);
    assert_eq!(ciphertext_blob_hash, avatar_reference.ciphertext_blob_hash);
    assert_eq!(ciphertext_bytes, avatar_reference.ciphertext_bytes);

    // Wire-level: the owner grants a real permit over a real scoped session.
    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let (mut send, mut recv) =
        sync::establish_sync_stream(&dialer_link, &init.expect("member initiates"))
            .await
            .expect("member establishes its own stream");

    let nonce = RoomScopedAttachmentPermitNonce::from_bytes([20; 32]);
    let result = request_attachment_permit(&mut send, &mut recv, avatar_operation_id, nonce).await;
    match result {
        RoomScopedAttachmentPermitResult::Granted(grant) => {
            assert_eq!(grant.content_id, avatar_reference.content_id);
            assert_eq!(
                grant.ciphertext_blob_hash,
                avatar_reference.ciphertext_blob_hash
            );
            assert_eq!(grant.ciphertext_bytes, avatar_reference.ciphertext_bytes);
        }
        other => panic!("expected a grant, got {other:?}"),
    }

    drop(send);
    drop(recv);
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn space_avatar_permit_refuses_not_live_after_replace() {
    let owner = TestAccount::create("s24b-owner-2").await;
    let member = TestAccount::create("s24b-member-2").await;
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);

    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let first_operation_id = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &blobs,
            room_id,
            space_avatar_png(2),
            staging_dir.path(),
            1_100,
        )
        .await
        .expect("owner sets the first avatar");
    owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &blobs,
            room_id,
            space_avatar_png(3),
            staging_dir.path(),
            1_200,
        )
        .await
        .expect("owner replaces it with a second avatar");

    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports both avatar operations");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let (mut send, mut recv) =
        sync::establish_sync_stream(&dialer_link, &init.expect("member initiates"))
            .await
            .expect("member establishes its own stream");

    let nonce = RoomScopedAttachmentPermitNonce::from_bytes([21; 32]);
    let result = request_attachment_permit(&mut send, &mut recv, first_operation_id, nonce).await;
    assert_eq!(
        result,
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::NOT_LIVE)
    );

    drop(send);
    drop(recv);
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn space_avatar_permit_refuses_when_not_custodied() {
    let owner = TestAccount::create("s24b-owner-3").await;
    let member = TestAccount::create("s24b-member-3").await;
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);

    let owner_blobs_dir = tempfile::tempdir().unwrap();
    let owner_blobs = FilesystemBlobStore::load(owner_blobs_dir.path())
        .await
        .unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let avatar_operation_id = owner
        .app
        .scoped_rooms()
        .set_space_avatar(
            owner.device(),
            &owner_blobs,
            room_id,
            space_avatar_png(4),
            staging_dir.path(),
            1_100,
        )
        .await
        .expect("owner sets the space avatar");

    // `member` admits the avatar operation the same way every test above
    // does, but never calls `set_space_avatar` itself, so it never custodies
    // the ciphertext -- exactly the state any non-authoring member is in
    // immediately after sync (mirrors `attachment_permit_refuses_when_not_custodied`'s
    // own reasoning for an attachment origin).
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports the avatar operation");

    // Roles reversed: `member` is now the provider under test (it holds the
    // admitted operation but no custody), `owner` the (manual) requester.
    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_account_pair(&network, &owner, &member).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &owner.app,
            dialer_link.clone(),
            room_id,
            owner.device(),
            2_000
        ),
        scoped_session_accept(&member.app, acceptor_link.clone(), member.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        acceptor_link,
        acc.expect("member accepts"),
        member.device_arc(),
    );
    let (mut send, mut recv) =
        sync::establish_sync_stream(&dialer_link, &init.expect("owner initiates"))
            .await
            .expect("owner establishes its own stream");

    let nonce = RoomScopedAttachmentPermitNonce::from_bytes([22; 32]);
    let result = request_attachment_permit(&mut send, &mut recv, avatar_operation_id, nonce).await;
    assert_eq!(
        result,
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED)
    );

    drop(send);
    drop(recv);
    let _ = member_handle.stop().await;
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S27a: account authority relay.
// ---------------------------------------------------------------------------

/// The primary S27a scenario: three accounts (A, B, C) in one Space; C has
/// a session only with B, never with A. B knows A's authority (the same
/// `register_account_authority` shortcut `join_space`/`invite_and_join`
/// already use to bootstrap every other membership fact in this file,
/// standing in for a real S11a handshake B would otherwise have run with A
/// -- what matters here is only that B ends up *holding* A's authority,
/// never how). A's own `TARGET_INVITE_ACCEPTED` (signed by A, admitted by
/// B when A joined) is exactly the kind of "operation authored by an
/// account C has never met" the module doc's "Account authority relay"
/// describes: it lives in the Space-governance scope every member always
/// synchronizes, so B's ordinary on-connect heads/`WantOps` exchange with C
/// serves it to C without any channel or message needed at all. C cannot
/// admit it (unknown author authority), so C's own sync loop must fetch
/// A's authority from B -- its only connected peer -- to ever resolve it.
#[tokio::test(start_paused = true)]
async fn relay_fetches_unmet_authors_authority_from_connected_peer() {
    let a = TestAccount::create("s27a-a-1").await;
    let b = TestAccount::create("s27a-b-1").await;
    let c = TestAccount::create("s27a-c-1").await;
    let a_account = a.account_id();
    let c_account = c.account_id();

    let room_id = b
        .app
        .scoped_rooms()
        .create_space(b.device(), "Space", 1_000)
        .expect("b creates space")
        .room_id;

    // C joins first, so its own join (which imports B's *current*
    // Space-governance scope wholesale) never has to reason about a
    // pending, not-yet-admitted operation of A's sitting alongside its own
    // invite -- keeping this test unambiguous about which operation this
    // scenario is actually exercising.
    invite_and_join(&b, &c, room_id, 1_000);
    // A joins afterward -- B ends up holding A's authority, purely as a
    // *later* addition to the Space-governance scope C already
    // synchronized. C is never told about A at all, directly or
    // otherwise: its own session with B (below) must discover and chase
    // this new operation entirely through the ordinary on-connect
    // heads/`WantOps` exchange. A itself must admit C's acceptance while
    // joining (it is in the Space scope A imports), so A -- never C -- is
    // told C's authority up front.
    a.app.scoped_rooms().register_account_authority(
        c.app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("c local authority"),
    );
    invite_and_join(&b, &a, room_id, 1_500);

    assert!(
        b.app
            .store()
            .peer_governance()
            .snapshot(b.account_id(), a_account)
            .expect("read b's peer governance store")
            .is_none(),
        "this test's own setup uses the process-local registry shortcut, \
         never the durable peer-governance store, for b's knowledge of a"
    );
    assert!(
        c.app
            .store()
            .peer_governance()
            .snapshot(c_account, a_account)
            .expect("read c's peer governance store")
            .is_none(),
        "test setup must not already give c a's authority"
    );

    // C's own session is only ever with B -- never with A.
    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, c.endpoint_id(), b.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(&c.app, dialer_link.clone(), room_id, c.device(), 2_000),
        scoped_session_accept(&b.app, acceptor_link.clone(), b.device(), 2_000),
    );
    let c_handle = sync::spawn_scoped_sync(
        Arc::clone(&c.app),
        dialer_link,
        init.expect("c initiates"),
        c.device_arc(),
    );
    let b_handle = sync::spawn_scoped_sync(
        Arc::clone(&b.app),
        acceptor_link,
        acc.expect("b accepts"),
        b.device_arc(),
    );

    let converged = tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| {
            c.app
                .store()
                .peer_governance()
                .snapshot(c_account, a_account)
                .expect("read c's peer governance store")
                .is_some()
        }),
    )
    .await;
    converged.expect("c must durably learn a's authority via the relay within 30 virtual seconds");

    // The relay's whole point: once C holds A's authority, A's own
    // acceptance operation (previously stuck pending on unknown author
    // authority) is durably admitted into C's local Space state too.
    let admitted_authors: Vec<AccountId> =
        authoring::fetch_scope_operations(c.app.store(), authoring::space_scope(room_id))
            .expect("read c's space scope")
            .into_iter()
            .map(|operation| operation.unsigned.id_body.author_account_id)
            .collect();
    assert!(
        admitted_authors.contains(&a_account),
        "a's own operation must be admitted into c's store once its authority is known"
    );

    let _ = c_handle.stop().await;
    let _ = b_handle.stop().await;
}

/// B refuses a request for an account that never joined the Space at all
/// (never a member, so B could not possibly hold its authority either --
/// see [`serve_authority_request`]'s own doc for why the two refusal
/// conditions -- not a member, or simply not held -- answer identically).
/// Exercises [`sync::serve_authority_request`] directly against a
/// test-only [`sync::WriterQueue`] (see that constructor's own doc)
/// rather than a live peer, the same direct style
/// `unknown_reference_rounds_are_bounded` already uses for admission
/// logic in this file. The requester side of the same refusal --
/// receiving `AuthorityUnavailable` ends the pending request without
/// closing the session or touching the room's own pending buffer -- is
/// exercised in the same test via [`sync::handle_authority_unavailable`].
#[tokio::test]
async fn peer_refuses_authority_for_non_member_account() {
    let b = TestAccount::create("s27a-b-2").await;
    let c = TestAccount::create("s27a-c-2").await;
    let (room_id, _accept_operation_id) = join_space(&b, &c, 1_000);
    let c_account = c.account_id();

    // Never invited, never joined -- B's own Space state has no idea who
    // this is.
    let stranger = AccountId::from_bytes([200; 32]);

    let (queue, mut frames) = sync::WriterQueue::new_for_test();
    let nonce = RoomScopedAuthorityRequestNonce::from_bytes([70; 32]);
    sync::serve_authority_request(&b.app, room_id, c_account, &queue, stranger, nonce)
        .await
        .expect("serving a request never itself errors, even when refusing");
    let queued = frames
        .try_recv()
        .expect("a response frame was enqueued for the refusal");
    match queued.frame.kind {
        RoomScopedFrameKind::AuthorityUnavailable {
            account_id,
            nonce: answered_nonce,
        } => {
            assert_eq!(account_id, stranger);
            assert_eq!(answered_nonce, nonce);
        }
        other => panic!("expected AuthorityUnavailable, got {other:?}"),
    }

    // Requester side: C was (hypothetically) awaiting exactly this answer.
    // Receiving it must clear the outstanding request without any error --
    // never a session-closing failure -- and without disturbing the room's
    // own shared pending buffer, which nothing here even touches.
    let mut relay = sync::AuthorityRelayState::default();
    relay
        .requests
        .insert(stranger, sync::PendingAuthorityRequest::new(nonce));
    sync::handle_authority_unavailable(stranger, nonce, &mut relay);
    assert!(
        !relay.requests.contains_key(&stranger),
        "a matching refusal must clear the outstanding request"
    );
}

/// A forged `AuthorityResponsePage` -- one whose envelopes do not actually
/// validate against its own claimed commitment (a commitment for a
/// *different* account than requested is instead rejected earlier, at the
/// wire-shape layer: see `room_scoped_session.rs`'s own
/// `authority_response_page_rejects_malformed_pages_and_account_mismatch`
/// hub-core test) -- must close the session `PROTOCOL` and persist
/// nothing. Exercises [`sync::handle_authority_response_page`] directly
/// with a hand-tampered page (`operation_count` bumped past what the
/// envelopes actually contain, so `ManifestAuthorityCommitment::validate_envelopes`
/// rejects it deep inside `AcceptedRoomAccountAuthority::new`), the same
/// direct-call style `peer_refuses_authority_for_non_member_account` uses.
#[tokio::test]
async fn forged_authority_response_closes_protocol_and_persists_nothing() {
    let author = TestAccount::create("s27a-author-3").await;
    let c = TestAccount::create("s27a-c-3").await;
    let room_id = RoomId::from_bytes([55; 32]);
    let author_account = author.account_id();
    let c_account = c.account_id();

    let authority = author
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("author's own local authority");

    let mut forged_commitment = authority.commitment().clone();
    forged_commitment.operation_count = forged_commitment.operation_count.wrapping_add(1);
    let page = RoomScopedAuthorityResponsePage {
        commitment: forged_commitment,
        envelopes: RoomScopedAuthorityEnvelopes::new(authority.governance_envelopes().to_vec())
            .expect("bound the author's own envelopes"),
        page_index: 0,
        last: true,
    };

    let nonce = RoomScopedAuthorityRequestNonce::from_bytes([80; 32]);
    let mut relay = sync::AuthorityRelayState::default();
    relay
        .requests
        .insert(author_account, sync::PendingAuthorityRequest::new(nonce));

    let result = sync::handle_authority_response_page(
        &c.app,
        room_id,
        author_account,
        hub_core::ids::IrohEndpointId::from_bytes([81; 32]),
        author_account,
        nonce,
        page,
        &mut relay,
    );
    assert!(
        matches!(result, Err(sync::ScopedSyncError::Protocol(_))),
        "a forged response must close the session PROTOCOL, got {result:?}"
    );
    assert!(
        relay.requests.is_empty(),
        "a failed response must not leave a stale pending entry"
    );
    assert!(
        c.app
            .store()
            .peer_governance()
            .snapshot(c_account, author_account)
            .expect("read c's peer governance store")
            .is_none(),
        "a forged response must persist nothing"
    );
}

/// Audit NET-02 follow-up: a relayed authority finding no room in the app's
/// authority reception budget is dropped at its first page without closing
/// the session -- its request ends, and a later anti-entropy round asks
/// again -- and once room frees, the same answer is received and kept.
#[tokio::test]
async fn a_relayed_authority_without_budget_room_is_asked_again_later() {
    const MIB: u64 = 1_024 * 1_024;
    let author = TestAccount::create("budget-relay-author").await;
    let c = TestAccount::create("budget-relay-c").await;
    let room_id = RoomId::from_bytes([56; 32]);
    let author_account = author.account_id();
    let authority = author
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("author's own local authority");
    let page = || RoomScopedAuthorityResponsePage {
        commitment: authority.commitment().clone(),
        envelopes: RoomScopedAuthorityEnvelopes::new(authority.governance_envelopes().to_vec())
            .expect("bound the author's own envelopes"),
        page_index: 0,
        last: true,
    };
    let peer_endpoint = hub_core::ids::IrohEndpointId::from_bytes([83; 32]);
    let nonce = RoomScopedAuthorityRequestNonce::from_bytes([82; 32]);
    let budget = c.app.scoped_room_runtime.authority_reception();
    // The whole budget held elsewhere, small lane included.
    let fillers = (0..=17_u8)
        .map(|index| {
            let bytes = match index {
                0 => 64 * MIB,
                1 => 16 * MIB,
                _ => MIB,
            };
            budget
                .try_reserve(
                    hub_core::ids::IrohEndpointId::from_bytes([index; 32]),
                    bytes,
                )
                .expect("an empty budget takes it")
        })
        .collect::<Vec<_>>();

    let mut relay = sync::AuthorityRelayState::default();
    relay
        .requests
        .insert(author_account, sync::PendingAuthorityRequest::new(nonce));
    let result = sync::handle_authority_response_page(
        &c.app,
        room_id,
        author_account,
        peer_endpoint,
        author_account,
        nonce,
        page(),
        &mut relay,
    );
    assert!(
        matches!(result, Ok(false)),
        "no room is no error: {result:?}"
    );
    assert!(
        relay.requests.is_empty(),
        "the request ends, to be asked again"
    );

    drop(fillers);
    relay
        .requests
        .insert(author_account, sync::PendingAuthorityRequest::new(nonce));
    let result = sync::handle_authority_response_page(
        &c.app,
        room_id,
        author_account,
        peer_endpoint,
        author_account,
        nonce,
        page(),
        &mut relay,
    );
    assert!(
        matches!(result, Ok(true)),
        "with room the answer is kept: {result:?}"
    );
    assert_eq!(budget.held(), 0, "the completed answer gave its room back");
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice M07e1 (owner decision 57): delivery evidence and the
// double tick.
// ---------------------------------------------------------------------------

/// How long a test waits for a tick to turn delivered: well inside the first
/// anti-entropy round, so an equal heads digest never stands in for the
/// evidence under test.
const DELIVERY_BOUND: Duration = Duration::from_secs(10);

/// `create_operation_id`'s message as `account` reads it on the newest page
/// of `channel_id`, if it holds it.
fn message_view(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> Option<ScopedMessageView> {
    let page = account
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
        .ok()?;
    page.messages
        .into_iter()
        .find(|message| message.create_operation_id == create_operation_id)
}

/// Whether `account` reads its own message `create_operation_id` as
/// delivered.
fn reads_delivered(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
) -> bool {
    message_view(account, room_id, channel_id, create_operation_id)
        .is_some_and(|view| view.delivery == Some(ScopedMessageDelivery::Delivered))
}

/// `account`'s own writer lane in `channel_id`.
fn own_lane(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeIdBody {
    let membership = channel_lane(account, room_id, channel_id, account.account_id());
    authoring::writer_scope(room_id, channel_id, account.account_id(), membership)
}

/// Writes one bare `OpsAdmitted` on `send`, as a hand-driven peer.
async fn write_ops_admitted(
    send: &mut hub_net::ScopedSendStream,
    scope: RoomScopeIdBody,
    mut operation_ids: Vec<RoomOperationId>,
) {
    operation_ids.sort_unstable();
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::OpsAdmitted {
            scope,
            operation_ids: RoomScopedAdmittedOpsList::new(operation_ids).expect("bounded ids"),
        },
    };
    write_frame_generic(
        send,
        MessageType::RoomScoped,
        &encode_canonical_body(&frame).expect("encode ops admitted"),
        TEST_TIMEOUT,
    )
    .await
    .expect("write ops admitted");
}

/// Plan slice M07e1, evidence 1: the owner's message reads sent right after
/// it is authored and delivered once the member, connected, admitted it --
/// told by the member's `OpsAdmitted` well before any anti-entropy round.
/// The member reads the same message without ticks: another account wrote
/// it.
#[tokio::test(start_paused = true)]
async fn own_message_turns_delivered_once_the_peer_admits_it() {
    let owner = TestAccount::create("m07e1-owner-1").await;
    let member = TestAccount::create("m07e1-member-1").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    settle().await;
    let _ = sync::take_written_frames();

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "tick", 2_500)
        .expect("owner sends text");
    let view = message_view(&owner, room_id, channel_id, sent.operation_id)
        .expect("the owner reads its own message");
    assert_eq!(view.delivery, Some(ScopedMessageDelivery::Sent));

    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| reads_delivered(&owner, room_id, channel_id, sent.operation_id)),
    )
    .await
    .expect("the owner's message turned delivered once the member admitted it");
    let single = owner
        .app
        .scoped_rooms()
        .scoped_message_view(owner.device(), room_id, channel_id, sent.operation_id)
        .expect("read the owner's message by id")
        .expect("the owner holds its message");
    assert_eq!(single.delivery, Some(ScopedMessageDelivery::Delivered));
    assert!(
        sync::take_written_frames().ops_admitted >= 1,
        "the member never acknowledged the message"
    );

    let member_view = message_view(&member, room_id, channel_id, sent.operation_id)
        .expect("the member holds the owner's message");
    assert_eq!(member_view.delivery, None);
    assert!(!owner_handle.is_finished() && !member_handle.is_finished());

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// Starts a sync session between `member` (dialing) and `owner` over a
/// fresh memory network, both ends running; returns their handles once the
/// opening round settled.
async fn connect(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    now_ms: u64,
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            now_ms
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), now_ms),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    settle().await;
    (owner_handle, member_handle)
}

/// SP-4: the member holds the owner's message as soon as it admits it, but
/// what would make the owner show it delivered -- its `OpsAdmitted`, its
/// heads, an equal digest -- waits until the relayed commit holding it is on
/// the member's disk. Its flusher is registered and never flushes here, so
/// through two anti-entropy rounds the owner still reads "Sent". The member
/// then crashes before any flush: the message is lost with the commit, and
/// after the restart the next session brings it back from the owner, which
/// shows it delivered once the member's copy is on disk.
#[tokio::test(start_paused = true)]
async fn delivered_waits_for_the_receivers_flush_and_a_crash_before_it_resyncs() {
    let owner = TestAccount::create("sp4-owner-1").await;
    let member = TestAccount::create("sp4-member-1").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let parked: hub_store::RelayedFlushWaker = Arc::new(|| {});
    member
        .app
        .store()
        .set_relayed_flush_waker(Arc::clone(&parked));

    let (owner_handle, member_handle) = connect(&owner, &member, room_id, 2_000).await;
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| {
            member
                .app
                .scoped_rooms()
                .channels(room_id)
                .is_ok_and(|channels| {
                    channels
                        .iter()
                        .any(|summary| summary.channel_id == channel_id)
                })
        }),
    )
    .await
    .expect("the member syncs the channel");
    // What the member holds so far is on its disk, as a flush would leave it.
    member.app.store().flush_relayed_admissions().unwrap();
    super::relayed_flush::publish_durable(&member.app);
    settle().await;
    let _ = sync::take_written_frames();

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "tick", 2_500)
        .expect("owner sends text");
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| message_view(&member, room_id, channel_id, sent.operation_id).is_some()),
    )
    .await
    .expect("the member admits the message");
    tokio::time::sleep(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL * 2 + Duration::from_secs(1)).await;
    assert!(
        member.app.store().relayed_dirty_since().is_some(),
        "the message is not on the member's disk yet"
    );
    assert_eq!(
        message_view(&owner, room_id, channel_id, sent.operation_id)
            .expect("the owner reads its message")
            .delivery,
        Some(ScopedMessageDelivery::Sent),
        "nothing told the owner its message is delivered"
    );
    assert_eq!(sync::take_written_frames().ops_admitted, 0);

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
    settle().await;
    let member = member.crash_and_restart(3_000).await;
    assert!(
        message_view(&member, room_id, channel_id, sent.operation_id).is_none(),
        "the crash lost the relayed commit"
    );

    let (owner_handle, member_handle) = connect(&owner, &member, room_id, 3_000).await;
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| message_view(&member, room_id, channel_id, sent.operation_id).is_some()),
    )
    .await
    .expect("the member gets the message back from the owner");
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| reads_delivered(&owner, room_id, channel_id, sent.operation_id)),
    )
    .await
    .expect("the owner shows it delivered once the member holds it on disk");

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// SW-16 (review HIGH-1): as above, the member admits the owner's message and
/// its evidence waits for the flush, but this time the member's disk fills
/// first: the next write fails, and once there is space again the store
/// opens its database again in place -- the process running on -- from the
/// disk the message never reached. The flush that follows puts what the new
/// generation holds on disk, not the message, so the owner must not show it
/// delivered: the member's session drops its evidence and ends, and the next
/// session brings the message back, delivered once it is on the member's
/// disk.
#[tokio::test(start_paused = true)]
async fn a_store_reopen_drops_the_evidence_for_what_it_lost_and_resyncs() {
    let owner = TestAccount::create("sw16-owner-1").await;
    let member = TestAccount::create("sw16-member-1").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let parked: hub_store::RelayedFlushWaker = Arc::new(|| {});
    member
        .app
        .store()
        .set_relayed_flush_waker(Arc::clone(&parked));

    let (owner_handle, member_handle) = connect(&owner, &member, room_id, 2_000).await;
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| {
            member
                .app
                .scoped_rooms()
                .channels(room_id)
                .is_ok_and(|channels| {
                    channels
                        .iter()
                        .any(|summary| summary.channel_id == channel_id)
                })
        }),
    )
    .await
    .expect("the member syncs the channel");
    member.app.store().flush_relayed_admissions().unwrap();
    super::relayed_flush::publish_durable(&member.app);
    settle().await;
    let _ = sync::take_written_frames();

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "tick", 2_500)
        .expect("owner sends text");
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| message_view(&member, room_id, channel_id, sent.operation_id).is_some()),
    )
    .await
    .expect("the member admits the message");
    settle().await;
    let store = member.app.store();
    assert!(store.relayed_dirty_since().is_some());

    store.set_disk_full_for_test(true);
    assert!(
        store.flush_relayed_admissions().is_err(),
        "the disk is full"
    );
    store.set_disk_full_for_test(false);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while let Err(error) = store.flush_relayed_admissions() {
        assert!(
            std::time::Instant::now() < deadline,
            "the database never opened again: {error:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(store.database_reopens() >= 1);
    let owner_lane = derive_room_scope_id(&own_lane(&owner, room_id, channel_id)).unwrap();
    assert_eq!(
        store
            .room_scoped_durable_operation(owner_lane, sent.operation_id)
            .unwrap(),
        None,
        "the reopen lost the relayed commit"
    );
    super::relayed_flush::publish_durable(&member.app);
    settle().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        message_view(&owner, room_id, channel_id, sent.operation_id)
            .expect("the owner reads its message")
            .delivery,
        Some(ScopedMessageDelivery::Sent),
        "the member's evidence for a message it lost reached the owner"
    );
    assert_eq!(sync::take_written_frames().ops_admitted, 0);
    tokio::time::timeout(DELIVERY_BOUND, wait_for(|| member_handle.is_finished()))
        .await
        .expect("the member's session ends for the reopen");
    assert!(matches!(
        member_handle.stop().await,
        Err(sync::ScopedSyncError::StoreReopened)
    ));
    let _ = owner_handle.stop().await;
    settle().await;

    let (owner_handle, member_handle) = connect(&owner, &member, room_id, 3_000).await;
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| {
            member
                .app
                .store()
                .room_scoped_durable_operation(owner_lane, sent.operation_id)
                .is_ok_and(|held| held.is_some())
        }),
    )
    .await
    .expect("the member gets the message back from the owner");
    member.app.store().flush_relayed_admissions().unwrap();
    super::relayed_flush::publish_durable(&member.app);
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| reads_delivered(&owner, room_id, channel_id, sent.operation_id)),
    )
    .await
    .expect("the owner shows it delivered once the member holds it on disk");

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// SW-16 for governance: as above, the member admits a record of the owner's
/// -- the Space's new name -- and a reopen loses it with the relayed commit.
/// The member's governance is loaded again from its store, as at a restart,
/// so it no longer holds the lost record, and the owner's next record, which
/// rests on it, is judged against what the store holds: the next session
/// brings the lost record back with it, and both are stored.
#[tokio::test(start_paused = true)]
async fn a_store_reopen_resyncs_the_governance_records_it_lost() {
    let owner = TestAccount::create("sw16-gov-owner-1").await;
    let member = TestAccount::create("sw16-gov-member-1").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let parked: hub_store::RelayedFlushWaker = Arc::new(|| {});
    member
        .app
        .store()
        .set_relayed_flush_waker(Arc::clone(&parked));
    let named = |account: &TestAccount, name: &str| {
        governance::state(&account.app, room_id)
            .ok()
            .and_then(|state| state.name().map(|held| held.as_str() == name))
            .unwrap_or(false)
    };
    let space = derive_room_scope_id(&authoring::space_scope(room_id)).unwrap();
    let holds = |account: &TestAccount, operation_id| {
        account
            .app
            .store()
            .room_scoped_durable_operation(space, operation_id)
            .is_ok_and(|held| held.is_some())
    };

    let (owner_handle, member_handle) = connect(&owner, &member, room_id, 2_000).await;
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| {
            member
                .app
                .scoped_rooms()
                .channels(room_id)
                .is_ok_and(|channels| {
                    channels
                        .iter()
                        .any(|summary| summary.channel_id == channel_id)
                })
        }),
    )
    .await
    .expect("the member syncs the channel");
    member.app.store().flush_relayed_admissions().unwrap();
    super::relayed_flush::publish_durable(&member.app);
    settle().await;

    let lost = owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room_id, "Lost in the reopen", 2_500)
        .expect("the owner renames the Space");
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| named(&member, "Lost in the reopen")),
    )
    .await
    .expect("the member admits the new name");
    let store = member.app.store();
    store.set_disk_full_for_test(true);
    assert!(
        store.flush_relayed_admissions().is_err(),
        "the disk is full"
    );
    store.set_disk_full_for_test(false);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while let Err(error) = store.flush_relayed_admissions() {
        assert!(
            std::time::Instant::now() < deadline,
            "the database never opened again: {error:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!holds(&member, lost), "the reopen lost the relayed record");
    super::relayed_flush::publish_durable(&member.app);
    assert!(
        !named(&member, "Lost in the reopen"),
        "the member's governance still holds the record its store lost"
    );
    tokio::time::timeout(DELIVERY_BOUND, wait_for(|| member_handle.is_finished()))
        .await
        .expect("the member's session ends for the reopen");
    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
    settle().await;

    let resting = owner
        .app
        .scoped_rooms()
        .rename_space(owner.device(), room_id, "After the reopen", 3_000)
        .expect("the owner renames the Space again");
    let (owner_handle, member_handle) = connect(&owner, &member, room_id, 3_000).await;
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| holds(&member, lost) && holds(&member, resting)),
    )
    .await
    .expect("the next session brings the lost record back with the one resting on it");
    assert!(named(&member, "After the reopen"));
    let state = governance::state(&member.app, room_id).expect("the member's governance");
    assert!(state.is_effective(resting));
    assert!(state.is_admitted(lost));

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

// DUR-3: modeled permitted watermark loss after a None commit; no OS crash claim.
#[tokio::test(start_paused = true)]
async fn lost_delivery_hint_falls_back_to_sent_and_next_session_recovers() {
    let owner = TestAccount::create("as7-loss-owner").await;
    let member = TestAccount::create("as7-loss-member").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    settle().await;
    let _ = sync::take_written_frames();

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "tick", 2_500)
        .expect("owner sends text");
    let view = message_view(&owner, room_id, channel_id, sent.operation_id)
        .expect("the owner reads its own message");
    assert_eq!(view.delivery, Some(ScopedMessageDelivery::Sent));

    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| reads_delivered(&owner, room_id, channel_id, sent.operation_id)),
    )
    .await
    .expect("the owner's message turned delivered once the member admitted it");
    let single = owner
        .app
        .scoped_rooms()
        .scoped_message_view(owner.device(), room_id, channel_id, sent.operation_id)
        .expect("read the owner's message by id")
        .expect("the owner holds its message");
    assert_eq!(single.delivery, Some(ScopedMessageDelivery::Delivered));
    assert!(
        sync::take_written_frames().ops_admitted >= 1,
        "the member never acknowledged the message"
    );

    let member_view = message_view(&member, room_id, channel_id, sent.operation_id)
        .expect("the member holds the owner's message");
    assert_eq!(member_view.delivery, None);
    assert!(!owner_handle.is_finished() && !member_handle.is_finished());

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
    // Stop the sessions before fault injection so no live observer can replace the hint.
    owner
        .app
        .store()
        .lose_room_scoped_delivery_watermarks_for_test()
        .unwrap();
    let owner = owner.restart(3_000).await;
    assert_eq!(
        message_view(&owner, room_id, channel_id, sent.operation_id)
            .unwrap()
            .delivery,
        Some(ScopedMessageDelivery::Sent)
    );
    assert!(
        message_view(&member, room_id, channel_id, sent.operation_id).is_some(),
        "admitted message data survives hint loss"
    );
    let _ = sync::take_written_frames();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            3_100
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 3_100),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.unwrap(),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.unwrap(),
        owner.device_arc(),
    );
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| reads_delivered(&owner, room_id, channel_id, sent.operation_id)),
    )
    .await
    .unwrap();
    assert_eq!(
        sync::take_written_frames().ops_admitted,
        0,
        "retained peer heads recover delivery without pushing the message again"
    );
    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// Plan slice M07e1, evidences 2 and 3: the owner authors while no session is
/// up, and the member receives everything another way -- imported straight
/// into its store. A session between them turns the message delivered
/// through the member's heads or an equal digest alone: nothing is pushed,
/// so no `OpsAdmitted` is written.
#[tokio::test(start_paused = true)]
async fn message_the_peer_already_holds_turns_delivered_without_ops_admitted() {
    let owner = TestAccount::create("m07e1-owner-2").await;
    let member = TestAccount::create("m07e1-member-2").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "carried over", 1_100)
        .expect("owner sends text");

    let lane = channel_lane(&owner, room_id, channel_id, owner.account_id());
    let mut operations = space_ops(&owner.app, room_id);
    operations.extend(
        authoring::fetch_scope_operations(
            owner.app.store(),
            authoring::channel_scope(room_id, channel_id),
        )
        .expect("read the channel scope"),
    );
    let (lane_operations, objects) =
        writer_lane_payload(&owner.app, room_id, channel_id, owner.account_id(), lane);
    operations.extend(lane_operations);
    let objects = objects
        .into_iter()
        .map(|object| RoomScopedAdmissionObject {
            commitment: object.commitment,
            ciphertext: object.ciphertext.into_inner(),
        })
        .collect();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("the member imports the owner's history");
    assert!(
        report.pending.is_empty() && report.rejected.is_empty(),
        "{report:?}"
    );
    assert!(report.admitted.contains(&sent.operation_id), "{report:?}");
    let view = message_view(&owner, room_id, channel_id, sent.operation_id)
        .expect("the owner reads its own message");
    assert_eq!(view.delivery, Some(ScopedMessageDelivery::Sent));

    let _ = sync::take_written_frames();
    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );

    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| reads_delivered(&owner, room_id, channel_id, sent.operation_id)),
    )
    .await
    .expect("the owner's message turned delivered through the member's heads");
    assert_eq!(
        sync::take_written_frames().ops_admitted,
        0,
        "nothing was pushed, so nothing was acknowledged"
    );
    let member_view = message_view(&member, room_id, channel_id, sent.operation_id)
        .expect("the member holds the owner's message");
    assert_eq!(member_view.delivery, None);
    assert!(!owner_handle.is_finished() && !member_handle.is_finished());

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// Plan slice M07e1: an `OpsAdmitted` naming nothing of the owner's changes
/// nothing and keeps the session up -- an unknown id, an operation the owner
/// did not author, and the owner's own message named in a lane that is not
/// the owner's. The same frame naming the message in the owner's own lane,
/// written after them, turns it delivered, so the ones before it were read.
#[tokio::test(start_paused = true)]
async fn ops_admitted_naming_nothing_of_the_owners_changes_nothing() {
    let owner = TestAccount::create("m07e1-owner-3").await;
    let member = TestAccount::create("m07e1-member-3").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "not yet", 1_100)
        .expect("owner sends text");
    let owner_lane = own_lane(&owner, room_id, channel_id);
    let member_membership = channel_lane(&owner, room_id, channel_id, member.account_id());
    let member_lane =
        authoring::writer_scope(room_id, channel_id, member.account_id(), member_membership);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, owner.endpoint_id(), member.endpoint_id()).await;
    // The owner runs the real loop; the member is hand-driven.
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &owner.app,
            dialer_link.clone(),
            room_id,
            owner.device(),
            2_000
        ),
        scoped_session_accept(&member.app, acceptor_link.clone(), member.device(), 2_000),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        dialer_link,
        init.expect("owner initiates"),
        owner.device_arc(),
    );
    let (mut member_send, member_recv) =
        sync::establish_sync_stream(&acceptor_link, &acc.expect("member accepts"))
            .await
            .expect("member establishes its own stream");

    let unknown = RoomOperationId::from_bytes([0x55; 32]);
    write_ops_admitted(
        &mut member_send,
        owner_lane,
        vec![unknown, member_membership],
    )
    .await;
    write_ops_admitted(&mut member_send, member_lane, vec![sent.operation_id]).await;
    settle().await;
    assert!(
        !owner_handle.is_finished(),
        "an ops-admitted frame naming nothing of the owner's must not end the session"
    );
    let view = message_view(&owner, room_id, channel_id, sent.operation_id)
        .expect("the owner reads its own message");
    assert_eq!(view.delivery, Some(ScopedMessageDelivery::Sent));

    write_ops_admitted(&mut member_send, owner_lane, vec![sent.operation_id]).await;
    tokio::time::timeout(
        DELIVERY_BOUND,
        wait_for(|| reads_delivered(&owner, room_id, channel_id, sent.operation_id)),
    )
    .await
    .expect("the owner's message turned delivered");
    assert!(!owner_handle.is_finished());

    drop(member_send);
    drop(member_recv);
    let _ = owner_handle.stop().await;
}

/// Plan slice M07e1: evidence from a session whose peer is the local account
/// itself counts for nothing, and such a session acknowledges nothing. The
/// same evidence from the member's session turns the message delivered, and
/// the member's side acknowledges the owner's message to the owner.
#[tokio::test]
async fn delivery_evidence_from_the_local_account_itself_is_ignored() {
    let owner = TestAccount::create("m07e1-owner-4").await;
    let member = TestAccount::create("m07e1-member-4").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let sent = owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "to myself", 1_100)
        .expect("owner sends text");
    let owner_lane = own_lane(&owner, room_id, channel_id);
    let admitted = [ScopedNewlyAdmitted {
        operation_id: sent.operation_id,
        scope: owner_lane,
        author_account_id: owner.account_id(),
    }];

    let mut own = delivery::SessionDelivery::new(room_id, owner.account_id(), owner.account_id());
    assert!(!own.counts_lane(&owner_lane));
    own.ops_admitted(&owner.app, owner_lane, &[sent.operation_id])
        .expect("evidence from the owner's own account");
    let lane_operations = authoring::fetch_scope_operations(owner.app.store(), owner_lane)
        .expect("read the owner's lane");
    own.held_by_peer(&owner.app, lane_operations)
        .expect("heads from the owner's own account");
    assert!(
        own.ops_admitted_frames(&admitted)
            .expect("acknowledge to the owner's own account")
            .is_empty()
    );
    let view = message_view(&owner, room_id, channel_id, sent.operation_id)
        .expect("the owner reads its own message");
    assert_eq!(view.delivery, Some(ScopedMessageDelivery::Sent));

    let member_side =
        delivery::SessionDelivery::new(room_id, member.account_id(), owner.account_id());
    let frames = member_side
        .ops_admitted_frames(&admitted)
        .expect("acknowledge to the owner");
    assert!(
        matches!(
            frames.as_slice(),
            [RoomScopedFrame {
                kind: RoomScopedFrameKind::OpsAdmitted { scope, operation_ids },
                ..
            }] if *scope == owner_lane && operation_ids.as_slice() == [sent.operation_id]
        ),
        "{frames:?}"
    );

    let mut from_member =
        delivery::SessionDelivery::new(room_id, owner.account_id(), member.account_id());
    assert!(from_member.counts_lane(&owner_lane));
    from_member
        .ops_admitted(&owner.app, owner_lane, &[sent.operation_id])
        .expect("evidence from the member");
    assert!(reads_delivered(
        &owner,
        room_id,
        channel_id,
        sent.operation_id
    ));
}

// Cause (2026-10-03): `sync::visible_scopes_for_peer` stops serving a channel's authority scope to
// a peer the moment the server's state shows it without access, and the revocation is signed into
// that scope, so the revocation never reaches the ex-member, who keeps its stale grant. The fix is
// an access-loss protocol signal, a wire-format decision for Batch 3.
/// Real-network privacy test, 2026-10-03: a member who read a public channel loses access when its
/// owner makes it private. Over a normal live session the member learns of the loss -- the channel
/// leaves its list, as a channel it cannot read always does (`ScopedRoomUseCases::channels`) --
/// while still receiving none of what the owner writes there afterwards; what it held before stays
/// held.
#[tokio::test(start_paused = true)]
#[ignore = "needs the access-loss signal: wire format decision for Batch 3 (owner 2026-10-03)"]
async fn member_learns_a_channel_went_private_and_receives_none_of_its_later_content() {
    let owner = TestAccount::create("privatize-owner").await;
    let member = TestAccount::create("privatize-member").await;
    let (room_id, _) = join_space(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let channel_id = rooms
        .create_channel(owner.device(), room_id, "caner-3", 1_040)
        .expect("create a public channel");
    rooms
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_050)
        .expect("open the owner's writer lane");
    let owner_lane = authoring::writer_scope(
        room_id,
        channel_id,
        owner.account_id(),
        channel_lane(&owner, room_id, channel_id, owner.account_id()),
    );
    let mut earlier = Vec::new();
    for (index, text) in ["public one", "public two"].into_iter().enumerate() {
        let sent = rooms
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                text,
                1_100 + index as u64,
            )
            .expect("owner sends a public message");
        earlier.push(sent.operation_id);
    }

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    wait_for(|| {
        has_message_text(&member, room_id, channel_id, "public one")
            && has_message_text(&member, room_id, channel_id, "public two")
    })
    .await;

    // Owner only: the grant to everyone goes, and the owner reads every channel anyway.
    let everyone = governance::state(&owner.app, room_id)
        .expect("read the owner's governance")
        .live_access_grants(channel_id)
        .into_iter()
        .find(|(_, (grantee, _))| *grantee == RoomChannelAccessGrantee::Everyone)
        .map(|(grant, _)| grant)
        .expect("a public channel holds a grant to everyone");
    rooms
        .revoke_channel_access(owner.device(), room_id, channel_id, everyone, 2_100)
        .expect("make the channel private");
    let mut later = Vec::new();
    for (index, text) in ["private one", "private two", "private three"]
        .into_iter()
        .enumerate()
    {
        let sent = rooms
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                text,
                2_200 + index as u64,
            )
            .expect("owner sends a private message");
        later.push(sent.operation_id);
    }

    // Three anti-entropy rounds: "promptly" is at most one, the rest is margin.
    tokio::time::sleep(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL * 3).await;

    let listed = member
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("member lists the Space's channels");
    assert!(
        !listed
            .iter()
            .any(|channel| channel.channel_id == channel_id),
        "the member still lists the channel it lost"
    );
    let member_state = governance::state(&member.app, room_id).expect("member governance");
    assert!(
        member_state
            .channel_access(member.account_id(), channel_id)
            .is_none(),
        "the member still holds access in its own governance"
    );
    for operation in &earlier {
        assert!(
            authoring::find_scope_operation(member.app.store(), owner_lane, *operation)
                .expect("read the member's store")
                .is_some(),
            "what the member held before stays held"
        );
    }
    for operation in &later {
        assert!(
            authoring::find_scope_operation(member.app.store(), owner_lane, *operation)
                .expect("read the member's store")
                .is_none(),
            "the member received content written after it lost access"
        );
    }

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// Real-network privacy test, 2026-10-03, second case: a member granted a private channel and then
/// revoked learns over a normal live session that it no longer reads it -- the channel leaves its
/// list -- and receives nothing the owner writes there after the revocation.
#[tokio::test(start_paused = true)]
#[ignore = "needs the access-loss signal: wire format decision for Batch 3 (owner 2026-10-03)"]
async fn member_learns_its_grant_to_a_private_channel_was_revoked_and_receives_nothing_after() {
    let owner = TestAccount::create("revoke-grant-owner").await;
    let member = TestAccount::create("revoke-grant-member").await;
    let (room_id, accept_operation_id) = join_space(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let channel_id = rooms
        .create_channel_with_access(owner.device(), room_id, "caner-3", &[], 1_040)
        .expect("create a private channel");
    rooms
        .ensure_writer_lane(owner.device(), room_id, channel_id, 1_050)
        .expect("open the owner's writer lane");
    let owner_lane = authoring::writer_scope(
        room_id,
        channel_id,
        owner.account_id(),
        channel_lane(&owner, room_id, channel_id, owner.account_id()),
    );
    let grant = rooms
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: accept_operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_060,
        )
        .expect("grant the member the private channel");
    let held = rooms
        .send_text(owner.device(), room_id, channel_id, "while granted", 1_100)
        .expect("owner sends while the member reads")
        .operation_id;

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 2_000),
    );
    let member_handle = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        dialer_link,
        init.expect("member initiates"),
        member.device_arc(),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    wait_for(|| has_message_text(&member, room_id, channel_id, "while granted")).await;

    rooms
        .revoke_channel_access(owner.device(), room_id, channel_id, grant, 2_100)
        .expect("revoke the member's grant");
    let after = rooms
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "after revocation",
            2_200,
        )
        .expect("owner sends after the revocation")
        .operation_id;

    tokio::time::sleep(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL * 3).await;

    let listed = member
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("member lists the Space's channels");
    assert!(
        !listed
            .iter()
            .any(|channel| channel.channel_id == channel_id),
        "the member still lists the channel it lost"
    );
    assert!(
        governance::state(&member.app, room_id)
            .expect("member governance")
            .channel_access(member.account_id(), channel_id)
            .is_none(),
        "the member still holds access in its own governance"
    );
    assert!(
        authoring::find_scope_operation(member.app.store(), owner_lane, held)
            .expect("read the member's store")
            .is_some(),
        "what the member held before stays held"
    );
    assert!(
        authoring::find_scope_operation(member.app.store(), owner_lane, after)
            .expect("read the member's store")
            .is_none(),
        "the member received content written after its revocation"
    );

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn reaction_budget_continuation_does_not_block_inbound_requests() {
    use hub_core::room_scoped_session::{
        RoomScopedReactionContinuation, RoomScopedReactionCursor, RoomScopedReactionStates,
        RoomScopedReactionSummary, RoomScopedReactionTargets,
    };
    let owner = TestAccount::create("reaction-delay-owner").await;
    let member = TestAccount::create("reaction-delay-member").await;
    let (room, channel) = setup_pending_channel(&owner, &member, 1_000);
    let network = MemoryNetwork::new();
    let (dialer, acceptor) = dial_account_pair(&network, &member, &owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(&member.app, dialer.clone(), room, member.device(), 2_000),
        scoped_session_accept(&owner.app, acceptor.clone(), owner.device(), 2_000),
    );
    let handle = sync::spawn_scoped_sync(
        owner.app.clone(),
        acceptor,
        acc.unwrap(),
        owner.device_arc(),
    );
    let (mut send, mut recv) = sync::establish_sync_stream(&dialer, &init.unwrap())
        .await
        .unwrap();
    let topic = super::index::channel_topic(room, channel).unwrap();
    let target = RoomOperationId::from_bytes([0x35; 32]);
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::ReactionStates {
            topic,
            states: RoomScopedReactionStates::new(Vec::new()).unwrap(),
            next: Some(RoomScopedReactionContinuation {
                targets: RoomScopedReactionTargets::new(vec![RoomScopedReactionSummary {
                    target,
                    count: 0,
                    digest: [0; 16],
                }])
                .unwrap(),
                cursor: RoomScopedReactionCursor {
                    target,
                    reactor: member.account_id(),
                },
            }),
        },
    };
    let started = tokio::time::Instant::now();
    for _ in 0..8 {
        write_frame_generic(
            &mut send,
            MessageType::RoomScoped,
            &encode_canonical_body(&frame).unwrap(),
            TEST_TIMEOUT,
        )
        .await
        .unwrap();
    }
    tokio::time::timeout(
        Duration::from_millis(100),
        request_attachment_permit(
            &mut send,
            &mut recv,
            target,
            RoomScopedAttachmentPermitNonce::from_bytes([9; 32]),
        ),
    )
    .await
    .expect("unrelated inbound requests must not wait for reaction refill");
    let mut continuations = 0;
    while let Ok(Ok(frame)) = tokio::time::timeout_at(
        started + Duration::from_millis(1_100),
        read_frame_generic(&mut recv, &[MessageType::RoomScoped], TEST_TIMEOUT),
    )
    .await
    {
        let decoded: RoomScopedFrame = decode_canonical_body(frame.body()).unwrap();
        if let RoomScopedFrameKind::ReactionStatesWant {
            cursor: Some(_), ..
        } = decoded.kind
        {
            assert!(started.elapsed() >= Duration::from_secs(1));
            continuations += 1;
        }
    }
    assert_eq!(
        continuations, 1,
        "repeated answers coalesce per topic and peer"
    );
    let _ = handle.stop().await;
}
