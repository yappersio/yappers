//! In-process end-to-end tests for ADR 0055 plan slices S37c to S37f, owner
//! decisions 61 to 68: same-account Space sync. Every device of an account
//! imports that account's seed into its own `HubApp` -- each test draws a
//! seed of its own ([`fresh_seed`]), so no two tests running at once share an
//! account -- and a pairing is the two stores merging their governance
//! ([`pair`]); account sync carrying the Space directory is one device's
//! account-core records appended to the other's document
//! ([`sync_account_core`]). Sessions run over `hub_net::MemoryNetwork` with
//! a paused clock, like `session_runtime_tests.rs`; `TestAccount`'s copy here
//! ([`Device`]) and the room helpers are trimmed copies of `denial_tests.rs`'
//! own, per that module's doc comment about copying rather than sharing
//! helpers across sibling test modules. Runtime-driven tests author against
//! [`test_now_ms`]: the handshakes read the real clock however paused this
//! test's own timers are. Run with `RUST_LOG` set, the runtimes' tracing
//! shows ([`init_test_logging`]). The device-loss tests of plan slice S37g
//! but one run no runtime: each drives the catch-up an equal digest round
//! finds ([`catch_up`]) and the imports itself.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{
        AccountId, DeviceId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    limits::ROOM_SCOPED_KEYS_SEALED_GROUPS,
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantee, RoomChannelAccessMode,
        decode_room_scoped_control_action,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{ROOM_SCOPED_SESSION_ALPN, RoomScopedTopicPullPart},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, OsEntropy, RootVaultSession, VaultPassword, VaultRecordKind,
};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    scoped_link::{MemoryStreamWrite, MemoryWriteTap},
};
use hub_room::GovernanceState;
use hub_store::{LocalIdentity, RoomScopedRoomOrigin, SourceSelector, VaultKey};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use crate::{
    HubApp, InitialVaultProtector, ScopedJoinLink,
    pairing_authorization::load_current_governance,
    sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits, DocumentRegistry},
};

use super::{
    ScopedEndpointHint, ScopedInviteTicket, ScopedMessagePageRequest, ScopedRoomSessionRuntime,
    ScopedSessionError, ScopedSyncingState, admission, authoring, governance, index,
    registry::ScopedRuntimeEvent,
    scoped_session_accept, scoped_session_initiate,
    session_runtime::ScopedJoinLinkRedemption,
    space_directory,
    sweep::{SweepTarget, SweptChannels, own_seal_channels},
    sync,
};

/// Generous in virtual time: a sweep of another account's devices waits up
/// to five and a half minutes after the change (`super::sweep`'s "Who seals a
/// changed account's devices"), and a Space's keys travel after it.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(900);

/// How often a wait polls, in virtual time: the waits here run to minutes,
/// and the runtimes' own passes run once a second.
const WAIT_FOR_POLL: Duration = Duration::from_secs(1);

#[tokio::test(start_paused = true)]
async fn a_restarted_device_receives_live_posts_after_ranged_history() {
    init_test_logging();
    let owner = Device::create("live-owner").await;
    let reader = Device::create("live-reader").await;
    let mut writers = Vec::new();
    for _ in 0..10 {
        writers.push(Device::create("live-writer").await);
    }
    let members: Vec<_> = writers.iter().collect();
    let base = test_now_ms() - 60_000;
    let (room, channel, _) = room_with_members(&owner, &members, base);
    for (n, writer) in writers.iter().enumerate() {
        send(writer, room, channel, &format!("history {n}"), base + 1000);
        import_room(writer, &owner, room, channel);
    }
    reader
        .app
        .scoped_rooms()
        .choose_join_history_window(
            room,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            test_now_ms(),
        )
        .unwrap();
    let network = MemoryNetwork::new();
    let first_run = spawn_runtime(&reader, &network);
    network.restart_links(reader.endpoint_id());
    first_run.shutdown().await.unwrap();
    let reader = reader.restart_after_crash().await;
    assert_eq!(
        reader
            .app
            .store()
            .room_scoped_history_window(room)
            .unwrap()
            .choice,
        hub_store::RoomScopedHistoryChoice::Last7Days
    );
    let rule = super::ScopedWordFilterRule {
        entries: vec![hub_core::room_scoped_control::RoomWordFilterEntry {
            text: hub_core::bounded::BoundedString::new("holdword".to_owned()).unwrap(),
            match_mode: hub_core::room_scoped_control::RoomWordFilterMatch::WORD,
            action: hub_core::room_scoped_control::RoomWordFilterAction::HOLD,
        }],
        presets: Vec::new(),
        hold_days: 7,
    };
    owner
        .app
        .scoped_rooms()
        .set_word_filter(&owner.device, room, &rule, test_now_ms())
        .unwrap();
    for writer in &writers {
        import_scope(&owner, writer, room, authoring::space_scope(room));
    }
    let owner_runtime = spawn_runtime(&owner, &network);
    let reader_runtime = spawn_runtime(&reader, &network);
    let mut ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room, reader.account_id(), test_now_ms())
        .unwrap();
    ticket.issuer_endpoint_hint = Some(loopback_endpoint_hint(owner.endpoint_id()));
    reader_runtime.redeem_invite(ticket).await.unwrap();
    owner
        .app
        .scoped_rooms()
        .appoint_admin(&owner.device, room, reader.account_id(), test_now_ms())
        .unwrap();
    wait_for(|| {
        (0..writers.len()).all(|n| shows_text(&reader, room, channel, &format!("history {n}")))
    })
    .await;
    let writer_runtimes: Vec<_> = writers
        .iter()
        .map(|writer| spawn_runtime(writer, &network))
        .collect();
    let mut held = Vec::new();
    for (n, writer) in writers.iter().enumerate() {
        send(
            writer,
            room,
            channel,
            &format!("live {n}"),
            test_now_ms() + 1000,
        );
        held.push(
            writer
                .app
                .scoped_rooms()
                .send_text(
                    &writer.device,
                    room,
                    channel,
                    &format!("holdword live {n}"),
                    test_now_ms() + 2000,
                )
                .unwrap()
                .operation_id,
        );
    }
    wait_for(|| {
        (0..writers.len()).all(|n| shows_text(&reader, room, channel, &format!("live {n}")))
    })
    .await;
    wait_for(|| {
        reader
            .app
            .scoped_rooms()
            .held_messages(&reader.device, room)
            .is_ok_and(|queue| {
                held.iter().all(|id| {
                    queue
                        .iter()
                        .any(|item| item.message.create_operation_id == *id)
                })
            })
    })
    .await;
    reader_runtime.shutdown().await.unwrap();
    for runtime in writer_runtimes {
        runtime.shutdown().await.unwrap();
    }
    owner_runtime.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn an_admitted_own_account_message_from_a_distinct_device_never_adds_unread() {
    let seed = fresh_seed();
    let a = Device::import("own-unread-a", &seed).await;
    let b = Device::import("own-unread-b", &seed).await;
    pair(&a, &b);
    assert_eq!(a.account_id(), b.account_id());
    assert_ne!(a.device_id(), b.device_id());
    let base = test_now_ms() - 60_000;
    let (room, channel, _) = room_with_members(&a, &[], base);
    send(&a, room, channel, "initial own marker", base + 100);
    sync_account_core(&a, &b);
    import_room(&a, &b, room, channel);
    let initial = b
        .app
        .scoped_rooms()
        .messages(
            &b.device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("read admitted seed");
    let marker = initial.messages[0].create_operation_id;
    b.app
        .scoped_rooms()
        .mark_channel_read(room, channel, marker)
        .expect("establish an existing marker");
    send(&a, room, channel, "own sibling mention @me", base + 200);
    import_room(&a, &b, room, channel);
    assert!(shows_text(&b, room, channel, "own sibling mention @me"));
    assert_eq!(unread_count(&a, room, channel), 0);
    assert_eq!(unread_count(&b, room, channel), 0);
    import_room(&a, &b, room, channel);
    assert_eq!(
        unread_count(&b, room, channel),
        0,
        "duplicate sync never creates late own unread"
    );
}

/// Installs a `tracing` subscriber the first time a test here calls it, so
/// the runtimes' diagnostics show when a test runs with `RUST_LOG` set, and
/// stay silent otherwise. Copied from `end_to_end_tests.rs`.
fn init_test_logging() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_test_writer()
            .try_init();
    });
}

/// A seed of an account of its own for one test.
fn fresh_seed() -> String {
    AccountMnemonic::generate(&mut OsEntropy)
        .expect("generate a seed")
        .expose_words()
        .to_string()
}

/// One device: its own `HubApp` and data directory, its identity, and an
/// owned `Arc<DeviceKeyBundle>` taken directly from its vault session.
struct Device {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    password: String,
}

impl Device {
    /// A device of a fresh account of its own.
    async fn create(password: &str) -> Self {
        Self::open(password, None).await
    }

    /// A new device of the account `seed` derives: its own device and
    /// endpoint, authorized by the account's root on its own until [`pair`]
    /// merges it with the account's other devices.
    async fn import(password: &str, seed: &str) -> Self {
        Self::open(password, Some(seed)).await
    }

    async fn open(password: &str, seed: Option<&str>) -> Self {
        init_test_logging();
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let protector = InitialVaultProtector::Password(&vault_password);
        let outcome = match seed {
            Some(words) => app.create_seeded_account_fixture(words, protector),
            None => app.create_account(protector),
        }
        .expect("initialize the account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        let device = unlocked.into_shared_signing_device();
        Self {
            _dir: dir,
            app,
            identity,
            device,
            password: password.to_owned(),
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    /// The account's root, unlocked with its password (ADR 0063 F7).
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

    fn endpoint_id(&self) -> IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }

    fn device_id(&self) -> DeviceId {
        self.device.device_id()
    }

    /// Closes this device's app and opens it again from the same data
    /// directory, as a process restart does: only durable state survives.
    async fn restart(self) -> Self {
        self.restart_with_crash(false).await
    }

    async fn restart_after_crash(self) -> Self {
        self.restart_with_crash(true).await
    }

    async fn restart_with_crash(self, crash: bool) -> Self {
        let Self {
            _dir: dir,
            app,
            identity,
            device,
            password,
        } = self;
        drop(device);
        if crash {
            assert_eq!(Arc::strong_count(&app), 1);
            let killed = std::thread::spawn(move || {
                let _app = app;
                panic!("simulated device kill: skip the store's closing commit");
            })
            .join();
            assert!(killed.is_err());
        } else {
            drop(app);
        }
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("reopen the app"));
        let unlocked = app
            .unlock_local_device_password(&VaultPassword::new(&password), test_now_ms())
            .expect("unlock the device again");
        let device = unlocked.into_shared_signing_device();
        Self {
            _dir: dir,
            app,
            identity,
            device,
            password,
        }
    }
}

/// Unlocks `device`'s root vault with its own test password.
fn unlock_root(device: &Device) -> RootVaultSession {
    device
        .app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(device.account_id(), VaultRecordKind::Root),
            &VaultPassword::new(&device.password),
            0,
        )
        .expect("unlock root vault")
}

/// Merges `from`'s governance of the shared account into `into`'s store --
/// the root operations a pairing or a seed recovery exchanges -- and
/// rebuilds `into`'s authority and account view.
fn merge_governance(into: &Device, from: &Device) {
    let account_id = into.account_id();
    let mut operations = load_current_governance(into.app.store(), account_id)
        .expect("load governance")
        .operations()
        .to_vec();
    for operation in load_current_governance(from.app.store(), account_id)
        .expect("load the sibling's governance")
        .operations()
    {
        let known = operations
            .iter()
            .any(|held| held.unsigned.governance_op_id == operation.unsigned.governance_op_id);
        if !known {
            operations.push(operation.clone());
        }
    }
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = validate_complete_governance(account_id, &operations).expect("merged");
    let manifest = complete
        .authority_snapshot()
        .expect("authority snapshot")
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, &operations)
        .expect("validate the merged manifest");
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .expect("validated manifest");
    into.app
        .store()
        .merge_governance_with_manifest(&operations, &validated)
        .expect("merge governance");
    into.app
        .rebuild_current_account_authority(account_id)
        .expect("rebuild the current authority");
    into.app
        .rebuild_account_view(account_id)
        .expect("rebuild the account view");
}

/// Pairs `first` and `second`, two devices of the account: each learns the
/// other's authorization.
fn pair(first: &Device, second: &Device) {
    merge_governance(first, second);
    merge_governance(second, first);
}

/// Pairs every one of `devices`, devices of one account, with every other.
fn pair_all(devices: &[&Device]) {
    for first in devices {
        for second in devices {
            if first.device_id() != second.device_id() {
                merge_governance(first, second);
            }
        }
    }
}

/// Revokes `target` from `on`, a device of the same account holding its
/// root vault, as the device list's revoke does.
fn revoke(on: &Device, target: &Device) {
    let devices = on.app.devices();
    let prepared = devices
        .prepare_revoke(target.device_id(), target.device.generation())
        .expect("prepare the revoke");
    devices
        .commit_revoke(unlock_root(on), prepared)
        .expect("commit the revoke");
}

/// Account sync of the account core from `from` to `to`, two devices of the
/// account: every record `from`'s device authored, the Space directory's
/// among them, appended to `to`'s document, which then rebuilds its view and
/// tells its runtime, as account sync does.
fn sync_account_core(from: &Device, to: &Device) {
    append_account_core(from, to);
    to.app.notify_account_projection_changed(from.account_id());
}

/// [`sync_account_core`] up to the rebuilt view: what account sync has
/// committed by the time it tells the runtime.
fn append_account_core(from: &Device, to: &Device) {
    let account_id = from.account_id();
    let descriptor = AccountDocumentDescriptor::account_core(account_id).expect("descriptor");
    let selector = SourceSelector {
        account_id,
        device_id: from.device_id(),
        device_generation: from.device.generation(),
    };
    let page = from
        .app
        .store()
        .local_sources()
        .load_page(selector, 1, 1_024)
        .expect("read the sibling's account-core records");
    let actor = DocumentActor::new(to.device_id(), to.device.generation()).expect("actor");
    let mut document = DocumentRegistry::new(to.app.store())
        .load_or_create(descriptor.clone(), actor, DocumentLimits::production())
        .expect("load the account core");
    for operation in &page.operations {
        document
            .document_mut()
            .append(operation)
            .expect("append the sibling's record");
    }
    to.app
        .local_documents()
        .persist_candidate(&mut document)
        .expect("persist the account core");
    to.app
        .rebuild_account(account_id, std::slice::from_ref(&descriptor.body))
        .expect("rebuild the account");
    to.app
        .rebuild_account_view(account_id)
        .expect("rebuild the account view");
}

/// Keeps `device`'s account's Space directory from its own Space states, as
/// its session runtime does as it starts.
fn record_directory(device: &Device) -> usize {
    device
        .app
        .scoped_rooms()
        .reconcile_space_directory(
            &device.device,
            test_now_ms(),
            |_| Vec::new(),
            &mut BTreeSet::new(),
        )
        .expect("keep the Space directory")
}

/// Imports `operations` of `room_id`, with the channel object of every
/// message among them, from `from` into `to`, and requires nothing to be
/// rejected.
fn import_operations(
    from: &Device,
    to: &Device,
    room_id: RoomId,
    operations: Vec<SignedRoomScopedOperation>,
) {
    let report = import_operations_report(from, to, room_id, operations);
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// [`import_operations`], returning what `to` made of them.
fn import_operations_report(
    from: &Device,
    to: &Device,
    room_id: RoomId,
    operations: Vec<SignedRoomScopedOperation>,
) -> admission::ScopedAdmissionReport {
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
    to.app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the operations")
}

/// [`import_room`], returning every refusal of `to` instead of requiring none.
fn import_room_refusals(
    from: &Device,
    to: &Device,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<admission::ScopedAdmissionRejectReason> {
    let mut scopes = vec![
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
    ];
    scopes.extend(
        authoring::channel_writer_scopes(&from.app, room_id, channel_id)
            .expect("list the channel's writer lanes"),
    );
    let mut refusals = Vec::new();
    for scope in scopes {
        let operations = authoring::fetch_scope_operations(from.app.store(), scope)
            .expect("read the source scope's operations");
        let report = import_operations_report(from, to, room_id, operations);
        refusals.extend(
            report
                .rejected
                .into_iter()
                .map(|rejection| rejection.reason),
        );
    }
    refusals
}

/// Imports `from`'s whole `scope` into `to`.
fn import_scope(from: &Device, to: &Device, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    import_operations(from, to, room_id, operations);
}

/// Imports everything `from` holds of `room_id` and `channel_id` into `to`:
/// the Space scope, the channel's authority scope and every writer lane.
fn import_room(from: &Device, to: &Device, room_id: RoomId, channel_id: RoomChannelId) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    for lane in authoring::channel_writer_scopes(&from.app, room_id, channel_id)
        .expect("list the channel's writer lanes")
    {
        import_scope(from, to, room_id, lane);
    }
}

/// Registers `peer`'s account authority for `room_id` with `holder`, as a
/// session handshake would.
fn register(holder: &Device, peer: &Device, room_id: RoomId) {
    holder.app.scoped_rooms().register_account_authority(
        peer.app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("peer local authority"),
    );
}

/// Admits `member`, a device of another account, to `owner`'s `room_id`
/// through an invite at `step_ms`, as a direct exchange would, and imports
/// the owner's Space scope into it. Returns the member's acceptance, its
/// membership incarnation, and its ticket.
fn admit(
    owner: &Device,
    member: &Device,
    room_id: RoomId,
    step_ms: u64,
) -> (RoomOperationId, ScopedInviteTicket) {
    let rooms = owner.app.scoped_rooms();
    let ticket = rooms
        .invite(&owner.device, room_id, member.account_id(), step_ms)
        .expect("invite member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let member_rooms = member.app.scoped_rooms();
    let request = member_rooms
        .request_join(&member.device, &ticket, step_ms + 10)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(&member.device, &ticket, request, step_ms + 20)
        .expect("member accepts the invite");
    let report = rooms
        .import_operations(room_id, vec![acceptance.clone()], Vec::new())
        .expect("owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance.unsigned.operation_id));
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    (acceptance.unsigned.operation_id, ticket)
}

/// Creates a Space and one channel as `owner`, admits every one of
/// `members` -- devices of other accounts -- through an invite, granting
/// each access to the channel, and imports everything the owner holds of
/// the Space and channel into every member ([`import_room`]), the keys its
/// lane carries among it. Returns the Space, the channel and each
/// member's invite ticket, in `members` order. Consumes
/// `base_ms ..= base_ms + 20 + 40 * members.len()`.
fn room_with_members(
    owner: &Device,
    members: &[&Device],
    base_ms: u64,
) -> (RoomId, RoomChannelId, Vec<ScopedInviteTicket>) {
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space")
        .room_id;
    for member in members {
        register(owner, member, room_id);
        register(member, owner, room_id);
        for other in members {
            if other.account_id() != member.account_id() {
                register(member, other, room_id);
            }
        }
    }
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .expect("create channel");
    let mut tickets = Vec::new();
    let mut step_ms = base_ms + 20;
    for member in members {
        let (acceptance, ticket) = admit(owner, member, room_id, step_ms);
        rooms
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: acceptance,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 30,
            )
            .expect("grant channel access");
        tickets.push(ticket);
        step_ms += 40;
    }
    for member in members {
        import_room(owner, member, room_id, channel_id);
    }
    (room_id, channel_id, tickets)
}

/// Sends `text` in `channel_id` as `device`, opening its lane first.
fn send(device: &Device, room_id: RoomId, channel_id: RoomChannelId, text: &str, now_ms: u64) {
    let rooms = device.app.scoped_rooms();
    rooms
        .ensure_writer_lane(&device.device, room_id, channel_id, now_ms)
        .expect("open the writer lane");
    rooms
        .send_text(&device.device, room_id, channel_id, text, now_ms + 1)
        .expect("send a message");
}

/// Rotates `channel_id`'s key epoch as `device`, a `manage_channels` holder:
/// what came before stays readable only to the devices the earlier epoch
/// reached.
fn rotate(device: &Device, room_id: RoomId, channel_id: RoomChannelId, now_ms: u64) {
    let state = space_state(device, room_id);
    device
        .app
        .scoped_rooms()
        .rotate_channel_epoch(&device.device, &state, channel_id, now_ms)
        .expect("rotate the channel's epoch");
}

fn space_state(device: &Device, room_id: RoomId) -> Arc<GovernanceState> {
    governance::state(&device.app, room_id).expect("read the Space's governance")
}

/// Every device the current epoch of `channel_id` reached, as `device` sees
/// it.
fn current_epoch_devices(
    device: &Device,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> BTreeSet<DeviceId> {
    let state = space_state(device, room_id);
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return BTreeSet::new();
    };
    index::counted_key_grants(device.app.store(), &state, current.epoch_id, None)
        .expect("read the sealed keys")
        .into_iter()
        .map(|counted| counted.target_device_id)
        .collect()
}

/// Whether `device` shows `text` in `channel_id`, readable. Never panics, so
/// a poll can call it before the Space or its keys arrive.
fn shows_text(device: &Device, room_id: RoomId, channel_id: RoomChannelId, text: &str) -> bool {
    let Ok(page) = device.app.scoped_rooms().messages(
        &device.device,
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    ) else {
        return false;
    };
    page.messages.iter().any(|view| {
        matches!(
            &view.content,
            super::ScopedMessageContent::Available { text: Some(shown), .. } if shown == text
        )
    })
}

/// Every readable message text of `channel_id`, oldest first.
fn readable_texts(device: &Device, room_id: RoomId, channel_id: RoomChannelId) -> Vec<String> {
    let Ok(page) = device.app.scoped_rooms().messages(
        &device.device,
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    ) else {
        return Vec::new();
    };
    page.messages
        .iter()
        .rev()
        .filter_map(|view| match &view.content {
            super::ScopedMessageContent::Available {
                text: Some(text), ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn lists_space(device: &Device, room_id: RoomId) -> bool {
    device
        .app
        .scoped_rooms()
        .list_spaces()
        .expect("list the Spaces")
        .iter()
        .any(|summary| summary.room_id == room_id)
}

/// Whether `device`'s state shows its account a member of `room_id` under
/// `incarnation`. Never panics.
fn member_under(device: &Device, room_id: RoomId, incarnation: RoomOperationId) -> bool {
    governance::state(&device.app, room_id)
        .is_ok_and(|state| state.membership(device.account_id()) == Some(incarnation))
}

fn unread_count(device: &Device, room_id: RoomId, channel_id: RoomChannelId) -> u32 {
    device
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the Space's channels")
        .into_iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("the channel is listed")
        .unread_count
}

fn spawn_runtime(device: &Device, network: &MemoryNetwork) -> ScopedRoomSessionRuntime {
    ScopedRoomSessionRuntime::spawn(
        Arc::clone(&device.app),
        device.identity,
        Arc::clone(&device.device),
        network.dialer(device.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(device.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    )
}

/// A network that records every link any of its dialers opens, by id: one
/// per handshake.
fn counted_network() -> (MemoryNetwork, Arc<Mutex<BTreeSet<u64>>>) {
    let links = Arc::new(Mutex::new(BTreeSet::new()));
    let seen = Arc::clone(&links);
    let tap: MemoryWriteTap = Arc::new(move |write: MemoryStreamWrite<'_>| {
        seen.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(write.link);
    });
    (MemoryNetwork::new().with_write_tap(tap), links)
}

fn link_count(links: &Mutex<BTreeSet<u64>>) -> usize {
    links.lock().unwrap_or_else(PoisonError::into_inner).len()
}

/// Whether `dialer`'s device, dialing `acceptor`'s for `room_id` by hand, is
/// refused `UNAUTHORIZED` at the handshake.
async fn refused_at_handshake(dialer: &Device, acceptor: &Device, room_id: RoomId) -> bool {
    let network = MemoryNetwork::new();
    let listener = network.listen(acceptor.endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
    let dialing = network.dialer(dialer.endpoint_id());
    let address = hub_net::endpoint_addr_from_id(acceptor.endpoint_id()).expect("endpoint");
    let (dialed, accepted) = tokio::join!(
        dialing.dial(address, ROOM_SCOPED_SESSION_ALPN),
        listener.accept()
    );
    let (dialed, accepted): (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) = (
        dialed.expect("dial the acceptor"),
        accepted.expect("accept the dialer"),
    );
    let now_ms = test_now_ms();
    let (_initiated, acceptance) = tokio::join!(
        scoped_session_initiate(&dialer.app, dialed, room_id, &dialer.device, now_ms),
        scoped_session_accept(&acceptor.app, accepted, &acceptor.device, now_ms),
    );
    matches!(acceptance, Err(ScopedSessionError::Unauthorized))
}

/// Polls `condition` every [`WAIT_FOR_POLL`] until it holds, bounded by
/// [`WAIT_FOR_HARD_BOUND`] of virtual time. Adapted from `denial_tests.rs`.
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
        tokio::time::sleep(WAIT_FOR_POLL).await;
    }
}

/// [`wait_for`] until `runtime` holds a live session with the sibling
/// `device_id` in `room_id`, or, for `present` false, holds none.
async fn wait_for_sibling(
    runtime: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    device_id: DeviceId,
    present: bool,
) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if runtime.sibling_peers(room_id).await.contains(&device_id) == present {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the sibling session never became {present} within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(WAIT_FOR_POLL).await;
    }
}

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// A dialable hint naming `id` at one loopback address. Copied from
/// `denial_tests.rs`: `MemoryNetwork` routes by endpoint id alone.
fn loopback_endpoint_hint(id: IrohEndpointId) -> ScopedEndpointHint {
    let loopback = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 4_433));
    let address = hub_net::endpoint_addr_from_id(id)
        .expect("an account's endpoint id is a valid key")
        .with_ip_addr(loopback);
    ScopedEndpointHint::from_endpoint_addr(&address).expect("a loopback hint")
}

/// Design test 1 (decisions 61, 63 and 65): a device paired after its
/// account created two Spaces, one of whose channels rotated, learns them
/// from the account's directory and syncs every Space, channel, message and
/// key from its sibling alone; they count as read, since it obtained them by
/// sync.
#[tokio::test(start_paused = true)]
async fn a_new_device_syncs_every_space_from_its_sibling_alone() {
    let seed = fresh_seed();
    let a = Device::import("s37-sibling-a", &seed).await;
    let b = Device::import("s37-sibling-b", &seed).await;
    // A minute back, so every message predates the new device's first
    // admission of its Space however fast this runs.
    let base = test_now_ms() - 60_000;
    let rooms = a.app.scoped_rooms();
    let first = rooms
        .create_space(&a.device, "First", base)
        .expect("create the first Space")
        .room_id;
    let first_channel = rooms
        .create_channel(&a.device, first, "general", base + 10)
        .expect("create a channel");
    send(&a, first, first_channel, "before the rotation", base + 20);
    rotate(&a, first, first_channel, base + 30);
    send(&a, first, first_channel, "after the rotation", base + 40);
    let second = rooms
        .create_space(&a.device, "Second", base + 50)
        .expect("create the second Space")
        .room_id;
    let second_channel = rooms
        .create_channel(&a.device, second, "random", base + 60)
        .expect("create a channel");
    send(&a, second, second_channel, "in the second Space", base + 70);

    pair(&a, &b);
    assert_eq!(record_directory(&a), 2, "one JOINED per Space");
    sync_account_core(&a, &b);
    let syncing = b
        .app
        .scoped_rooms()
        .syncing_spaces()
        .expect("list the syncing Spaces");
    assert_eq!(
        syncing
            .iter()
            .map(|space| space.room_id)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([first, second]),
        "known from the directory alone"
    );
    assert!(
        syncing
            .iter()
            .all(|space| space.state == ScopedSyncingState::NoPeerReachable),
        "no runtime fetches them yet: {syncing:?}"
    );

    let network = MemoryNetwork::new();
    let a_runtime = spawn_runtime(&a, &network);
    let b_runtime = spawn_runtime(&b, &network);
    wait_for(|| {
        shows_text(&b, first, first_channel, "before the rotation")
            && shows_text(&b, first, first_channel, "after the rotation")
            && shows_text(&b, second, second_channel, "in the second Space")
    })
    .await;

    assert!(lists_space(&b, first) && lists_space(&b, second));
    assert!(
        b.app
            .scoped_rooms()
            .syncing_spaces()
            .expect("list the syncing Spaces")
            .is_empty()
    );
    for room_id in [first, second] {
        let origin = b
            .app
            .store()
            .room_scoped_room_origin(room_id)
            .expect("read the origin")
            .expect("the Space has an origin");
        assert_eq!(origin.origin, RoomScopedRoomOrigin::Synced);
    }
    assert_eq!(unread_count(&b, first, first_channel), 0);
    assert_eq!(unread_count(&b, second, second_channel), 0);

    let _ = b_runtime.shutdown().await;
    let _ = a_runtime.shutdown().await;
}

/// Design test 2 (decision 63): with its sibling offline, a new
/// device fetches a Space its directory lists from the member the
/// directory's record hints at.
#[tokio::test(start_paused = true)]
async fn a_new_device_syncs_a_space_from_its_hinted_member_while_its_sibling_is_offline() {
    let seed = fresh_seed();
    let a = Device::import("s37-hints-a", &seed).await;
    let b = Device::import("s37-hints-b", &seed).await;
    let member = Device::create("s37-hints-member").await;
    pair(&a, &b);
    let base = test_now_ms();
    let (room_id, channel_id, _tickets) = room_with_members(&a, &[&member], base);
    send(&a, room_id, channel_id, "from the owner", base + 100);
    import_room(&a, &member, room_id, channel_id);
    send(&member, room_id, channel_id, "from the member", base + 110);

    record_directory(&a);
    let directory = a
        .app
        .scoped_rooms()
        .space_directory()
        .expect("read the directory");
    let entry = directory
        .entries()
        .iter()
        .find(|entry| entry.room_id == room_id)
        .expect("the Space is listed");
    assert!(
        entry
            .bootstrap
            .as_slice()
            .contains(&(member.account_id(), member.endpoint_id())),
        "the member's device is hinted: {:?}",
        entry.bootstrap
    );
    sync_account_core(&a, &b);

    // The owner's device stays offline: nothing listens at its endpoint.
    let network = MemoryNetwork::new();
    let member_runtime = spawn_runtime(&member, &network);
    let b_runtime = spawn_runtime(&b, &network);
    wait_for(|| {
        shows_text(&b, room_id, channel_id, "from the owner")
            && shows_text(&b, room_id, channel_id, "from the member")
    })
    .await;
    assert!(lists_space(&b, room_id));

    let _ = b_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// ADR 0055 plan slice S37d (C3-1): two new devices of an account whose only
/// device holding a Space is offline hold sessions with each other that
/// bring neither the Space; neither gives up, and once the holder comes
/// online both fetch it from it.
#[tokio::test(start_paused = true)]
async fn two_new_devices_fetch_a_space_once_its_only_holder_comes_online() {
    crate::scoped_room::test_support::bounded_session(fetch_from_late_holder()).await;
}

async fn fetch_from_late_holder() {
    let seed = fresh_seed();
    let a = Device::import("s37-two-new-a", &seed).await;
    let b = Device::import("s37-two-new-b", &seed).await;
    let c = Device::import("s37-two-new-c", &seed).await;
    pair_all(&[&a, &b, &c]);
    let base = test_now_ms() - 60_000;
    let rooms = a.app.scoped_rooms();
    let room_id = rooms
        .create_space(&a.device, "Held", base)
        .expect("create the Space")
        .room_id;
    let channel_id = rooms
        .create_channel(&a.device, room_id, "general", base + 10)
        .expect("create a channel");
    send(&a, room_id, channel_id, "only on the holder", base + 20);
    record_directory(&a);
    sync_account_core(&a, &b);
    sync_account_core(&a, &c);

    for empty in [&b, &c] {
        let sources = empty.app.scoped_room_runtime.bundle_sources();
        assert!(
            sources.prepare(&empty.app, room_id).unwrap().is_none(),
            "an empty room has no bundle sources to discover"
        );
    }
    let network = MemoryNetwork::new();
    let b_runtime = spawn_runtime(&b, &network);
    let c_runtime = spawn_runtime(&c, &network);
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert!(!lists_space(&b, room_id) && !lists_space(&c, room_id));

    let a_runtime = spawn_runtime(&a, &network);
    wait_for(|| {
        shows_text(&b, room_id, channel_id, "only on the holder")
            && shows_text(&c, room_id, channel_id, "only on the holder")
    })
    .await;

    let _ = c_runtime.shutdown().await;
    let _ = b_runtime.shutdown().await;
    let _ = a_runtime.shutdown().await;
}

/// 0.0.3, found by the owner: an account's sixth device stopped the account from making any
/// channel ("room scoped writer keys sealed action is invalid"), since its keys no longer fit one
/// group. A seven-device account makes a Space with two channels, rotates their keys, and every
/// device reads both.
#[tokio::test(start_paused = true)]
async fn an_account_with_seven_devices_makes_channels_every_one_of_them_reads() {
    let seed = fresh_seed();
    let mut devices = Vec::new();
    for index in 0..7 {
        devices.push(Device::import(&format!("seven-devices-{index}"), &seed).await);
    }
    pair_all(&devices.iter().collect::<Vec<_>>());
    let first = &devices[0];
    let base = test_now_ms() - 60_000;
    let rooms = first.app.scoped_rooms();
    let room_id = rooms
        .create_space(&first.device, "Seven", base)
        .expect("create the Space")
        .room_id;
    for (step, name) in ["general", "random"].into_iter().enumerate() {
        let at = base + 10 + 100 * step as u64;
        let channel_id = rooms
            .create_channel(&first.device, room_id, name, at)
            .expect("create a channel");
        send(first, room_id, channel_id, name, at + 10);
        rotate(first, room_id, channel_id, at + 20);
        let later = format!("{name} after the rotation");
        send(first, room_id, channel_id, &later, at + 30);
        for device in &devices[1..] {
            import_room(first, device, room_id, channel_id);
            assert!(shows_text(device, room_id, channel_id, name));
            assert!(shows_text(device, room_id, channel_id, &later));
        }
    }
}

/// Three or four devices of one account holding a Space: after the first
/// sessions settle, each device keeps its sessions with its siblings for a
/// whole virtual hour -- no dial after dial -- and they stay connected, a
/// message from the first reaching every other.
async fn siblings_holding_a_space_keep_their_sessions(count: usize) {
    let seed = fresh_seed();
    let mut devices = Vec::with_capacity(count);
    for index in 0..count {
        devices.push(Device::import(&format!("s37-ring-{index}"), &seed).await);
    }
    let every: Vec<&Device> = devices.iter().collect();
    pair_all(&every);
    let first = &devices[0];
    let base = test_now_ms() - 60_000;
    let rooms = first.app.scoped_rooms();
    let room_id = rooms
        .create_space(&first.device, "Shared", base)
        .expect("create the Space")
        .room_id;
    let channel_id = rooms
        .create_channel(&first.device, room_id, "general", base + 10)
        .expect("create a channel");
    for device in &devices[1..] {
        import_room(first, device, room_id, channel_id);
    }

    let (network, links) = counted_network();
    let mut runtimes = Vec::with_capacity(count);
    for device in &devices {
        runtimes.push(spawn_runtime(device, &network));
    }
    tokio::time::sleep(Duration::from_secs(120)).await;
    let settled = link_count(&links);
    tokio::time::sleep(Duration::from_secs(3_600)).await;
    let later = link_count(&links);
    assert!(
        later - settled <= count,
        "{} handshakes in a virtual hour among {count} devices",
        later - settled
    );

    send(first, room_id, channel_id, "around the ring", test_now_ms());
    wait_for(|| {
        devices[1..]
            .iter()
            .all(|device| shows_text(device, room_id, channel_id, "around the ring"))
    })
    .await;

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

#[tokio::test(start_paused = true)]
async fn three_siblings_holding_a_space_keep_their_sessions() {
    crate::scoped_room::test_support::bounded_session(
        siblings_holding_a_space_keep_their_sessions(3),
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn four_siblings_holding_a_space_keep_their_sessions() {
    crate::scoped_room::test_support::bounded_session(
        siblings_holding_a_space_keep_their_sessions(4),
    )
    .await;
}

/// ADR 0055 plan slice S37d (C3-1): a third device of an account fetches a
/// Space from its siblings, here the second one while the first is offline.
#[tokio::test(start_paused = true)]
async fn a_new_third_device_fetches_a_space_from_a_sibling() {
    let seed = fresh_seed();
    let a = Device::import("s37-third-a", &seed).await;
    let b = Device::import("s37-third-b", &seed).await;
    let c = Device::import("s37-third-c", &seed).await;
    pair(&a, &b);
    let base = test_now_ms() - 60_000;
    let rooms = a.app.scoped_rooms();
    let room_id = rooms
        .create_space(&a.device, "Held", base)
        .expect("create the Space")
        .room_id;
    let channel_id = rooms
        .create_channel(&a.device, room_id, "general", base + 10)
        .expect("create a channel");
    send(&a, room_id, channel_id, "from the first device", base + 20);
    // The second device holds the Space and its keys.
    import_room(&a, &b, room_id, channel_id);
    let own_devices = SweepTarget {
        channels: SweptChannels::Every,
        losses: Some(BTreeSet::new()),
        accounts: Some(BTreeSet::from([a.account_id()])),
        seal_others: true,
    };
    a.app
        .scoped_rooms()
        .sweep_channels(&a.device, room_id, &own_devices, test_now_ms())
        .expect("seal the channel's keys to the sibling");
    import_room(&a, &b, room_id, channel_id);
    assert!(shows_text(&b, room_id, channel_id, "from the first device"));

    pair_all(&[&a, &b, &c]);
    record_directory(&a);
    sync_account_core(&a, &c);

    // The first device stays offline.
    let network = MemoryNetwork::new();
    let b_runtime = spawn_runtime(&b, &network);
    let c_runtime = spawn_runtime(&c, &network);
    wait_for(|| shows_text(&c, room_id, channel_id, "from the first device")).await;

    let _ = c_runtime.shutdown().await;
    let _ = b_runtime.shutdown().await;
}

/// The chaos swarm's `sibling_pair_rejoin` Space case (seed 7, episode e05):
/// a device returns after its account joined a Space on a sibling, and its
/// runtime has made its first pass when account sync brings the Space's
/// directory record. A pass for another Space reads the directory before the
/// account's projection change reaches the runtime; the Space is fetched from
/// a sibling all the same. The siblings dialed the device for it while it was
/// away and do not again, so only its own directory brings it. That pass used
/// to take the new directory without marking the Space, which then was in no
/// pass and no audit until the runtime restarted, minutes later in the swarm.
#[tokio::test(start_paused = true)]
async fn a_directory_record_a_pass_read_first_still_has_its_space_fetched() {
    let seed = fresh_seed();
    let a = Device::import("s37-read-first-a", &seed).await;
    let b = Device::import("s37-read-first-b", &seed).await;
    let c = Device::import("s37-read-first-c", &seed).await;
    pair_all(&[&a, &b, &c]);
    let base = test_now_ms() - 60_000;
    // The returning device's own Space, which its runtime holds from the start.
    let own = b
        .app
        .scoped_rooms()
        .create_space(&b.device, "Own", base)
        .expect("create the returning device's Space")
        .room_id;
    // The Space the account joined on the first device while the second was
    // away; the third device holds it too.
    let rooms = a.app.scoped_rooms();
    let joined = rooms
        .create_space(&a.device, "Joined while away", base + 10)
        .expect("create the Space")
        .room_id;
    let channel_id = rooms
        .create_channel(&a.device, joined, "general", base + 20)
        .expect("create a channel");
    send(
        &a,
        joined,
        channel_id,
        "while the second device was away",
        base + 30,
    );
    import_room(&a, &c, joined, channel_id);
    record_directory(&a);
    sync_account_core(&a, &c);

    // The first and third devices run while the second is away: their dials
    // to it for the Space fail, and they keep their session with each other.
    let network = MemoryNetwork::new();
    let a_runtime = spawn_runtime(&a, &network);
    let c_runtime = spawn_runtime(&c, &network);
    wait_for_sibling(&a_runtime, joined, c.device_id(), true).await;
    tokio::time::sleep(Duration::from_secs(10)).await;

    // The second device returns: its runtime's first pass records its own
    // Space; account sync has not brought the first device's records yet.
    let b_runtime = spawn_runtime(&b, &network);
    wait_for(|| {
        b.app
            .scoped_rooms()
            .space_directory()
            .is_ok_and(|directory| space_directory::directory_lists(&directory, own))
    })
    .await;
    assert!(!lists_space(&b, joined));

    // Account sync commits the first device's records, and a pass for the
    // second device's own Space reads the directory before account sync
    // tells the runtime.
    append_account_core(&a, &b);
    b.app
        .scoped_room_runtime
        .runtime_events()
        .publish(ScopedRuntimeEvent::Room(own));
    tokio::time::sleep(Duration::from_millis(100)).await;
    b.app.notify_account_projection_changed(b.account_id());

    assert!(
        holds_within(Duration::from_secs(30), || shows_text(
            &b,
            joined,
            channel_id,
            "while the second device was away"
        ))
        .await,
        "the returning device never fetched the Space its directory lists"
    );
    assert!(lists_space(&b, joined));

    let _ = b_runtime.shutdown().await;
    let _ = c_runtime.shutdown().await;
    let _ = a_runtime.shutdown().await;
}

/// ADR 0055 plan slice S37d (C3-3): a device with no state of a Space pulls
/// it whole although its Space scope holds more than three hundred
/// operations and one writer lane more than four hundred -- each answer the
/// oldest part it lacks, so nothing piles up waiting on a base that has not
/// arrived -- and each scope once what it rests on arrived, so the whole
/// Space comes over one session.
#[tokio::test(start_paused = true)]
async fn a_cold_device_pulls_a_space_with_long_scopes() {
    const RENAMES: u64 = 320;
    const MESSAGES: u64 = 420;
    let seed = fresh_seed();
    let a = Device::import("s37-cold-a", &seed).await;
    let b = Device::import("s37-cold-b", &seed).await;
    let base = test_now_ms() - 600_000;
    let rooms = a.app.scoped_rooms();
    let room_id = rooms
        .create_space(&a.device, "Long", base)
        .expect("create the Space")
        .room_id;
    for index in 0..RENAMES {
        rooms
            .rename_space(
                &a.device,
                room_id,
                &format!("Long {index}"),
                base + 1 + index,
            )
            .expect("rename the Space");
    }
    let lane_base = base + 1_000;
    let channel_id = rooms
        .create_channel(&a.device, room_id, "general", lane_base)
        .expect("create a channel");
    for index in 0..MESSAGES {
        let now_ms = lane_base + 10 + 2 * index;
        send(&a, room_id, channel_id, &format!("message {index}"), now_ms);
    }
    let space_operations =
        authoring::fetch_scope_operations(a.app.store(), authoring::space_scope(room_id))
            .expect("read the Space scope");
    assert!(space_operations.len() > 300);

    pair(&a, &b);
    record_directory(&a);
    sync_account_core(&a, &b);
    let (network, links) = counted_network();
    let a_runtime = spawn_runtime(&a, &network);
    let b_runtime = spawn_runtime(&b, &network);
    let last = format!("message {}", MESSAGES - 1);
    let last_name = format!("Long {}", RENAMES - 1);
    wait_for(|| {
        shows_text(&b, room_id, channel_id, &last)
            && b.app.scoped_rooms().list_spaces().is_ok_and(|spaces| {
                spaces
                    .iter()
                    .any(|space| space.name.as_ref() == last_name.as_str())
            })
    })
    .await;
    let lane_operations = authoring::channel_writer_scopes(&b.app, room_id, channel_id)
        .expect("list the channel's writer lanes")
        .into_iter()
        .map(|lane| {
            authoring::fetch_scope_operations(b.app.store(), lane)
                .expect("read a writer lane")
                .len()
        })
        .max()
        .unwrap_or(0);
    assert!(
        lane_operations > 400,
        "{lane_operations} operations in the lane"
    );
    // M1: one session did it all -- two links at most, should both devices
    // have dialed at once -- none ended and dialed again.
    assert!(link_count(&links) <= 2, "{} links", link_count(&links));

    let _ = b_runtime.shutdown().await;
    let _ = a_runtime.shutdown().await;
}

/// ADR 0055 plan slice S37d (B2): two online devices of one member account
/// each keep their session with another member's device -- sessions are
/// kept per device, so neither displaces the other's and nobody redials.
#[tokio::test(start_paused = true)]
async fn two_online_devices_of_a_member_account_keep_their_sessions() {
    crate::scoped_room::test_support::bounded_session(keep_online_member_sessions()).await;
}

async fn keep_online_member_sessions() {
    let seed = fresh_seed();
    let owner = Device::create("s37-two-online-owner").await;
    let m1 = Device::import("s37-two-online-m1", &seed).await;
    let m2 = Device::import("s37-two-online-m2", &seed).await;
    pair(&m1, &m2);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = room_with_members(&owner, &[&m1], base);
    register(&m2, &owner, room_id);
    register(&owner, &m1, room_id);
    import_room(&owner, &m2, room_id, channel_id);

    let (network, links) = counted_network();
    let owner_runtime = spawn_runtime(&owner, &network);
    let m1_runtime = spawn_runtime(&m1, &network);
    let m2_runtime = spawn_runtime(&m2, &network);
    tokio::time::sleep(Duration::from_secs(120)).await;
    let settled = link_count(&links);
    tokio::time::sleep(Duration::from_secs(600)).await;
    let later = link_count(&links);
    assert!(
        later - settled <= 3,
        "{} handshakes in ten virtual minutes",
        later - settled
    );

    let _ = m2_runtime.shutdown().await;
    let _ = m1_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// How soon a message must reach every other online device of the Space in
/// [`two_online_devices_of_an_account_stay_connected_and_hear_every_message_at_once`]:
/// well within one anti-entropy round (30 s, `super::sync`'s
/// `SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`), so only live traffic can make it.
const LIVE_DELIVERY_BOUND: Duration = Duration::from_secs(3);

/// Whether `device` shows `account_id` online in `room_id`. Never panics.
fn online_in(device: &Device, room_id: RoomId, account_id: AccountId) -> bool {
    device
        .app
        .scoped_rooms()
        .space_presence(room_id)
        .is_ok_and(|members| {
            members
                .iter()
                .any(|member| member.account_id == account_id && member.online)
        })
}

/// Polls `condition` every 100 virtual milliseconds for up to `bound`, and
/// tells whether it held by then.
async fn holds_within(bound: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + bound;
    loop {
        if condition() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Test round 1, T1 (two devices of one account knocked each other off): an
/// account's two online devices and another member's device share a Space.
/// Once the first sessions settle, ten virtual minutes bring no dial after
/// dial, every device shows both accounts online all along, every message
/// the member sends reaches both of the account's devices, and every one
/// the first device sends reaches its sibling and the member, within
/// [`LIVE_DELIVERY_BOUND`]. The member's device used to send its live
/// traffic to the account's newest session alone, and nothing but
/// anti-entropy carried a device's own messages to its sibling, so the other
/// device heard of a message only at its next anti-entropy round.
#[tokio::test(start_paused = true)]
async fn two_online_devices_of_an_account_stay_connected_and_hear_every_message_at_once() {
    let seed = fresh_seed();
    let member = Device::create("t1-two-devices-member").await;
    let first = Device::import("t1-two-devices-first", &seed).await;
    let second = Device::import("t1-two-devices-second", &seed).await;
    pair(&first, &second);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = room_with_members(&member, &[&first], base);
    register(&second, &member, room_id);
    register(&member, &first, room_id);
    import_room(&first, &second, room_id, channel_id);
    first
        .app
        .scoped_rooms()
        .sweep_channels(
            &first.device,
            room_id,
            &own_devices(first.account_id()),
            base + 1_000,
        )
        .expect("seal the channel's keys to the sibling");
    import_room(&first, &second, room_id, channel_id);

    let (network, links) = counted_network();
    let member_runtime = spawn_runtime(&member, &network);
    let first_runtime = spawn_runtime(&first, &network);
    let second_runtime = spawn_runtime(&second, &network);
    let mut sent_at = test_now_ms();
    send(&member, room_id, channel_id, "warming up", sent_at);
    wait_for(|| {
        shows_text(&first, room_id, channel_id, "warming up")
            && shows_text(&second, room_id, channel_id, "warming up")
    })
    .await;
    wait_for_sibling(&first_runtime, room_id, second.device_id(), true).await;
    tokio::time::sleep(Duration::from_secs(120)).await;
    let settled = link_count(&links);

    let accounts = [member.account_id(), first.account_id()];
    for step in 0..60 {
        tokio::time::sleep(Duration::from_secs(10)).await;
        for (name, device) in [("member", &member), ("first", &first), ("second", &second)] {
            for account_id in accounts {
                assert!(
                    online_in(device, room_id, account_id),
                    "{name} showed {account_id:?} offline after {} virtual seconds",
                    10 * (step + 1)
                );
            }
        }
    }
    let later = link_count(&links);
    assert!(
        later - settled <= 1,
        "{} handshakes in ten virtual minutes: sessions ended and were dialed again",
        later - settled
    );

    for round in 0..3 {
        tokio::time::sleep(Duration::from_secs(11)).await;
        sent_at = test_now_ms().max(sent_at + 10);
        let text = format!("from the member, round {round}");
        send(&member, room_id, channel_id, &text, sent_at);
        let reached = holds_within(LIVE_DELIVERY_BOUND, || {
            shows_text(&first, room_id, channel_id, &text)
                && shows_text(&second, room_id, channel_id, &text)
        })
        .await;
        assert!(
            reached,
            "round {round}: the member's message did not reach both of the account's devices \
             within {LIVE_DELIVERY_BOUND:?} (first: {}, second: {})",
            shows_text(&first, room_id, channel_id, &text),
            shows_text(&second, room_id, channel_id, &text)
        );
    }
    for round in 0..3 {
        tokio::time::sleep(Duration::from_secs(11)).await;
        sent_at = test_now_ms().max(sent_at + 10);
        let text = format!("from the first device, round {round}");
        send(&first, room_id, channel_id, &text, sent_at);
        let reached = holds_within(LIVE_DELIVERY_BOUND, || {
            shows_text(&second, room_id, channel_id, &text)
                && shows_text(&member, room_id, channel_id, &text)
        })
        .await;
        assert!(
            reached,
            "round {round}: the first device's message did not reach its sibling and the \
             member within {LIVE_DELIVERY_BOUND:?} (second: {}, member: {})",
            shows_text(&second, room_id, channel_id, &text),
            shows_text(&member, room_id, channel_id, &text)
        );
    }

    let _ = second_runtime.shutdown().await;
    let _ = first_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// Design test 3 (decisions 65, 66 and 68): a device recovered from the
/// seed, whose account revoked its old device, holds no directory and no
/// sibling; it redeems a link to a member's device, which holds its account
/// for a member and answers `JoinAlreadyMember`. The member learns the new
/// authority, rotates the channel away from the revoked device and seals
/// the new device the current epoch and every retained one, so the whole
/// history reads; the revoked device is refused at the handshake.
#[tokio::test(start_paused = true)]
async fn a_recovered_device_whose_old_device_is_revoked_regains_every_key_from_a_member() {
    let seed = fresh_seed();
    let owner = Device::create("s37-recovery-owner").await;
    let old = Device::import("s37-recovery-old", &seed).await;
    let base = test_now_ms();
    let (room_id, channel_id, _tickets) = room_with_members(&owner, &[&old], base);
    send(
        &owner,
        room_id,
        channel_id,
        "in the first epoch",
        base + 100,
    );
    rotate(&owner, room_id, channel_id, base + 110);
    send(
        &owner,
        room_id,
        channel_id,
        "in the second epoch",
        base + 120,
    );

    let recovered = Device::import("s37-recovery-new", &seed).await;
    merge_governance(&recovered, &old);
    revoke(&recovered, &old);

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let recovered_runtime = spawn_runtime(&recovered, &network);
    // A member's own device asks as a member: the link names no record.
    let link = ScopedJoinLink::new(
        room_id,
        hub_core::ids::RoomOperationId::from_bytes([0x6e; 32]),
        hub_crypto::RoomJoinLinkKey::from_seed(zeroize::Zeroizing::new([0x6e; 32])),
        loopback_endpoint_hint(owner.endpoint_id()),
    );
    let redeemed = tokio::time::timeout(
        Duration::from_secs(60),
        recovered_runtime.redeem_join_link(link, None, None),
    )
    .await
    .expect("the redemption finishes within 60 virtual seconds")
    .expect("the link device answers");
    assert_eq!(redeemed, ScopedJoinLinkRedemption::Joined(room_id));

    wait_for(|| {
        shows_text(&recovered, room_id, channel_id, "in the first epoch")
            && shows_text(&recovered, room_id, channel_id, "in the second epoch")
    })
    .await;
    wait_for(|| {
        let reached = current_epoch_devices(&owner, room_id, channel_id);
        reached.contains(&recovered.device_id()) && !reached.contains(&old.device_id())
    })
    .await;
    assert!(refused_at_handshake(&old, &owner, room_id).await);

    let _ = recovered_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// Design test 4 (decision 64): a new device's message reaches the
/// Space's owner only through a third member; the owner holds the author's
/// older authority, keeps the message waiting on a newer one, fetches it
/// through the relay and admits it.
#[tokio::test(start_paused = true)]
async fn a_new_devices_message_relayed_by_a_third_member_is_admitted_after_the_authority_refresh() {
    let seed = fresh_seed();
    let owner = Device::create("s37-relay-owner").await;
    let member = Device::create("s37-relay-member").await;
    let a = Device::import("s37-relay-a", &seed).await;
    let base = test_now_ms();
    let (room_id, channel_id, _tickets) = room_with_members(&owner, &[&member, &a], base);

    // The account pairs a second device, which learns the Space from its
    // sibling, and the sibling seals it the channel's keys.
    let b = Device::import("s37-relay-b", &seed).await;
    pair(&a, &b);
    register(&b, &owner, room_id);
    register(&b, &member, room_id);
    import_room(&a, &b, room_id, channel_id);
    let own_devices = SweepTarget {
        channels: SweptChannels::Every,
        losses: Some(BTreeSet::new()),
        accounts: Some(BTreeSet::from([a.account_id()])),
        seal_others: true,
    };
    a.app
        .scoped_rooms()
        .sweep_channels(&a.device, room_id, &own_devices, test_now_ms())
        .expect("seal the channel's keys to the sibling");
    import_room(&a, &b, room_id, channel_id);
    send(
        &b,
        room_id,
        channel_id,
        "from the new device",
        test_now_ms(),
    );

    // The owner can reach the new device only through the member.
    let network = MemoryNetwork::new();
    network.partition(b.endpoint_id(), owner.endpoint_id());
    let owner_runtime = spawn_runtime(&owner, &network);
    let member_runtime = spawn_runtime(&member, &network);
    let b_runtime = spawn_runtime(&b, &network);
    wait_for(|| shows_text(&owner, room_id, channel_id, "from the new device")).await;

    let _ = b_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// Design test 5 (decision 62): a leave on one device, and a kick one
/// device admitted, reach the account's other device as `LEFT` records,
/// which hide the Space there while its own state still shows the
/// membership; its runtime dials nobody for a hidden Space.
#[tokio::test(start_paused = true)]
async fn a_leave_and_a_kick_one_device_sees_hide_the_space_on_its_sibling() {
    let seed = fresh_seed();
    let owner = Device::create("s37-left-owner").await;
    let a = Device::import("s37-left-a", &seed).await;
    let b = Device::import("s37-left-b", &seed).await;
    pair(&a, &b);
    let base = test_now_ms();
    let (left_room, left_channel, _) = room_with_members(&owner, &[&a], base);
    let (kicked_room, kicked_channel, _) = room_with_members(&owner, &[&a], base + 1_000);
    for (room_id, channel_id) in [(left_room, left_channel), (kicked_room, kicked_channel)] {
        register(&b, &owner, room_id);
        import_room(&owner, &b, room_id, channel_id);
    }
    record_directory(&a);
    sync_account_core(&a, &b);
    assert!(lists_space(&b, left_room) && lists_space(&b, kicked_room));

    a.app
        .scoped_rooms()
        .leave_space(&a.device, left_room, base + 2_000)
        .expect("leave the Space");
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, kicked_room, a.account_id(), base + 2_010)
        .expect("kick the account");
    import_scope(&owner, &a, kicked_room, authoring::space_scope(kicked_room));
    assert_eq!(
        record_directory(&a),
        1,
        "the kick is recorded; the leave was already"
    );
    sync_account_core(&a, &b);

    for room_id in [left_room, kicked_room] {
        let state = space_state(&b, room_id);
        assert!(
            state.is_member(b.account_id()),
            "its own state still shows it"
        );
        assert!(!lists_space(&b, room_id), "yet the directory hides it");
    }

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let b_runtime = spawn_runtime(&b, &network);
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(b_runtime.connected_peers(left_room).await.is_empty());
    assert!(b_runtime.connected_peers(kicked_room).await.is_empty());

    let _ = b_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// ADR 0055 plan slices S37c and S37d (C3-2): a device that hid a Space for a
/// leave another device recorded shows it again once the account rejoins on
/// that device: the directory lists the new incarnation, which the device
/// has not admitted, so it fetches it from its sibling.
#[tokio::test(start_paused = true)]
async fn a_rejoin_on_another_device_unhides_the_space() {
    let seed = fresh_seed();
    let owner = Device::create("s37-rejoin-owner").await;
    let a1 = Device::import("s37-rejoin-a1", &seed).await;
    let a2 = Device::import("s37-rejoin-a2", &seed).await;
    pair(&a1, &a2);
    let base = test_now_ms();
    let (room_id, channel_id, _) = room_with_members(&owner, &[&a1], base);
    register(&a2, &owner, room_id);
    import_room(&owner, &a2, room_id, channel_id);
    record_directory(&a1);
    sync_account_core(&a1, &a2);

    a1.app
        .scoped_rooms()
        .leave_space(&a1.device, room_id, base + 1_000)
        .expect("leave the Space");
    sync_account_core(&a1, &a2);
    assert!(!lists_space(&a2, room_id), "the leave hides it");
    import_scope(&a1, &owner, room_id, authoring::space_scope(room_id));

    let (rejoined, _) = admit(&owner, &a1, room_id, base + 2_000);
    assert_eq!(record_directory(&a1), 1, "the rejoin is recorded");
    sync_account_core(&a1, &a2);

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let a1_runtime = spawn_runtime(&a1, &network);
    let a2_runtime = spawn_runtime(&a2, &network);
    wait_for(|| lists_space(&a2, room_id) && member_under(&a2, room_id, rejoined)).await;

    let _ = a2_runtime.shutdown().await;
    let _ = a1_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn hidden_space_invite_rejoin_converges_after_leave() {
    hidden_space_invite_rejoin(true).await;
}

#[tokio::test(start_paused = true)]
async fn hidden_space_invite_rejoin_converges_when_issuer_still_sees_member() {
    hidden_space_invite_rejoin(false).await;
}

async fn hidden_space_invite_rejoin(leave: bool) {
    let owner_seed = fresh_seed();
    let member_seed = fresh_seed();
    let owner = Device::import("rejoin-owner", &owner_seed).await;
    let owner_sibling = Device::import("rejoin-owner-sibling", &owner_seed).await;
    let member = Device::import("rejoin-member", &member_seed).await;
    let member_sibling = Device::import("rejoin-member-sibling", &member_seed).await;
    pair(&owner, &owner_sibling);
    pair(&member, &member_sibling);
    let base = test_now_ms() - 10_000;
    let (room, channel, _) = room_with_members(&owner, &[&member], base);
    for sibling in [&owner_sibling, &member_sibling] {
        register(sibling, &owner, room);
        register(sibling, &member, room);
        import_room(&owner, sibling, room, channel);
    }
    let old = space_state(&member, room)
        .membership(member.account_id())
        .unwrap();
    record_directory(&member);
    sync_account_core(&member, &member_sibling);
    if leave {
        member_sibling
            .app
            .scoped_rooms()
            .leave_space(&member_sibling.device, room, base + 1_000)
            .unwrap();
        import_scope(&member_sibling, &owner, room, authoring::space_scope(room));
    } else {
        member_sibling
            .app
            .scoped_rooms()
            .record_space_left(&member_sibling.device, room, old, base + 1_000)
            .unwrap();
    }
    sync_account_core(&member_sibling, &member);
    assert!(!lists_space(&member, room));
    assert_eq!(
        space_state(&member, room).membership(member.account_id()),
        Some(old)
    );
    let mut ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room, member.account_id(), base + 2_000)
        .unwrap();
    ticket.issuer_endpoint_hint = Some(loopback_endpoint_hint(owner.endpoint_id()));
    let (network, links) = counted_network();
    // Keep the issuer accepting so an unrelated simultaneous-dial tie cannot
    // cancel the redemption before its response.
    let owner_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        super::session_runtime::ScopedSessionFanout {
            outbound_target_per_room: 0,
            ..Default::default()
        },
    );
    let member_runtime = spawn_runtime(&member, &network);
    assert_eq!(member_runtime.redeem_invite(ticket).await.unwrap(), room);
    // After a leave the rejoin founds a new incarnation. While the Space's
    // governance still holds the account a member -- only the directory
    // recorded it as left -- the acceptance founds none (deep audit
    // 2026-11-12, H1), and the Space is listed again under the incarnation
    // the account still holds: a directory LEFT never outlives it.
    wait_for(|| {
        let incarnation = space_state(&member, room).membership(member.account_id());
        lists_space(&member, room)
            && incarnation.is_some()
            && (incarnation != Some(old)) == leave
            && incarnation == space_state(&owner, room).membership(member.account_id())
    })
    .await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(link_count(&links), 1, "the redemption session stays up");
    let rejoined = space_state(&member, room)
        .membership(member.account_id())
        .unwrap();
    sync_account_core(&member, &member_sibling);
    sync_account_core(&owner, &owner_sibling);
    let owner_sibling_runtime = spawn_runtime(&owner_sibling, &network);
    let member_sibling_runtime = spawn_runtime(&member_sibling, &network);
    wait_for(|| {
        [&owner, &owner_sibling, &member, &member_sibling]
            .into_iter()
            .all(|device| {
                space_state(device, room).membership(member.account_id()) == Some(rejoined)
                    && lists_space(device, room)
            })
    })
    .await;
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert!(!member_runtime.connected_peers(room).await.is_empty());
    let _ = member_sibling_runtime.shutdown().await;
    let _ = owner_sibling_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// ADR 0055 plan slices S37c and S37d (C3-2): a device that admitted its
/// account's kick holds the Space but is no member there; once the account
/// rejoins on another device, it fetches the rejoin from that sibling, which
/// takes it for a member although its own state does not.
#[tokio::test(start_paused = true)]
async fn a_device_that_saw_its_account_kicked_fetches_the_rejoin_from_a_sibling() {
    let seed = fresh_seed();
    let owner = Device::create("s37-kicked-owner").await;
    let a1 = Device::import("s37-kicked-a1", &seed).await;
    let a2 = Device::import("s37-kicked-a2", &seed).await;
    pair(&a1, &a2);
    let base = test_now_ms();
    let (room_id, channel_id, _) = room_with_members(&owner, &[&a1], base);
    register(&a2, &owner, room_id);
    import_room(&owner, &a2, room_id, channel_id);

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, a1.account_id(), base + 1_000)
        .expect("kick the account");
    import_scope(&owner, &a1, room_id, authoring::space_scope(room_id));
    import_scope(&owner, &a2, room_id, authoring::space_scope(room_id));
    assert!(!space_state(&a2, room_id).is_member(a2.account_id()));

    let (rejoined, _) = admit(&owner, &a1, room_id, base + 2_000);
    record_directory(&a1);
    sync_account_core(&a1, &a2);
    let syncing = a2
        .app
        .scoped_rooms()
        .syncing_spaces()
        .expect("list the syncing Spaces");
    assert!(syncing.iter().any(|space| space.room_id == room_id));

    let network = MemoryNetwork::new();
    let a1_runtime = spawn_runtime(&a1, &network);
    let a2_runtime = spawn_runtime(&a2, &network);
    wait_for(|| member_under(&a2, room_id, rejoined) && lists_space(&a2, room_id)).await;

    let _ = a2_runtime.shutdown().await;
    let _ = a1_runtime.shutdown().await;
}

/// ADR 0055 plan slices S37c and S37d (C3-2): a device holding a Space's
/// genesis whose acceptance of the account waits here -- its invite never
/// arrived -- keeps fetching the Space across a restart of its runtime, and
/// admits the acceptance once its sibling is reachable.
#[tokio::test(start_paused = true)]
async fn a_pending_acceptance_is_fetched_after_a_restart() {
    let seed = fresh_seed();
    let owner = Device::create("s37-pending-owner").await;
    let a1 = Device::import("s37-pending-a1", &seed).await;
    let a2 = Device::import("s37-pending-a2", &seed).await;
    pair(&a1, &a2);
    let base = test_now_ms();
    let (room_id, _channel_id, _) = room_with_members(&owner, &[&a1], base);
    register(&a2, &owner, room_id);
    // Every Space-scope operation but the account's invite: its acceptance
    // waits on it.
    let operations: Vec<_> =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read the Space scope")
            .into_iter()
            .filter(|operation| {
                !matches!(
                    decode_room_scoped_control_action(operation),
                    Ok(DecodedRoomScopedControlAction::TargetInviteCreated(_))
                )
            })
            .collect();
    import_operations(&owner, &a2, room_id, operations);
    let incarnation = space_state(&a1, room_id)
        .membership(a1.account_id())
        .expect("a member on its first device");
    assert!(!member_under(&a2, room_id, incarnation));
    record_directory(&a1);
    sync_account_core(&a1, &a2);

    // Its sibling offline, the device's runtime gets nowhere, and stops.
    let network = MemoryNetwork::new();
    let first_run = spawn_runtime(&a2, &network);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(!member_under(&a2, room_id, incarnation));
    let _ = first_run.shutdown().await;

    let a1_runtime = spawn_runtime(&a1, &network);
    let second_run = spawn_runtime(&a2, &network);
    wait_for(|| member_under(&a2, room_id, incarnation) && lists_space(&a2, room_id)).await;

    let _ = second_run.shutdown().await;
    let _ = a1_runtime.shutdown().await;
}

/// SW-14: a device that learned a Space only from its account's directory,
/// and died before any of the Space reached it -- its links cut as a killed
/// process's are -- fetches the Space once it starts again after a process
/// restart, which keeps only durable state. Its two siblings hold the Space
/// and keep their own sibling sessions, so the restarted device has to dial
/// for it itself.
#[tokio::test(start_paused = true)]
async fn a_space_known_only_from_the_directory_is_fetched_after_a_restart() {
    let seed = fresh_seed();
    let owner = Device::create("sw14-owner").await;
    let member = Device::create("sw14-member").await;
    let a1 = Device::import("sw14-a1", &seed).await;
    let a2 = Device::import("sw14-a2", &seed).await;
    let a3 = Device::import("sw14-a3", &seed).await;
    pair_all(&[&a1, &a2, &a3]);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = room_with_members(&owner, &[&member, &a1], base);
    send(
        &owner,
        room_id,
        channel_id,
        "before the sibling knew",
        base + 300,
    );
    import_room(&owner, &a1, room_id, channel_id);
    import_room(&owner, &a3, room_id, channel_id);

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let member_runtime = spawn_runtime(&member, &network);
    let a1_runtime = spawn_runtime(&a1, &network);
    let a3_runtime = spawn_runtime(&a3, &network);
    tokio::time::sleep(Duration::from_secs(5)).await;
    // The third device learns the Space from the directory alone and dies
    // before any of it arrives.
    let first_run = spawn_runtime(&a2, &network);
    record_directory(&a1);
    sync_account_core(&a1, &a2);
    network.restart_links(a2.endpoint_id());
    let _ = first_run.shutdown().await;
    assert!(!lists_space(&a2, room_id));
    assert_eq!(
        a2.app
            .scoped_rooms()
            .syncing_spaces()
            .expect("list the syncing Spaces")
            .iter()
            .map(|space| space.room_id)
            .collect::<Vec<_>>(),
        vec![room_id],
        "known from the directory alone"
    );
    tokio::time::sleep(Duration::from_secs(50)).await;

    let a2 = a2.restart().await;
    let second_run = spawn_runtime(&a2, &network);
    wait_for(|| {
        lists_space(&a2, room_id) && shows_text(&a2, room_id, channel_id, "before the sibling knew")
    })
    .await;

    let _ = second_run.shutdown().await;
    let _ = a3_runtime.shutdown().await;
    let _ = a1_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// SW-18: every device of a member account holds a session of its own with
/// a peer while the peer's room has room. A third device of an account used
/// to be refused `BUSY` for as long as two of its siblings held sessions
/// there -- a first-come cap any two long-lived sessions held for good.
#[tokio::test(start_paused = true)]
async fn every_device_of_a_three_device_member_gets_its_own_session() {
    crate::scoped_room::test_support::bounded_session(connect_three_devices()).await;
}

async fn connect_three_devices() {
    let seed = fresh_seed();
    let owner = Device::create("sw18-owner").await;
    let a1 = Device::import("sw18-a1", &seed).await;
    let a2 = Device::import("sw18-a2", &seed).await;
    let a3 = Device::import("sw18-a3", &seed).await;
    pair_all(&[&a1, &a2, &a3]);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = room_with_members(&owner, &[&a1], base);
    import_room(&owner, &a2, room_id, channel_id);
    import_room(&owner, &a3, room_id, channel_id);

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let runtimes = [
        spawn_runtime(&a1, &network),
        spawn_runtime(&a2, &network),
        spawn_runtime(&a3, &network),
    ];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
    let mut held = 0;
    while tokio::time::Instant::now() < deadline {
        held = owner_runtime.installed_session_count(room_id).await;
        if held >= 3 {
            break;
        }
        tokio::time::sleep(WAIT_FOR_POLL).await;
    }
    assert!(
        held >= 3,
        "the owner holds sessions with {held} of the account's three devices"
    );

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
    let _ = owner_runtime.shutdown().await;
}

/// ADR 0055 plan slice S37d (C3-5): revoking a sibling ends its live session
/// with every other device of the account, and a device paired in its place
/// gets one of its own.
#[tokio::test(start_paused = true)]
async fn a_revoked_siblings_session_ends_and_its_replacement_gets_one() {
    crate::scoped_room::test_support::bounded_session(replace_revoked_sibling()).await;
}

async fn replace_revoked_sibling() {
    let seed = fresh_seed();
    let a = Device::import("s37-replace-a", &seed).await;
    let b = Device::import("s37-replace-b", &seed).await;
    let c = Device::import("s37-replace-c", &seed).await;
    pair(&a, &b);
    let base = test_now_ms() - 60_000;
    let rooms = a.app.scoped_rooms();
    let room_id = rooms
        .create_space(&a.device, "Own", base)
        .expect("create the Space")
        .room_id;
    let channel_id = rooms
        .create_channel(&a.device, room_id, "general", base + 10)
        .expect("create a channel");
    import_room(&a, &b, room_id, channel_id);

    let network = MemoryNetwork::new();
    let a_runtime = spawn_runtime(&a, &network);
    let b_runtime = spawn_runtime(&b, &network);
    wait_for_sibling(&a_runtime, room_id, b.device_id(), true).await;

    revoke(&a, &b);
    wait_for_sibling(&a_runtime, room_id, b.device_id(), false).await;

    pair(&a, &c);
    record_directory(&a);
    sync_account_core(&a, &c);
    let c_runtime = spawn_runtime(&c, &network);
    wait_for_sibling(&a_runtime, room_id, c.device_id(), true).await;
    wait_for(|| lists_space(&c, room_id)).await;
    assert!(
        !a_runtime
            .sibling_peers(room_id)
            .await
            .contains(&b.device_id())
    );

    let _ = c_runtime.shutdown().await;
    let _ = b_runtime.shutdown().await;
    let _ = a_runtime.shutdown().await;
}

/// Design test 6 (decision 66): a device its account revoked is
/// refused at the handshake by a member that learned the revocation, and a
/// `manage_channels` holder rotates every channel whose current epoch
/// reached it.
#[tokio::test(start_paused = true)]
async fn a_revoked_device_is_refused_and_a_manager_rotates_away_from_it() {
    let seed = fresh_seed();
    let owner = Device::create("s37-revoked-owner").await;
    let a = Device::import("s37-revoked-a", &seed).await;
    let b = Device::import("s37-revoked-b", &seed).await;
    pair(&a, &b);
    let base = test_now_ms();
    let (room_id, channel_id, _) = room_with_members(&owner, &[&a], base);
    assert!(current_epoch_devices(&owner, room_id, channel_id).contains(&b.device_id()));

    revoke(&a, &b);
    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let a_runtime = spawn_runtime(&a, &network);
    wait_for(|| {
        let reached = current_epoch_devices(&owner, room_id, channel_id);
        reached.contains(&a.device_id()) && !reached.contains(&b.device_id())
    })
    .await;
    assert!(refused_at_handshake(&b, &owner, room_id).await);

    let _ = a_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// ADR 0055 plan slice S37f (C3-4): a device of an account removed from a
/// Space while it was offline, four hundred Space-scope operations behind,
/// is served the part of the removal's past it lacks, oldest first, and
/// admits its removal.
#[tokio::test(start_paused = true)]
async fn a_removed_device_far_behind_admits_its_removal() {
    const RENAMES: u64 = 400;
    let owner = Device::create("s37-notice-owner").await;
    let member = Device::create("s37-notice-member").await;
    let base = test_now_ms() - 600_000;
    let (room_id, _channel_id, _) = room_with_members(&owner, &[&member], base);
    let rooms = owner.app.scoped_rooms();
    for index in 0..RENAMES {
        rooms
            .rename_space(
                &owner.device,
                room_id,
                &format!("Busy {index}"),
                base + 100 + index,
            )
            .expect("rename the Space");
    }
    rooms
        .kick_member(&owner.device, room_id, member.account_id(), base + 1_000)
        .expect("kick the member");
    assert!(space_state(&member, room_id).is_member(member.account_id()));

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let member_runtime = spawn_runtime(&member, &network);
    wait_for(|| !space_state(&member, room_id).is_member(member.account_id())).await;

    let _ = member_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// Design test 7 (decision 68): a device of a member account with no
/// state of the Space redeems the invite its account joined through; the
/// issuer answers `JoinAlreadyMember`, the redemption succeeds and the
/// device syncs the Space.
#[tokio::test(start_paused = true)]
async fn a_member_device_redeeming_its_accounts_invite_is_answered_already_member() {
    let seed = fresh_seed();
    let owner = Device::create("s37-already-owner").await;
    let a = Device::import("s37-already-a", &seed).await;
    let base = test_now_ms();
    let (room_id, channel_id, tickets) = room_with_members(&owner, &[&a], base);
    send(&owner, room_id, channel_id, "welcome back", base + 100);

    let fresh = Device::import("s37-already-fresh", &seed).await;
    pair(&a, &fresh);
    let mut ticket = tickets.into_iter().next().expect("the account's invite");
    ticket.issuer_endpoint_hint = Some(loopback_endpoint_hint(owner.endpoint_id()));

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let fresh_runtime = spawn_runtime(&fresh, &network);
    let redemption = fresh_runtime.redeem_invite(ticket);
    let redeemed = tokio::time::timeout(Duration::from_secs(60), redemption)
        .await
        .expect("the redemption finishes within 60 virtual seconds")
        .expect("the issuer answers");
    assert_eq!(redeemed, room_id);
    wait_for(|| {
        lists_space(&fresh, room_id) && shows_text(&fresh, room_id, channel_id, "welcome back")
    })
    .await;

    let _ = fresh_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// Every operation `holder` holds in `channel_id`'s authority scope.
fn channel_operations(holder: &Device, room_id: RoomId, channel_id: RoomChannelId) -> usize {
    let mut scopes = vec![authoring::channel_scope(room_id, channel_id)];
    scopes.extend(
        authoring::channel_writer_scopes(&holder.app, room_id, channel_id)
            .expect("list the channel's writer lanes"),
    );
    scopes
        .into_iter()
        .map(|scope| {
            authoring::fetch_scope_operations(holder.app.store(), scope)
                .expect("read the channel's operations")
                .len()
        })
        .sum()
}

/// Imports `from`'s authority scope and every writer lane of each of
/// `channels` into `to`: a channel's keys ride its sealers' lanes (ADR 0055
/// plan slice S46a).
fn import_channels(from: &Device, to: &Device, room_id: RoomId, channels: &[RoomChannelId]) {
    for channel_id in channels {
        import_scope(
            from,
            to,
            room_id,
            authoring::channel_scope(room_id, *channel_id),
        );
        for lane in authoring::channel_writer_scopes(&from.app, room_id, *channel_id)
            .expect("list the channel's writer lanes")
        {
            import_scope(from, to, room_id, lane);
        }
    }
}

/// Design test 8's body (decisions 65 and 66, C3-6): `members` other
/// accounts and one account that pairs a second device and then revokes
/// it, in a Space of two channels. The account's own device seals first,
/// and every other reader sweeps once that seal reached it, as each
/// reader's deferred sweep does (`super::sweep`'s "Who seals a changed
/// account's devices"): the pairing costs each channel one seal in the
/// account's lane, opened for it first (ADR 0055 plan slice S46a), and
/// nothing else. The revocation costs each channel one rotation by the
/// owner, its only `manage_channels` holder: its announcement and one
/// operation per [`ROOM_SCOPED_KEYS_SEALED_GROUPS`] reader accounts in
/// the owner's lane, and nothing from any other reader. Returns what each
/// cost one channel.
async fn channel_operations_for_a_pairing_and_a_revocation(members: usize) -> (usize, usize) {
    let seed = fresh_seed();
    let owner = Device::create("s37-seals-owner").await;
    let a = Device::import("s37-seals-a", &seed).await;
    let mut others = Vec::with_capacity(members);
    for index in 0..members {
        others.push(Device::create(&format!("s37-seals-member-{index}")).await);
    }
    let mut joiners: Vec<&Device> = others.iter().collect();
    joiners.push(&a);
    let base = test_now_ms();
    let (room_id, first_channel, _) = room_with_members(&owner, &joiners, base);
    let second_channel = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "second", base + 50_000)
        .expect("create a second channel");
    let channels = [first_channel, second_channel];
    for joiner in &joiners {
        import_channels(&owner, joiner, room_id, &channels);
    }
    let mut readers: Vec<&Device> = vec![&owner];
    readers.extend(others.iter());
    let account_devices = SweepTarget {
        channels: SweptChannels::Every,
        losses: Some(BTreeSet::new()),
        accounts: Some(BTreeSet::from([a.account_id()])),
        seal_others: true,
    };

    // The pairing: the account's own device first, then every other reader.
    let b = Device::import("s37-seals-b", &seed).await;
    pair(&a, &b);
    let before = channel_operations(&owner, room_id, first_channel);
    a.app
        .scoped_rooms()
        .sweep_channels(&a.device, room_id, &account_devices, test_now_ms())
        .expect("seal the sibling's keys");
    for reader in &readers {
        register(reader, &a, room_id);
        import_channels(&a, reader, room_id, &channels);
    }
    for reader in &readers {
        reader
            .app
            .scoped_rooms()
            .sweep_channels(&reader.device, room_id, &account_devices, test_now_ms())
            .expect("sweep the account's devices");
        import_channels(reader, &owner, room_id, &channels);
    }
    let pairing = channel_operations(&owner, room_id, first_channel) - before;
    assert!(current_epoch_devices(&owner, room_id, first_channel).contains(&b.device_id()));

    // The revocation: the owner rotates, then every other reader sweeps.
    revoke(&a, &b);
    let before = channel_operations(&owner, room_id, first_channel);
    for reader in &readers {
        register(reader, &a, room_id);
    }
    owner
        .app
        .scoped_rooms()
        .sweep_channels(&owner.device, room_id, &account_devices, test_now_ms())
        .expect("rotate away from the revoked device");
    for reader in readers.iter().skip(1) {
        import_channels(&owner, reader, room_id, &channels);
        reader
            .app
            .scoped_rooms()
            .sweep_channels(&reader.device, room_id, &account_devices, test_now_ms())
            .expect("sweep the account's devices");
        import_channels(reader, &owner, room_id, &channels);
    }
    let revocation = channel_operations(&owner, room_id, first_channel) - before;
    assert!(!current_epoch_devices(&owner, room_id, first_channel).contains(&b.device_id()));
    (pairing, revocation)
}

/// Design test 8 at a size every run affords: a pairing costs a channel one
/// seal after its sealer's lane opens, a revocation one rotation.
#[tokio::test(start_paused = true)]
async fn a_pairing_and_a_revocation_cost_a_channel_a_bounded_number_of_operations() {
    let members = 4;
    let (pairing, revocation) = channel_operations_for_a_pairing_and_a_revocation(members).await;
    assert_eq!(
        pairing, 2,
        "the lane's OPENED and one seal for the new device"
    );
    // The owner's account, each member's and the account that revoked a device.
    let reader_accounts = members + 2;
    assert!(
        revocation <= 1 + reader_accounts.div_ceil(ROOM_SCOPED_KEYS_SEALED_GROUPS),
        "{revocation} operations for one rotation"
    );
}

/// Design test 8 at 500 members: slow, so run by hand in release mode,
/// alone, with `cargo test --release -p hub-app --lib -- --ignored` and this
/// test's name.
#[ignore]
#[tokio::test(start_paused = true)]
async fn a_pairing_and_a_revocation_cost_a_channel_a_bounded_number_of_operations_at_500_members() {
    let members = 499;
    let (pairing, revocation) = channel_operations_for_a_pairing_and_a_revocation(members).await;
    assert_eq!(
        pairing, 2,
        "the lane's OPENED and one seal for the new device"
    );
    let reader_accounts = members + 2;
    assert!(
        revocation <= 1 + reader_accounts.div_ceil(ROOM_SCOPED_KEYS_SEALED_GROUPS),
        "{revocation} operations for one rotation"
    );
}

/// A sweep of `account_id`'s own devices in every channel, which seals each
/// of them the keys it lacks (ADR 0055 plan slice S37e).
fn own_devices(account_id: AccountId) -> SweepTarget {
    SweepTarget {
        channels: SweptChannels::Every,
        losses: Some(BTreeSet::new()),
        accounts: Some(BTreeSet::from([account_id])),
        seal_others: true,
    }
}

/// Every operation `holder` holds in `account_id`'s writer lane of
/// `channel_id` under `incarnation`.
fn lane_operations(
    holder: &Device,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    incarnation: RoomOperationId,
) -> Vec<SignedRoomScopedOperation> {
    let lane = authoring::writer_scope(room_id, channel_id, account_id, incarnation);
    authoring::fetch_scope_operations(holder.app.store(), lane).expect("read the writer lane")
}

struct CrossDeviceDag {
    d1: Device,
    d2: Device,
    d3: Device,
    reader: Device,
    room: RoomId,
    channel: RoomChannelId,
    parent_original: SignedRoomScopedOperation,
    d1_operations: Vec<SignedRoomScopedOperation>,
    d2_future: Vec<SignedRoomScopedOperation>,
}

fn dag_objects(
    holder: &Device,
    operations: &[SignedRoomScopedOperation],
) -> Vec<hub_store::RoomScopedAdmissionObject> {
    operations
        .iter()
        .filter_map(|operation| {
            let publication = decode_scoped_channel_publication(operation).ok()?;
            let digest = derive_channel_object_commitment_digest(&publication.commitment).unwrap();
            holder.app.store().room_scoped_object(digest).unwrap()
        })
        .collect()
}

fn dag_wants(
    frames: &mut tokio::sync::mpsc::UnboundedReceiver<sync::QueuedFrame>,
) -> Vec<Vec<RoomOperationId>> {
    let mut requests = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        if let hub_core::room_scoped_session::RoomScopedFrameKind::WantOps { operation_ids } =
            frame.frame.kind
        {
            requests.push(operation_ids.into_inner());
        }
    }
    requests
}

async fn make_cross_device_causal_dag() -> CrossDeviceDag {
    let seed = fresh_seed();
    let d1 = Device::import("catchup-dag-d1", &seed).await;
    let d2 = Device::import("catchup-dag-d2", &seed).await;
    let d3 = Device::import("catchup-dag-d3", &seed).await;
    let reader = Device::create("catchup-dag-reader").await;
    pair_all(&[&d1, &d2, &d3]);
    let base = test_now_ms() - 60_000;
    let (room, channel, _) = room_with_members(&d3, &[&reader], base);
    for sibling in [&d1, &d2] {
        register(sibling, &reader, room);
        import_room(&d3, sibling, room, channel);
    }
    let authority = reader
        .app
        .scoped_rooms()
        .resolve_authority(room, d3.account_id())
        .unwrap();
    assert_eq!(
        authority.current_manifest().id_body.active_devices.len(),
        3,
        "all three actual writer devices are authorized before any future body arrives"
    );
    let incarnation = space_state(&d3, room)
        .channel_lane_basis(channel, d3.account_id())
        .unwrap();
    let own = |holder: &Device| {
        let mut operations: Vec<_> =
            lane_operations(holder, room, channel, d3.account_id(), incarnation)
                .into_iter()
                .filter(|operation| {
                    operation.unsigned.id_body.author_device_id == holder.device_id()
                })
                .collect();
        operations.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
        operations
    };
    // d2 already has its OPENED and first create, as in the frozen run.
    send(&d2, room, channel, "d2 before the gap", base + 1_000);
    let d2_baseline = own(&d2);
    assert_eq!(d2_baseline.len(), 2);
    for target in [&d3, &d1, &reader] {
        import_operations(&d2, target, room, d2_baseline.clone());
    }
    let d3_prefix = own(&d3);
    d3.app
        .scoped_rooms()
        .ensure_writer_lane(&d3.device, room, channel, base + 1_100)
        .unwrap();
    let parent = d3
        .app
        .scoped_rooms()
        .send_text(
            &d3.device,
            room,
            channel,
            "d3 withheld parent",
            base + 1_101,
        )
        .unwrap();
    let d3_operations = own(&d3);
    let parent_original = d3_operations
        .iter()
        .find(|operation| operation.unsigned.operation_id == parent.operation_id)
        .unwrap()
        .clone();
    // Keep every predecessor/control needed to admit the withheld parent.
    let before_parent: Vec<_> = d3_operations
        .iter()
        .filter(|operation| {
            operation.unsigned.id_body.author_seq < parent_original.unsigned.id_body.author_seq
        })
        .cloned()
        .collect();
    import_operations(&d3, &reader, room, before_parent);
    assert!(d3_prefix.len() <= d3_operations.len());
    for target in [&d1, &d2] {
        import_operations(&d3, target, room, d3_operations.clone());
    }
    // #51: reactions open no lane any more, so d1 opens its own and writes
    // two messages after d3's create.
    d1.app
        .scoped_rooms()
        .ensure_writer_lane(&d1.device, room, channel, base + 1_199)
        .unwrap();
    for (text, time) in [("d1 first", base + 1_200), ("d1 second", base + 1_201)] {
        d1.app
            .scoped_rooms()
            .send_text(&d1.device, room, channel, text, time)
            .unwrap();
    }
    let d1_before = own(&d1);
    assert_eq!(d1_before[0].unsigned.id_body.author_seq, 1);
    assert_eq!(
        d1_before[0].unsigned.id_body.causal_parents.as_slice(),
        &[parent.operation_id],
        "the actual d1 OPENED waits on d3's create"
    );
    assert_eq!(d1_before.len(), 3);
    let d1_tip = d1_before.last().unwrap().unsigned.operation_id;
    import_operations(&d1, &d2, room, d1_before);
    let q = d2
        .app
        .scoped_rooms()
        .send_text(&d2.device, room, channel, "d2 depends on d1", base + 1_300)
        .unwrap();
    let d2_operations = own(&d2);
    let q_original = d2_operations
        .iter()
        .find(|operation| operation.unsigned.operation_id == q.operation_id)
        .unwrap();
    assert_eq!(q_original.unsigned.id_body.author_seq, 3);
    assert_eq!(
        q_original.unsigned.id_body.causal_parents.as_slice(),
        &[d1_tip]
    );
    import_operations(&d2, &d1, room, d2_operations.clone());
    let r = d1
        .app
        .scoped_rooms()
        .send_text(&d1.device, room, channel, "d1 depends on d2", base + 1_400)
        .unwrap();
    let d1_operations = own(&d1);
    let r_original = d1_operations
        .iter()
        .find(|operation| operation.unsigned.operation_id == r.operation_id)
        .unwrap();
    assert_eq!(r_original.unsigned.id_body.author_seq, 4);
    assert_eq!(
        r_original.unsigned.id_body.causal_parents.as_slice(),
        &[q.operation_id]
    );

    let d2_future = d2_operations
        .into_iter()
        .filter(|operation| operation.unsigned.id_body.author_seq > 2)
        .collect();
    CrossDeviceDag {
        d1,
        d2,
        d3,
        reader,
        room,
        channel,
        parent_original,
        d1_operations,
        d2_future,
    }
}

/// M3: a cross-device causal DAG is admitted at once -- a causal parent other
/// than an operation's own previous operation never holds it -- while the
/// parent's lane gap is still repaired and cooling unchanged. Only an
/// operation whose own `previous_operation_id` is missing waits.
#[tokio::test(start_paused = true)]
async fn a_cross_device_causal_dag_is_admitted_at_once_and_a_missing_previous_waits_while_repair_cools()
 {
    use super::{admission::ScopedLaneGap, sync::WriterQueue};
    let CrossDeviceDag {
        d1,
        d2,
        d3,
        reader,
        room,
        channel,
        parent_original,
        d1_operations,
        d2_future,
    } = make_cross_device_causal_dag().await;
    let repairs = reader.app.scoped_room_runtime.repairs();
    let (queue, mut frames) = WriterQueue::new_for_test();
    let session = repairs.join(room, d3.account_id(), &queue, None);
    let body = &parent_original.unsigned.id_body;
    let gap = ScopedLaneGap {
        scope: body.scope,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
        seq: body.author_seq,
        operation_id: parent_original.unsigned.operation_id,
    };
    session
        .want_lanes(reader.app.store(), &[&gap], |_| true, |_| false)
        .unwrap();
    tokio::time::sleep(Duration::from_secs(100)).await;
    let failed_requests = dag_wants(&mut frames);
    assert_eq!(failed_requests.len(), 7);
    assert!(
        failed_requests
            .iter()
            .all(|ids| ids.contains(&parent_original.unsigned.operation_id))
    );
    assert_eq!(repairs.stats(room).given_up, 1);

    let mut admitted = BTreeSet::new();
    let mut expected_originals = BTreeSet::new();
    for (holder, operations) in [(&d1, d1_operations), (&d2, d2_future)] {
        expected_originals.extend(
            operations
                .iter()
                .map(|operation| operation.unsigned.operation_id),
        );
        let objects = dag_objects(holder, &operations);
        let report = reader
            .app
            .scoped_rooms()
            .admit_batch_from_peer(room, operations, objects, d3.account_id())
            .unwrap();
        assert!(report.rejected.is_empty(), "{report:?}");
        assert!(
            report.pending.is_empty(),
            "M3: a causal parent other than the operation's own previous never holds this DAG: {report:?}"
        );
        admitted.extend(report.admitted.iter().copied());
    }
    for id in &expected_originals {
        assert!(
            admitted.contains(id),
            "the whole cross-device DAG is admitted before its causal parent arrives"
        );
    }
    assert!(
        reader
            .app
            .scoped_room_runtime
            .peek_pending(room)
            .iter()
            .all(|entry| !expected_originals.contains(&entry.operation.unsigned.operation_id)),
        "nothing of the DAG waits in the pending buffer"
    );
    for text in [
        "d1 first",
        "d1 second",
        "d2 depends on d1",
        "d1 depends on d2",
    ] {
        assert!(
            shows_text(&reader, room, channel, text),
            "{text} shows before the causal parent arrives"
        );
    }
    assert!(!shows_text(&reader, room, channel, "d3 withheld parent"));
    session
        .want_lanes(reader.app.store(), &[&gap], |_| true, |_| false)
        .unwrap();
    let causal_requests = dag_wants(&mut frames);
    println!(
        "actual_cross_writer_dag_requests_during_cooling={}",
        causal_requests.len()
    );
    assert!(
        causal_requests.len() <= 1,
        "fresh DAG evidence cannot reset an unrestricted repair budget"
    );

    // This is actual parent admission, not a new advertisement or timeout.
    let objects = dag_objects(&d3, std::slice::from_ref(&parent_original));
    let parent = reader
        .app
        .scoped_rooms()
        .admit_batch_from_peer(
            room,
            vec![parent_original.clone()],
            objects,
            d3.account_id(),
        )
        .unwrap();
    assert_eq!(
        parent.admitted,
        vec![parent_original.unsigned.operation_id],
        "the missing parent itself is admitted on arrival: {parent:?}"
    );
    assert_eq!(
        readable_texts(&reader, room, channel),
        [
            "d2 before the gap",
            "d3 withheld parent",
            "d1 first",
            "d1 second",
            "d2 depends on d1",
            "d1 depends on d2",
        ],
        "the view orders the late parent by its own position, before what was admitted without it"
    );

    // M3's boundary: an operation whose OWN previous is missing still waits,
    // and the previous releases it.
    let incarnation = space_state(&d2, room)
        .channel_lane_basis(channel, d3.account_id())
        .expect("d2 writes the channel under the account's membership lane");
    let first_late = d2
        .app
        .scoped_rooms()
        .send_text(&d2.device, room, channel, "d2 later first", test_now_ms())
        .unwrap();
    let second_late = d2
        .app
        .scoped_rooms()
        .send_text(
            &d2.device,
            room,
            channel,
            "d2 later second",
            test_now_ms() + 1,
        )
        .unwrap();
    let lane = lane_operations(&d2, room, channel, d3.account_id(), incarnation);
    let first_late = lane
        .iter()
        .find(|operation| operation.unsigned.operation_id == first_late.operation_id)
        .cloned()
        .expect("the first later operation is held");
    let second_late = lane
        .iter()
        .find(|operation| operation.unsigned.operation_id == second_late.operation_id)
        .cloned()
        .expect("the second later operation is held");
    let objects = dag_objects(&d2, std::slice::from_ref(&second_late));
    let report = reader
        .app
        .scoped_rooms()
        .admit_batch_from_peer(room, vec![second_late.clone()], objects, d3.account_id())
        .unwrap();
    assert!(report.admitted.is_empty(), "{report:?}");
    assert!(report.rejected.is_empty(), "{report:?}");
    assert!(
        report.pending.iter().any(|pending| {
            pending.operation_id == second_late.unsigned.operation_id
                && matches!(
                    &pending.reason,
                    admission::ScopedAdmissionPendingReason::MissingReference { missing }
                        if missing
                            .iter()
                            .any(|(_, id)| *id == first_late.unsigned.operation_id)
                )
        }),
        "an operation whose own previous_operation_id is missing still waits: {report:?}"
    );
    assert!(!shows_text(&reader, room, channel, "d2 later second"));

    let objects = dag_objects(&d2, std::slice::from_ref(&first_late));
    let released = reader
        .app
        .scoped_rooms()
        .admit_batch_from_peer(room, vec![first_late.clone()], objects, d3.account_id())
        .unwrap();
    assert!(
        released
            .admitted
            .contains(&first_late.unsigned.operation_id)
            && released
                .admitted
                .contains(&second_late.unsigned.operation_id),
        "the previous releases the waiting successor: {released:?}"
    );
    assert!(shows_text(&reader, room, channel, "d2 later first"));
    assert!(shows_text(&reader, room, channel, "d2 later second"));
    assert_eq!(
        index::index_rows(reader.app.store()).unwrap(),
        index::rebuild(&reader.app, room).unwrap()
    );
}

/// Per-invocation transport stall after the authenticated handshake. The
/// sender's sync reader takes no bytes; both production writer queues and
/// the peer's ordinary opening/heads traffic continue. No global hook.
#[derive(Default)]
struct CatchupReadGate {
    open: std::sync::atomic::AtomicBool,
    waiter: Mutex<Option<std::task::Waker>>,
}

impl CatchupReadGate {
    fn release(&self) {
        self.open.store(true, std::sync::atomic::Ordering::Release);
        if let Some(waiter) = self.waiter.lock().unwrap().take() {
            waiter.wake();
        }
    }
}

struct CatchupFrozenRecv {
    inner: hub_net::ScopedRecvStream,
    gate: Arc<CatchupReadGate>,
}

impl tokio::io::AsyncRead for CatchupFrozenRecv {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if !this.gate.open.load(std::sync::atomic::Ordering::Acquire) {
            *this.gate.waiter.lock().unwrap() = Some(cx.waker().clone());
            if !this.gate.open.load(std::sync::atomic::Ordering::Acquire) {
                return std::task::Poll::Pending;
            }
        }
        this.inner.as_mut().poll_read(cx, buf)
    }
}

#[derive(Default)]
struct CatchupWireTrace {
    partial: std::collections::BTreeMap<(u64, u64, bool), Vec<u8>>,
    wants: Vec<Vec<RoomOperationId>>,
}

impl CatchupWireTrace {
    fn note(&mut self, write: MemoryStreamWrite<'_>, reader_id: IrohEndpointId) {
        use hub_core::{
            codec::decode_canonical_body,
            frame::{FRAME_HEADER_LEN, FrameHeader},
            message::MessageType,
            room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
        };
        // Stream 0 is S11a authority/authentication, not the sync loop.
        if write.stream == 0 {
            return;
        }
        let direction = (write.link, write.stream, write.writer == reader_id);
        assert!(self.partial.len() < 8 || self.partial.contains_key(&direction));
        let buffer = self.partial.entry(direction).or_default();
        assert!(
            buffer.len() + write.bytes.len() <= 1024 * 1024,
            "bounded wire trace"
        );
        buffer.extend_from_slice(write.bytes);
        loop {
            if buffer.len() < FRAME_HEADER_LEN {
                break;
            }
            let header = FrameHeader::decode(&buffer[..FRAME_HEADER_LEN]).unwrap();
            let end = FRAME_HEADER_LEN + header.body_len() as usize;
            if buffer.len() < end {
                break;
            }
            if header.message_type() == MessageType::RoomScoped {
                let frame: RoomScopedFrame =
                    decode_canonical_body(&buffer[FRAME_HEADER_LEN..end]).unwrap();
                match frame.kind {
                    RoomScopedFrameKind::WantOps { operation_ids } if write.writer == reader_id => {
                        assert!(self.wants.len() < 128, "bounded request budget");
                        self.wants.push(operation_ids.into_inner());
                    }
                    _ => {}
                }
            }
            buffer.drain(..end);
        }
    }
}

/// M3: the actual DAG is admitted at once over the authenticated wire, and the
/// healed session still fetches its missing parent after a transient stalled
/// transport. Parent is never imported by the test after healing.
#[tokio::test(start_paused = true)]
async fn a_healed_authenticated_session_still_fetches_the_missing_cross_device_parent_before_recall()
 {
    crate::scoped_room::test_support::bounded_session(recover_cross_device_parent()).await;
}

async fn recover_cross_device_parent() {
    let dag = make_cross_device_causal_dag().await;
    let CrossDeviceDag {
        d1,
        d2,
        d3: _d3,
        reader,
        room,
        channel,
        parent_original,
        d1_operations,
        d2_future,
    } = dag;
    let parent_id = parent_original.unsigned.operation_id;
    let parent_scope = derive_room_scope_id(&parent_original.unsigned.id_body.scope).unwrap();
    // Only future originals are seeded onto the authenticated wire. The
    // actual foreign-device parent is never inserted by this test.
    let future: Vec<_> = d1_operations.into_iter().chain(d2_future).collect();
    let expected_originals: BTreeSet<_> =
        future.iter().map(|op| op.unsigned.operation_id).collect();
    assert!(!expected_originals.contains(&parent_id));
    let repairs = reader.app.scoped_room_runtime.repairs();
    let trace = Arc::new(Mutex::new(CatchupWireTrace::default()));
    let trace_tap = Arc::clone(&trace);
    let reader_id = reader.endpoint_id();
    let tap: MemoryWriteTap =
        Arc::new(move |write| trace_tap.lock().unwrap().note(write, reader_id));
    let network = MemoryNetwork::new().with_write_tap(tap);
    let (reader_link, sender_link) =
        device_link_pair(&network, reader.endpoint_id(), d1.endpoint_id()).await;
    let now = test_now_ms();
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(
            &reader.app,
            Arc::clone(&reader_link),
            room,
            &reader.device,
            now
        ),
        scoped_session_accept(&d1.app, Arc::clone(&sender_link), &d1.device, now),
    );
    let initiated = initiated.expect("real reader handshake");
    let accepted = accepted.expect("real sender handshake");
    assert_eq!(accepted.peer_account_id, reader.account_id());
    let reader_session = sync::spawn_scoped_sync(
        Arc::clone(&reader.app),
        Arc::clone(&reader_link),
        initiated,
        Arc::clone(&reader.device),
    );
    let (mut send, recv) = sync::establish_sync_stream(&sender_link, &accepted)
        .await
        .unwrap();
    for frame in sync::ops_push_frames(d1.app.store(), future).unwrap() {
        let bytes = hub_core::codec::encode_canonical_body(&frame).unwrap();
        hub_net::write_frame_generic(
            &mut send,
            hub_core::message::MessageType::RoomScoped,
            &bytes,
            Duration::from_secs(10),
        )
        .await
        .unwrap();
    }
    let gate = Arc::new(CatchupReadGate::default());
    let blocked_recv: hub_net::ScopedRecvStream = Box::pin(CatchupFrozenRecv {
        inner: recv,
        gate: Arc::clone(&gate),
    });
    let sender_session = sync::spawn_from_established_stream(
        Arc::clone(&d1.app),
        Arc::clone(&sender_link),
        room,
        reader.account_id(),
        (reader.device_id(), reader.device.generation()),
        send,
        blocked_recv,
        Arc::clone(&d1.device),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let retained = reader
                .app
                .scoped_room_runtime
                .peek_pending(room)
                .iter()
                .any(|entry| expected_originals.contains(&entry.operation.unsigned.operation_id));
            let shown = [
                "d1 first",
                "d1 second",
                "d2 depends on d1",
                "d1 depends on d2",
            ]
            .iter()
            .all(|text| shows_text(&reader, room, channel, text));
            if !retained && shown {
                break;
            }
            assert!(!reader_session.is_finished() && !sender_session.is_finished());
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect(
        "production receiver admits every verified future original from the authenticated wire without its causal parent",
    );
    assert!(
        reader
            .app
            .scoped_room_runtime
            .peek_pending(room)
            .iter()
            .all(|entry| !expected_originals.contains(&entry.operation.unsigned.operation_id)),
        "no future original waits on the causal parent"
    );
    assert!(!shows_text(&reader, room, channel, "d3 withheld parent"));
    // M3 leaves no pending operation naming the parent, so the stalled
    // transport has nothing to exhaust: the parent is still absent here, and
    // the healed session's ordinary catch-up must fetch it.
    assert!(
        reader
            .app
            .store()
            .room_scoped_durable_operation(parent_scope, parent_id)
            .unwrap()
            .is_none()
    );
    println!(
        "before_heal requests={} given_up={}",
        repairs.stats(room).requests,
        repairs.stats(room).given_up
    );
    sender_link.close(0, b"controlled transient sync read failure");
    gate.release();
    let _ = reader_session.stop().await;
    let _ = sender_session.stop().await;
    let heal_at = tokio::time::Instant::now();
    // A fresh authenticated sibling is still the SAME account remembered
    // by cooling. Both new ends run the ordinary unmodified sync loop.
    let sessions = hand_session(&network, &reader, &d2, room).await;
    let recovered = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if shows_text(&reader, room, channel, "d3 withheld parent")
                && shows_text(&reader, room, channel, "d2 depends on d1")
                && shows_text(&reader, room, channel, "d1 depends on d2")
            {
                break;
            }
            assert!(
                sessions.iter().all(|session| !session.is_finished()),
                "fresh healthy sync session ended"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    let recovered_in = heal_at.elapsed();
    for session in sessions {
        let _ = session.stop().await;
    }
    assert!(
        recovered.is_ok(),
        "healthy fresh same-account session did not acquire the actual parent/prefix before the old 300s recall: {:?}; wire_wants={:?}",
        recovered_in,
        trace.lock().unwrap().wants
    );
    assert!(
        trace.lock().unwrap().wants.len() <= 64,
        "bounded total request budget across failure and healing"
    );
    assert!(
        reader
            .app
            .store()
            .room_scoped_durable_operation(parent_scope, parent_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        readable_texts(&reader, room, channel),
        [
            "d2 before the gap",
            "d3 withheld parent",
            "d1 first",
            "d1 second",
            "d2 depends on d1",
            "d1 depends on d2",
        ],
        "the healed view orders the fetched parent before the content admitted without it"
    );
    assert_eq!(
        index::index_rows(reader.app.store()).unwrap(),
        index::rebuild(&reader.app, room).unwrap()
    );
}

/// A member account's device `d` pairs with the account's device `a`, is
/// sealed the channel's keys by it and sends a message, all as
/// [`a_new_devices_message_relayed_by_a_third_member_is_admitted_after_the_authority_refresh`]
/// does, and `a` admits the message. Returns the owner's Space, its channel
/// and the account's membership incarnation.
fn member_account_with_a_writing_sibling(
    owner: &Device,
    a: &Device,
    d: &Device,
    base: u64,
) -> (RoomId, RoomChannelId, RoomOperationId) {
    let (room_id, channel_id, _) = room_with_members(owner, &[a], base);
    pair(a, d);
    register(d, owner, room_id);
    import_room(a, d, room_id, channel_id);
    a.app
        .scoped_rooms()
        .sweep_channels(
            &a.device,
            room_id,
            &own_devices(a.account_id()),
            base + 1_000,
        )
        .expect("seal the channel's keys to the sibling");
    import_room(a, d, room_id, channel_id);
    send(
        d,
        room_id,
        channel_id,
        "before the revocation",
        base + 2_000,
    );
    import_room(d, a, room_id, channel_id);
    let incarnation = space_state(a, room_id)
        .membership(a.account_id())
        .expect("the account is a member");
    (room_id, channel_id, incarnation)
}

/// ADR 0062, the S3-1 scenario end to end: a member account removes a device
/// that goes on writing under its older manifest. Its message written before
/// the removal shows everywhere, on the owner arriving only now included;
/// the one it signs after the removal is refused by its own sibling and by
/// the owner alike, with no Space record of the removal anywhere.
#[tokio::test(start_paused = true)]
async fn a_removed_devices_later_message_is_refused_while_its_earlier_one_arriving_late_shows() {
    let seed = fresh_seed();
    let owner = Device::create("devloss-late-owner").await;
    let a = Device::import("devloss-late-a", &seed).await;
    let d = Device::import("devloss-late-d", &seed).await;
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = member_account_with_a_writing_sibling(&owner, &a, &d, base);

    revoke(&a, &d);
    send(
        &d,
        room_id,
        channel_id,
        "after the revocation",
        test_now_ms() + 1_000,
    );
    let removed = admission::ScopedAdmissionRejectReason::SignedAfterDeviceRemoval {
        account_id: a.account_id(),
        device_id: d.device_id(),
        device_generation: d.device.generation(),
    };
    assert_eq!(
        import_room_refusals(&d, &a, room_id, channel_id),
        vec![removed.clone()]
    );
    assert!(shows_text(&a, room_id, channel_id, "before the revocation"));
    assert!(!shows_text(&a, room_id, channel_id, "after the revocation"));

    register(&owner, &a, room_id);
    assert_eq!(
        import_room_refusals(&d, &owner, room_id, channel_id),
        vec![removed]
    );
    assert!(shows_text(
        &owner,
        room_id,
        channel_id,
        "before the revocation"
    ));
    assert!(!shows_text(
        &owner,
        room_id,
        channel_id,
        "after the revocation"
    ));
}

/// ADR 0062 (review B2 of the former device loss): the Space owner's account
/// revokes its second device, whose rename dated before the removal is its
/// past; the first device renames the Space more than the pending buffer
/// holds times on top. A member that learned the revocation pulls all of it,
/// oldest first, in pages: nothing waits and nothing is dropped.
#[tokio::test(start_paused = true)]
async fn a_cold_pull_admits_what_others_built_on_a_revoked_devices_operation() {
    const RENAMES: u64 = 300;
    const PAGE: usize = 100;
    let seed = fresh_seed();
    let first = Device::import("s37g-cold-first", &seed).await;
    let second = Device::import("s37g-cold-second", &seed).await;
    let member = Device::create("s37g-cold-member").await;
    pair(&first, &second);
    let base = test_now_ms() - 600_000;
    let (room_id, _channel_id, _) = room_with_members(&first, &[&member], base);
    let space = authoring::space_scope(room_id);
    register(&second, &member, room_id);
    import_scope(&first, &second, room_id, space);

    revoke(&first, &second);
    let revoked_rename = second
        .app
        .scoped_rooms()
        .rename_space(&second.device, room_id, "Revoked", base + 1_000)
        .expect("the revoked device renames the Space");
    import_scope(&second, &first, room_id, space);
    let rooms = first.app.scoped_rooms();
    for index in 0..RENAMES {
        rooms
            .rename_space(
                &first.device,
                room_id,
                &format!("Renamed {index}"),
                base + 2_000 + index,
            )
            .expect("rename the Space");
    }

    register(&member, &first, room_id);
    let held = space_state(&member, room_id);
    let mut pulled: Vec<SignedRoomScopedOperation> =
        authoring::fetch_scope_operations(first.app.store(), space)
            .expect("read the Space scope")
            .into_iter()
            .filter(|operation| !held.is_admitted(operation.unsigned.operation_id))
            .collect();
    pulled.sort_by_key(|operation| operation.unsigned.id_body.created_at_ms);
    assert!(pulled.len() > 256, "{} operations", pulled.len());
    for page in pulled.chunks(PAGE) {
        import_operations(&first, &member, room_id, page.to_vec());
    }
    let state = space_state(&member, room_id);
    assert!(state.is_effective(revoked_rename));
    assert!(
        pulled
            .iter()
            .all(|operation| state.is_admitted(operation.unsigned.operation_id))
    );
}

/// Marks `device` caught up on `room_id`'s Space and every channel it knows, and its session
/// opening complete, as equal digests and a whole opening with a peer of another account do.
fn mark_caught_up(device: &Device, room_id: RoomId) {
    let mut scopes = vec![authoring::space_scope(room_id)];
    for (channel_id, _) in space_state(device, room_id).channels() {
        scopes.push(authoring::channel_scope(room_id, channel_id));
    }
    for scope in scopes {
        let topic = derive_room_scope_id(&scope).expect("derive the topic");
        device
            .app
            .scoped_room_runtime
            .note_digest_exchange(room_id, topic, true);
    }
    device.app.scoped_room_runtime.note_room_opened(room_id);
}

/// ADR 0062 R1/R2/R3, C1, amended by GOV-03: a removed device's rename signed after the removal,
/// which an unaware sibling built on, is stored with its builder -- nothing is stranded, and a
/// device catching up later stores the same, with or without the builder --, while the fixes
/// alone decide its effect: the remover never held it, so its fix names no top for
/// it and the rename has no effect; the unaware sibling's later fix keeps nothing new.
#[tokio::test(start_paused = true)]
async fn a_record_built_on_a_removed_devices_record_is_stored_and_kept_only_by_the_fixes() {
    let seed = fresh_seed();
    let first = Device::import("devloss-built-first", &seed).await;
    let second = Device::import("devloss-built-second", &seed).await;
    let third = Device::import("devloss-built-third", &seed).await;
    let member = Device::create("devloss-built-member").await;
    pair(&first, &second);
    pair(&first, &third);
    pair(&second, &third);
    let base = test_now_ms() - 60_000;
    let (room_id, _, _) = room_with_members(&first, &[&member], base);
    let space = authoring::space_scope(room_id);
    import_scope(&first, &second, room_id, space);
    import_scope(&first, &third, room_id, space);

    // `first` removes `second`; `third` has not learned of it yet.
    revoke(&first, &second);
    let after = test_now_ms() + 1_000;
    let revoked_rename = second
        .app
        .scoped_rooms()
        .rename_space(&second.device, room_id, "Revoked", after)
        .expect("the revoked device renames the Space");
    import_scope(&second, &third, room_id, space);
    let rename = third
        .app
        .scoped_rooms()
        .rename_space(&third.device, room_id, "Renamed", after + 1_000)
        .expect("rename the Space on top");
    let operations =
        authoring::fetch_scope_operations(third.app.store(), space).expect("read the Space scope");
    let find = |operation_id: RoomOperationId| {
        operations
            .iter()
            .find(|operation| operation.unsigned.operation_id == operation_id)
            .cloned()
            .expect("the operation is held")
    };
    let (revoked, genuine) = (find(revoked_rename), find(rename));

    register(&member, &first, room_id);
    let rooms = member.app.scoped_rooms();
    let report = rooms
        .admit_batch(room_id, vec![revoked.clone(), genuine.clone()], Vec::new())
        .expect("admit the rename and its builder");
    assert!(report.admitted.contains(&revoked_rename), "{report:?}");
    assert!(report.admitted.contains(&rename), "{report:?}");
    // Alone, with nothing built on it, the same rename is stored too: its date refuses no
    // governance record (R1 amended).
    let alone = Device::create("devloss-built-alone").await;
    register(&alone, &first, room_id);
    import_scope(&first, &alone, room_id, space);
    let report = alone
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![revoked.clone()], Vec::new())
        .expect("admit the rename alone");
    assert!(report.admitted.contains(&revoked_rename), "{report:?}");

    // The remover never held the rename: its fix names no top for it, so it has no effect.
    mark_caught_up(&first, room_id);
    let fixes = first
        .app
        .scoped_rooms()
        .complete_device_past_fixes(&first.device, room_id, test_now_ms())
        .expect("fix the removed device's past");
    assert_eq!(fixes, 1);
    import_scope(&first, &member, room_id, space);
    let report = rooms
        .admit_batch(room_id, vec![revoked.clone(), genuine.clone()], Vec::new())
        .expect("admit them again");
    let _ = report;
    assert!(!space_state(&member, room_id).is_effective(revoked_rename));
    // The fix is the memo: no second fix by the same device, across restarts too (C1).
    assert_eq!(
        first
            .app
            .scoped_rooms()
            .complete_device_past_fixes(&first.device, room_id, test_now_ms())
            .expect("fix again"),
        0
    );

    // N2: the sibling that built on it learns of the removal and fixes too. Its fix names only
    // records signed before the removal and rests on none signed after it, so the rename keeps
    // no effect anywhere, the sibling included.
    merge_governance(&third, &first);
    register(&third, &member, room_id);
    import_scope(&first, &third, room_id, space);
    mark_caught_up(&third, room_id);
    assert_eq!(
        third
            .app
            .scoped_rooms()
            .complete_device_past_fixes(&third.device, room_id, test_now_ms())
            .expect("the sibling fixes too"),
        1
    );
    let operations =
        authoring::fetch_scope_operations(third.app.store(), space).expect("read the Space scope");
    import_operations_report(&third, &member, room_id, operations);
    let state = space_state(&member, room_id);
    assert!(state.is_admitted(revoked_rename));
    assert!(!state.is_effective(revoked_rename));
    assert!(!space_state(&third, room_id).is_effective(revoked_rename));
}

/// Opus M3: the check for a channel whose authority scope is missing asks
/// one point access per channel, never the channel's full reader set.
#[tokio::test]
async fn the_missing_channel_scope_check_builds_no_reader_set() {
    let device = Device::create("m3-device-past").await;
    let (room_id, _, _) = room_with_members(&device, &[], test_now_ms() - 60_000);
    let state = space_state(&device, room_id);
    let shaped = state.with_member_roster_for_test((1..=5_000_u32).map(|n| {
        let mut id = [0x9e; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        AccountId::from_bytes(id)
    }));
    GovernanceState::take_channel_reader_calls_for_test();
    assert!(super::device_past::missing_channel_scope(
        &shaped,
        room_id,
        device.account_id(),
        &[],
    ));
    assert_eq!(
        GovernanceState::take_channel_reader_calls_for_test(),
        0,
        "the missing-scope check built the channel's reader set"
    );
}

/// Opus M1: one removed device's several fix chunks commit as one batch; a
/// failure after the first chunk leaves no fix behind, so the memo cannot
/// hide the rest.
#[tokio::test(start_paused = true)]
async fn device_past_fix_chunks_commit_together_or_not_at_all() {
    let seed = fresh_seed();
    let first = Device::import("devpast-chunks-first", &seed).await;
    let second = Device::import("devpast-chunks-second", &seed).await;
    pair(&first, &second);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = room_with_members(&first, &[], base);
    let space = authoring::space_scope(room_id);
    import_scope(&first, &second, room_id, space);
    send(&first, room_id, channel_id, "first", base + 900);
    import_room(&first, &second, room_id, channel_id);
    send(&second, room_id, channel_id, "kept", base + 1_010);
    second
        .app
        .scoped_rooms()
        .rename_space(&second.device, room_id, "Renamed", base + 1_020)
        .expect("the second device renames the Space");
    import_scope(&second, &first, room_id, space);
    let membership = space_state(&second, room_id)
        .channel_lane_basis(channel_id, second.account_id())
        .expect("the account reads the channel");
    import_scope(
        &second,
        &first,
        room_id,
        authoring::writer_scope(room_id, channel_id, second.account_id(), membership),
    );
    revoke(&first, &second);
    mark_caught_up(&first, room_id);

    super::device_past::DEVICE_PAST_TOPS_LIMIT.with(|limit| limit.set(Some(1)));
    super::channel_settings::DEVICE_PAST_SIGN_FAIL_AT.with(|at| at.set(Some(1)));
    assert!(
        first
            .app
            .scoped_rooms()
            .complete_device_past_fixes(&first.device, room_id, test_now_ms())
            .is_err(),
        "the second chunk's signature fails"
    );
    let fixes = |first: &Device| {
        authoring::fetch_scope_operations(first.app.store(), space)
            .expect("read the Space scope")
            .into_iter()
            .filter(|operation| {
                matches!(
                    decode_room_scoped_control_action(operation),
                    Ok(DecodedRoomScopedControlAction::DevicePastFixed(_))
                )
            })
            .count()
    };
    assert_eq!(fixes(&first), 0, "the first chunk must not stand alone");

    super::channel_settings::DEVICE_PAST_SIGN_FAIL_AT.with(|at| at.set(None));
    assert_eq!(
        first
            .app
            .scoped_rooms()
            .complete_device_past_fixes(&first.device, room_id, test_now_ms())
            .expect("both chunks commit"),
        2
    );
    assert_eq!(fixes(&first), 2);
    super::device_past::DEVICE_PAST_TOPS_LIMIT.with(|limit| limit.set(None));
}

/// ADR 0063 OWN-1: a title record without its author account's valid root
/// signature is refused at admission, both an offer and an unsigned close,
/// even though the device signature itself verifies.
#[tokio::test(start_paused = true)]
async fn an_unsigned_title_record_is_refused_at_admission() {
    use hub_core::{
        bounded::BoundedBytes,
        codec::encode_canonical_body,
        room_scoped_control::{DecodedRoomScopedControlAction, RoomScopedControlAction},
        room_scoped_governance::decode_governance_record,
        room_scoped_operation::{RoomScopedOperationUnsigned, derive_room_scoped_operation_id},
        wire::{Ed25519Signature, WireVersion},
    };

    let seed = fresh_seed();
    let owner = Device::import("title-unsigned-owner", &seed).await;
    let member = Device::create("title-unsigned-member").await;
    let base = test_now_ms() - 60_000;
    let (room_id, _, _) = room_with_members(&owner, &[&member], base);
    let space = authoring::space_scope(room_id);
    let offer_id = owner
        .app
        .scoped_rooms()
        .offer_ownership(
            &owner.device,
            owner.root().root(),
            room_id,
            member.account_id(),
            test_now_ms(),
        )
        .expect("the owner offers");
    let offer = authoring::find_scope_operation(owner.app.store(), space, offer_id)
        .expect("read the Space scope")
        .expect("the offer");

    let unsigned = |operation: &SignedRoomScopedOperation,
                    change: &dyn Fn(&mut DecodedRoomScopedControlAction)| {
        let mut record = decode_governance_record(operation).expect("decode the record");
        let mut action = record.decode_action().expect("decode the action");
        change(&mut action);
        record.action = match action {
            DecodedRoomScopedControlAction::OwnershipOffered(offered) => {
                RoomScopedControlAction::ownership_offered(&offered).expect("encode the offer")
            }
            DecodedRoomScopedControlAction::OwnershipAccepted(accepted) => {
                RoomScopedControlAction::ownership_accepted(&accepted)
                    .expect("encode the acceptance")
            }
            DecodedRoomScopedControlAction::OwnershipOfferClosed(closed) => {
                RoomScopedControlAction::ownership_offer_closed(&closed).expect("encode the close")
            }
            other => panic!("not a title record: {other:?}"),
        };
        let mut id_body = operation.unsigned.id_body.clone();
        id_body.operation_body =
            BoundedBytes::new(encode_canonical_body(&record).expect("encode the record"))
                .expect("bound the record");
        let operation_id = derive_room_scoped_operation_id(&id_body).expect("derive the id");
        owner
            .device
            .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id,
                id_body,
            })
            .expect("sign the record")
    };
    let forged_offer = unsigned(&offer, &|action| {
        let DecodedRoomScopedControlAction::OwnershipOffered(offered) = action else {
            panic!("an offer");
        };
        offered.account_signature = Ed25519Signature::from_bytes([0; 64]);
    });
    let report = import_operations_report(&owner, &member, room_id, vec![forged_offer]);
    assert!(
        report.rejected.iter().any(|rejection| matches!(
            rejection.reason,
            admission::ScopedAdmissionRejectReason::Signature(
                hub_room::ScopedSupportSignatureError::InvalidTitleRecordSignature
            )
        )),
        "{report:?}"
    );

    let close_id = owner
        .app
        .scoped_rooms()
        .close_ownership_offer(
            &owner.device,
            owner.root().root(),
            room_id,
            offer_id,
            test_now_ms(),
        )
        .expect("the owner closes");
    let close = authoring::find_scope_operation(owner.app.store(), space, close_id)
        .expect("read the Space scope")
        .expect("the close");
    let unsigned_close = unsigned(&close, &|action| {
        let DecodedRoomScopedControlAction::OwnershipOfferClosed(closed) = action else {
            panic!("a close");
        };
        closed.account_signature = Ed25519Signature::from_bytes([0; 64]);
    });
    let report = import_operations_report(&owner, &member, room_id, vec![unsigned_close]);
    assert!(
        report.rejected.iter().any(|rejection| matches!(
            rejection.reason,
            admission::ScopedAdmissionRejectReason::Signature(
                hub_room::ScopedSupportSignatureError::InvalidTitleRecordSignature
            )
        )),
        "{report:?}"
    );
    assert!(!space_state(&member, room_id).is_admitted(close_id));
}

/// OWN-5: a fork of a removed device's chain below its root-signed title
/// record leaves the title record alone: the real chain and the offer are
/// admitted in one batch or in an earlier batch than the offer, and the fork,
/// stored like any governance record of the device (GOV-03), takes nothing
/// from the offer.
#[tokio::test(start_paused = true)]
async fn a_fork_below_a_title_record_of_a_removed_device_leaves_the_title_alone() {
    use hub_core::room_scoped_operation::{
        RoomScopedOperationUnsigned, derive_room_scoped_operation_id,
    };
    use hub_core::wire::WireVersion;

    let seed = fresh_seed();
    let first = Device::import("title-chain-first", &seed).await;
    let second = Device::import("title-chain-second", &seed).await;
    let member = Device::create("title-chain-member").await;
    pair(&first, &second);
    let base = test_now_ms() - 60_000;
    let (room_id, _, _) = room_with_members(&first, &[&member], base);
    let space = authoring::space_scope(room_id);
    register(&second, &member, room_id);
    import_scope(&first, &second, room_id, space);
    let mut last = None;
    for step in 1..=3 {
        last = Some(
            second
                .app
                .scoped_rooms()
                .rename_space(
                    &second.device,
                    room_id,
                    &format!("Chain {step}"),
                    base + 1_000 + step,
                )
                .expect("the device writes its chain"),
        );
    }
    let offer = second
        .app
        .scoped_rooms()
        .offer_ownership(
            &second.device,
            second.root().root(),
            room_id,
            member.account_id(),
            base + 2_000,
        )
        .expect("the removed device offers");
    import_scope(&second, &first, room_id, space);
    revoke(&first, &second);
    let after_removal = test_now_ms() + 60_000;

    let real_three =
        authoring::find_scope_operation(first.app.store(), space, last.expect("three records"))
            .expect("read the Space scope")
            .expect("the real seq three");
    let mut fork_body = real_three.unsigned.id_body.clone();
    fork_body.created_at_ms = after_removal;
    let fork_id = derive_room_scoped_operation_id(&fork_body).expect("derive the fork id");
    let fork = second
        .device
        .sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: fork_id,
            id_body: fork_body,
        })
        .expect("the patched device signs the fork");

    let real =
        authoring::fetch_scope_operations(first.app.store(), space).expect("read the real chain");
    let peer = Device::create("title-chain-peer").await;
    register(&peer, &first, room_id);
    register(&peer, &member, room_id);
    let report = import_operations_report(&first, &peer, room_id, real.clone());
    assert!(
        report.rejected.is_empty() && report.admitted.contains(&offer),
        "{report:?}"
    );
    assert!(space_state(&peer, room_id).is_effective(offer));
    let report = import_operations_report(&second, &peer, room_id, vec![fork]);
    assert!(
        !report
            .rejected
            .iter()
            .any(|rejection| rejection.operation_id == fork_id),
        "{report:?}"
    );
    assert!(space_state(&peer, room_id).is_effective(offer));

    let later = Device::create("title-chain-later").await;
    register(&later, &first, room_id);
    register(&later, &member, room_id);
    let (before, after): (Vec<_>, Vec<_>) = real
        .into_iter()
        .partition(|operation| operation.unsigned.operation_id != offer);
    let report = import_operations_report(&first, &later, room_id, before);
    assert!(report.rejected.is_empty(), "{report:?}");
    let report = import_operations_report(&first, &later, room_id, after);
    assert!(
        report.rejected.is_empty() && report.admitted.contains(&offer),
        "{report:?}"
    );
    assert!(space_state(&later, room_id).is_effective(offer));
}

/// F6: an honest double accept from two heir devices: both siblings take
/// effect, and the old owner's channel content from before them stands
/// without any record of its own (ADR 0066: a loss states nothing).
#[tokio::test(start_paused = true)]
async fn f6_a_double_acceptance_leaves_the_old_owners_earlier_content_standing() {
    let owner = Device::create("f6-owner").await;
    let heir_seed = fresh_seed();
    let heir_a = Device::import("f6-heir-a", &heir_seed).await;
    let heir_b = Device::import("f6-heir-b", &heir_seed).await;
    pair(&heir_a, &heir_b);
    let base = test_now_ms() - 60_000;
    let (room_id, general, _) = room_with_members(&owner, &[&heir_a], base);
    let quiet = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "quiet", base + 100)
        .expect("create the second channel");
    register(&heir_b, &owner, room_id);
    import_room(&owner, &heir_b, room_id, general);

    let general_before = owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, general, "before", base + 200)
        .expect("the old owner writes general")
        .operation_id;
    let quiet_before = owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, quiet, "before", base + 210)
        .expect("the old owner writes quiet")
        .operation_id;

    let offer = owner
        .app
        .scoped_rooms()
        .offer_ownership(
            &owner.device,
            owner.root().root(),
            room_id,
            heir_a.account_id(),
            base + 300,
        )
        .expect("the owner offers the Space");
    let space = authoring::space_scope(room_id);
    import_scope(&owner, &heir_a, room_id, space);
    import_scope(&owner, &heir_b, room_id, space);

    // Neither device saw the other's acceptance: two siblings of one link.
    let a = heir_a
        .app
        .scoped_rooms()
        .accept_ownership(
            &heir_a.device,
            heir_a.root().root(),
            room_id,
            offer,
            base + 400,
        )
        .expect("the first heir device accepts");
    let b = heir_b
        .app
        .scoped_rooms()
        .accept_ownership(
            &heir_b.device,
            heir_b.root().root(),
            room_id,
            offer,
            base + 410,
        )
        .expect("the second heir device accepts");

    import_scope(&heir_a, &owner, room_id, space);
    assert!(space_state(&owner, room_id).is_effective(a));
    import_scope(&heir_b, &owner, room_id, space);
    let state = space_state(&owner, room_id);
    assert!(state.is_effective(a) && state.is_effective(b));
    assert_eq!(state.owner_account_id(), Some(heir_a.account_id()));
    for before in [general_before, quiet_before] {
        assert_eq!(
            index::stored_standing(owner.app.store(), before).expect("read the content index"),
            Some(index::ContentStanding::Effective),
            "the old owner's earlier content stands: {before:?}"
        );
    }
}

/// GOV-03: a removed device's chain signed after its removal, and the title
/// record on it, are stored in any batch order: the chain first, then the
/// title record with the rest of its signer chain.
#[tokio::test(start_paused = true)]
async fn a_removed_devices_later_chain_and_its_title_record_are_stored_in_any_order() {
    let seed = fresh_seed();
    let first = Device::import("title-forget-first", &seed).await;
    let second = Device::import("title-forget-second", &seed).await;
    let member = Device::create("title-forget-member").await;
    pair(&first, &second);
    let base = test_now_ms() - 60_000;
    let (room_id, _, _) = room_with_members(&first, &[&member], base);
    let space = authoring::space_scope(room_id);
    register(&second, &member, room_id);
    import_scope(&first, &second, room_id, space);
    revoke(&first, &second);

    let after = test_now_ms() + 10_000;
    let mut chain = Vec::new();
    for step in 1..=3 {
        chain.push(
            second
                .app
                .scoped_rooms()
                .rename_space(
                    &second.device,
                    room_id,
                    &format!("Removed {step}"),
                    after + step,
                )
                .expect("the removed device writes its chain"),
        );
    }
    let offer = second
        .app
        .scoped_rooms()
        .offer_ownership(
            &second.device,
            second.root().root(),
            room_id,
            member.account_id(),
            after + 10,
        )
        .expect("the removed device offers");
    let operations =
        authoring::fetch_scope_operations(second.app.store(), space).expect("read the chain");
    let all = operations.clone();
    let refused: Vec<_> = operations
        .iter()
        .filter(|operation| chain.contains(&operation.unsigned.operation_id))
        .cloned()
        .collect();
    let peer = Device::create("title-forget-peer").await;
    register(&peer, &first, room_id);
    register(&peer, &member, room_id);
    let own: Vec<_> = all
        .iter()
        .filter(|operation| operation.unsigned.id_body.author_device_id == second.device_id())
        .cloned()
        .collect();
    let base: Vec<_> = all
        .into_iter()
        .filter(|operation| operation.unsigned.id_body.author_device_id != second.device_id())
        .collect();
    let report = import_operations_report(&second, &peer, room_id, base);
    assert!(
        report.rejected.is_empty() && report.pending.is_empty(),
        "{report:?}"
    );
    let report = import_operations_report(&second, &peer, room_id, refused);
    assert!(
        report.rejected.is_empty() && chain.iter().all(|id| report.admitted.contains(id)),
        "{report:?}"
    );
    // Store the title record with its own signer chain.
    let report = import_operations_report(&second, &peer, room_id, own);
    assert!(
        report.rejected.is_empty() && report.admitted.contains(&offer),
        "{report:?}"
    );
    assert!(space_state(&peer, room_id).is_effective(offer));
}

/// ADR 0063 sweep rule: the owner's device closes its own open offer when
/// the heir is kicked, so the offer does not linger on an account that can no
/// longer accept it.
#[tokio::test(start_paused = true)]
async fn the_sweep_closes_an_offer_to_a_kicked_heir() {
    let seed = fresh_seed();
    let owner = Device::import("sweep-close-owner", &seed).await;
    let member = Device::create("sweep-close-member").await;
    let base = test_now_ms() - 60_000;
    let (room_id, _, _) = room_with_members(&owner, &[&member], base);
    let offer_id = owner
        .app
        .scoped_rooms()
        .offer_ownership(
            &owner.device,
            owner.root().root(),
            room_id,
            member.account_id(),
            test_now_ms(),
        )
        .expect("the owner offers");
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, member.account_id(), test_now_ms())
        .expect("the owner kicks the heir");
    assert_eq!(
        space_state(&owner, room_id)
            .ownership_offers()
            .first()
            .map(|offer| offer.operation_id),
        Some(offer_id)
    );
    let target = SweepTarget {
        channels: SweptChannels::Only(BTreeSet::new()),
        losses: Some(BTreeSet::new()),
        accounts: Some(BTreeSet::new()),
        seal_others: false,
    };
    // No root session is open: the close cannot be signed, but the sweep
    // still runs and leaves the offer for the owner's next action.
    owner
        .app
        .scoped_rooms()
        .sweep_channels(&owner.device, room_id, &target, test_now_ms())
        .expect("a sweep without a root session still runs");
    assert_eq!(
        space_state(&owner, room_id)
            .ownership_offers()
            .first()
            .map(|offer| offer.operation_id),
        Some(offer_id)
    );
    owner.app.replace_app_password_open_root(Some(owner.root()));
    owner
        .app
        .scoped_rooms()
        .sweep_channels(&owner.device, room_id, &target, test_now_ms())
        .expect("the sweep closes the offer");
    assert!(space_state(&owner, room_id).ownership_offers().is_empty());
}

/// ADR 0062 N2: a removed device's ownership transfer signed after its removal, which an
/// unaware sibling admitted before it learned of the removal, has no effect anywhere once that
/// sibling learns and fixes: the fix names only records signed before the removal and rests on
/// none signed after it. Every member stores the transfer (GOV-03: governance is never refused
/// by its date) and gives it no effect.
#[tokio::test(start_paused = true)]
async fn a_post_removal_transfer_an_unaware_sibling_held_has_no_effect_anywhere() {
    let seed = fresh_seed();
    let first = Device::import("devloss-n2-first", &seed).await;
    let second = Device::import("devloss-n2-second", &seed).await;
    let third = Device::import("devloss-n2-third", &seed).await;
    let member = Device::create("devloss-n2-member").await;
    pair(&first, &second);
    pair(&first, &third);
    pair(&second, &third);
    let base = test_now_ms() - 60_000;
    let (room_id, _, _) = room_with_members(&first, &[&member], base);
    let space = authoring::space_scope(room_id);
    register(&second, &member, room_id);
    register(&third, &member, room_id);
    import_scope(&first, &second, room_id, space);
    import_scope(&first, &third, room_id, space);

    revoke(&first, &second);
    // An owner-only record that no title record vouches for (ADR 0063 F7).
    let transfer = second
        .app
        .scoped_rooms()
        .appoint_admin(&second.device, room_id, member.account_id(), test_now_ms())
        .expect("the removed device appoints an Admin");
    import_scope(&second, &third, room_id, space);
    assert!(space_state(&third, room_id).is_admitted(transfer));
    merge_governance(&third, &first);
    mark_caught_up(&third, room_id);
    assert_eq!(
        third
            .app
            .scoped_rooms()
            .complete_device_past_fixes(&third.device, room_id, test_now_ms())
            .expect("the sibling fixes"),
        1
    );
    let third_state = space_state(&third, room_id);
    assert!(!third_state.is_effective(transfer));
    assert_eq!(third_state.owner_account_id(), Some(first.account_id()));

    register(&member, &first, room_id);
    let operations =
        authoring::fetch_scope_operations(third.app.store(), space).expect("read the Space scope");
    let report = import_operations_report(&third, &member, room_id, operations);
    assert!(report.admitted.contains(&transfer), "{report:?}");
    let state = space_state(&member, room_id);
    assert!(state.is_admitted(transfer) && !state.is_effective(transfer));
    assert_eq!(state.owner_account_id(), Some(first.account_id()));
}

/// ADR 0062 H5: a removed device's rename signed before the removal, which only an unaware
/// sibling held, arrives at a member in one batch with that sibling's fix, in either order,
/// while the remover's own fix -- concurrent, naming no top for it -- is already there: the
/// sibling's fix is first too, so the rename keeps its effect.
#[tokio::test(start_paused = true)]
async fn a_concurrent_fix_naming_a_record_is_admitted_in_any_batch_order() {
    for reversed in [false, true] {
        let seed = fresh_seed();
        let first = Device::import("devloss-h5-first", &seed).await;
        let second = Device::import("devloss-h5-second", &seed).await;
        let third = Device::import("devloss-h5-third", &seed).await;
        let member = Device::create("devloss-h5-member").await;
        pair(&first, &second);
        pair(&first, &third);
        pair(&second, &third);
        let base = test_now_ms() - 60_000;
        let (room_id, _, _) = room_with_members(&first, &[&member], base);
        let space = authoring::space_scope(room_id);
        import_scope(&first, &second, room_id, space);
        import_scope(&first, &third, room_id, space);
        register(&third, &member, room_id);
        let earlier = second
            .app
            .scoped_rooms()
            .rename_space(&second.device, room_id, "Earlier", base + 1_000)
            .expect("the device renames the Space before its removal");
        import_scope(&second, &third, room_id, space);
        revoke(&first, &second);
        mark_caught_up(&first, room_id);
        assert_eq!(
            first
                .app
                .scoped_rooms()
                .complete_device_past_fixes(&first.device, room_id, test_now_ms())
                .expect("the remover fixes"),
            1
        );
        register(&member, &first, room_id);
        import_scope(&first, &member, room_id, space);
        merge_governance(&third, &first);
        mark_caught_up(&third, room_id);
        assert_eq!(
            third
                .app
                .scoped_rooms()
                .complete_device_past_fixes(&third.device, room_id, test_now_ms())
                .expect("the sibling fixes"),
            1
        );
        let mut batch: Vec<SignedRoomScopedOperation> =
            authoring::fetch_scope_operations(third.app.store(), space)
                .expect("read the Space scope");
        batch.sort_by_key(|operation| operation.unsigned.id_body.created_at_ms);
        if reversed {
            batch.reverse();
        }
        member
            .app
            .scoped_rooms()
            .admit_batch(room_id, batch, Vec::new())
            .expect("admit the batch");
        let state = space_state(&member, room_id);
        assert!(state.is_admitted(earlier), "reversed {reversed}");
        assert!(state.is_effective(earlier), "reversed {reversed}");
    }
}

/// ADR 0062 H4: a device whose clock steps back an hour keeps writing: its Space records and
/// its messages are stamped and admitted, never refused as dated before their parents.
#[tokio::test(start_paused = true)]
async fn a_clock_stepping_back_an_hour_never_wedges_the_own_chain() {
    let owner = Device::create("devloss-h4-owner").await;
    let member = Device::create("devloss-h4-member").await;
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = room_with_members(&owner, &[&member], base);
    let rooms = owner.app.scoped_rooms();
    let ahead = rooms
        .rename_space(&owner.device, room_id, "Ahead", base + 10_000)
        .expect("rename the Space");
    let behind = rooms
        .rename_space(&owner.device, room_id, "Behind", base + 10_000 - 3_600_000)
        .expect("rename the Space with the clock an hour back");
    send(&owner, room_id, channel_id, "ahead", base + 11_000);
    send(
        &owner,
        room_id,
        channel_id,
        "behind",
        base + 11_000 - 3_600_000,
    );
    register(&member, &owner, room_id);
    import_room(&owner, &member, room_id, channel_id);
    let state = space_state(&member, room_id);
    assert!(state.is_effective(ahead));
    assert!(state.is_effective(behind));
    assert!(shows_text(&member, room_id, channel_id, "ahead"));
    assert!(shows_text(&member, room_id, channel_id, "behind"));
}

/// ADR 0062 R3: once the remover fixed the removed device's past, a message the device signs
/// in its writer lane past the fixed top is refused everywhere, whatever date it claims; the
/// message the fix keeps stays.
#[tokio::test(start_paused = true)]
async fn a_removed_devices_backdated_message_past_the_fix_is_refused() {
    let seed = fresh_seed();
    let owner = Device::create("devloss-backdated-owner").await;
    let a = Device::import("devloss-backdated-a", &seed).await;
    let d = Device::import("devloss-backdated-d", &seed).await;
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = member_account_with_a_writing_sibling(&owner, &a, &d, base);
    revoke(&a, &d);
    mark_caught_up(&a, room_id);
    assert_eq!(
        a.app
            .scoped_rooms()
            .complete_device_past_fixes(&a.device, room_id, test_now_ms())
            .expect("fix the removed device's past"),
        1
    );
    // Backdated well before the removal, so the wall clock alone would admit it.
    send(&d, room_id, channel_id, "backdated", base + 2_500);
    let refusals = import_room_refusals(&d, &a, room_id, channel_id);
    assert!(
        refusals.contains(&admission::ScopedAdmissionRejectReason::RefusedAboveCut),
        "{refusals:?}"
    );
    assert!(!shows_text(&a, room_id, channel_id, "backdated"));
    assert!(shows_text(&a, room_id, channel_id, "before the revocation"));

    register(&owner, &a, room_id);
    import_room(&a, &owner, room_id, channel_id);
    let refusals = import_room_refusals(&d, &owner, room_id, channel_id);
    assert!(
        refusals.contains(&admission::ScopedAdmissionRejectReason::RefusedAboveCut),
        "{refusals:?}"
    );
    assert!(!shows_text(&owner, room_id, channel_id, "backdated"));
    assert!(shows_text(
        &owner,
        room_id,
        channel_id,
        "before the revocation"
    ));
}

/// ADR 0062: the revoked device of the Space owner's account invites a new
/// account before its removal's instant, which accepts, and the owner's first
/// device renames the Space on top. A member that learned the revocation
/// pulls all three, cold: the invite is the removed device's past, so it goes
/// on, and the new account joins.
#[tokio::test(start_paused = true)]
async fn a_cold_pull_admits_a_revoked_devices_invite_an_acceptance_rests_on() {
    let seed = fresh_seed();
    let first = Device::import("s37g-invite-first", &seed).await;
    let second = Device::import("s37g-invite-second", &seed).await;
    let member = Device::create("s37g-invite-member").await;
    let joiner = Device::create("s37g-invite-joiner").await;
    pair(&first, &second);
    let base = test_now_ms() - 60_000;
    let (room_id, _, _) = room_with_members(&first, &[&member], base);
    let space = authoring::space_scope(room_id);
    register(&second, &member, room_id);
    import_scope(&first, &second, room_id, space);

    revoke(&first, &second);
    let ticket = second
        .app
        .scoped_rooms()
        .invite(&second.device, room_id, joiner.account_id(), base + 1_000)
        .expect("the revoked device invites a new account");
    register(&joiner, &second, room_id);
    register(&joiner, &member, room_id);
    import_scope(&second, &joiner, room_id, space);
    let joiner_rooms = joiner.app.scoped_rooms();
    let request = joiner_rooms
        .request_join(&joiner.device, &ticket, base + 1_010)
        .expect("build the join request");
    let acceptance = joiner_rooms
        .accept_join(&joiner.device, &ticket, request, base + 1_020)
        .expect("the new account accepts");
    register(&first, &joiner, room_id);
    import_scope(&second, &first, room_id, space);
    import_operations(&joiner, &first, room_id, vec![acceptance.clone()]);
    let rename = first
        .app
        .scoped_rooms()
        .rename_space(&first.device, room_id, "Renamed", base + 2_000)
        .expect("rename the Space on top");

    register(&member, &first, room_id);
    register(&member, &joiner, room_id);
    let held = space_state(&member, room_id);
    let mut pulled: Vec<SignedRoomScopedOperation> =
        authoring::fetch_scope_operations(first.app.store(), space)
            .expect("read the Space scope")
            .into_iter()
            .filter(|operation| !held.is_admitted(operation.unsigned.operation_id))
            .collect();
    pulled.sort_by_key(|operation| operation.unsigned.id_body.created_at_ms);
    assert_eq!(pulled.len(), 3, "the invite, the acceptance and the rename");
    import_operations(&first, &member, room_id, pulled);
    let state = space_state(&member, room_id);
    assert!(state.is_admitted(ticket.invite_operation.unsigned.operation_id));
    assert!(state.is_admitted(acceptance.unsigned.operation_id));
    assert!(state.is_admitted(rename));
    assert!(state.is_member(joiner.account_id()));
}

/// Pulls `topic` whole as `device` from `peer`, a device of another
/// account, as a session would (ADR 0055 plan slice S46g): the pull starts
/// with two windows in flight, and both end, the last complete.
fn pull_topic_whole(device: &Device, peer: &Device, room_id: RoomId, topic: RoomScopeId) {
    let (queue, _frames) = super::sync::WriterQueue::new_for_test();
    let mut probe = super::sync::PullProbe::new(&device.app, room_id, &queue);
    probe.want(topic, RoomScopedTopicPullPart::ALL);
    probe
        .advance(&device.app, room_id, &queue)
        .expect("start the pull");
    assert_eq!(probe.running().get(&topic), Some(&2), "two windows");
    for (sent, complete) in [(1, true), (0, true)] {
        probe.end(
            &device.app,
            room_id,
            peer.account_id(),
            &device.device,
            topic,
            sent,
            complete,
        );
    }
    assert!(probe.running().is_empty(), "the pull ended");
}

/// ADR 0055 plan slice S46g (the S46efg review's B1): a topic pull that
/// ends complete leaves a device caught up only when nothing of the topic
/// waits in its pending buffer. A member account's device, whose sibling it
/// revoked, pulls the Space topic whole from the owner while a third
/// account's acceptance waits there on an authority no session relayed to
/// it yet: it notes no catch-up. Once that authority arrived and the
/// acceptance was admitted, the next complete pull notes it.
#[tokio::test(start_paused = true)]
async fn a_pull_ending_complete_with_operations_pending_notes_no_catch_up() {
    let seed = fresh_seed();
    let owner = Device::create("s46g-b1-owner").await;
    let a = Device::import("s46g-b1-a", &seed).await;
    let d = Device::import("s46g-b1-d", &seed).await;
    let third = Device::create("s46g-b1-third").await;
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = member_account_with_a_writing_sibling(&owner, &a, &d, base);
    revoke(&a, &d);
    // The third account holds every Space member's authority before it
    // joins, so its store admits the Space's history and its acceptance;
    // `a` alone is left without the third account's.
    register(&owner, &third, room_id);
    register(&third, &owner, room_id);
    register(&third, &a, room_id);
    admit(&owner, &third, room_id, base + 3_000);
    import_scope(&owner, &a, room_id, authoring::space_scope(room_id));
    assert!(
        !a.app.scoped_room_runtime.peek_pending(room_id).is_empty(),
        "the third account's acceptance waits on its authority"
    );

    let runtime = &a.app.scoped_room_runtime;
    let space = derive_room_scope_id(&authoring::space_scope(room_id)).expect("the Space topic");
    let channel =
        derive_room_scope_id(&authoring::channel_scope(room_id, channel_id)).expect("the topic");
    runtime.note_digest_exchange(room_id, channel, true);

    pull_topic_whole(&a, &owner, room_id, space);
    assert!(!runtime.caught_up(room_id, space), "no catch-up noted");

    register(&a, &third, room_id);
    import_scope(&owner, &a, room_id, authoring::space_scope(room_id));
    assert!(
        runtime.peek_pending(room_id).is_empty(),
        "the acceptance was admitted"
    );
    pull_topic_whole(&a, &owner, room_id, space);
    assert!(runtime.caught_up(room_id, space), "the catch-up is noted");
}

/// Test round T69: "Invites you sent" counts an invite a sibling device of
/// the account signed once this device holds it, and not before.
#[tokio::test(start_paused = true)]
async fn targeted_invites_include_a_sibling_devices_invite_once_held() {
    let seed = fresh_seed();
    let a = Device::import("t69-sibling-a", &seed).await;
    let b = Device::import("t69-sibling-b", &seed).await;
    let base = test_now_ms() - 60_000;
    let room_id = a
        .app
        .scoped_rooms()
        .create_space(&a.device, "Sent", base)
        .expect("create the Space")
        .room_id;
    pair(&a, &b);
    import_scope(&a, &b, room_id, authoring::space_scope(room_id));
    let target = AccountId::from_bytes([0x5a; 32]);
    let invite = b
        .app
        .scoped_rooms()
        .invite(&b.device, room_id, target, base + 100)
        .expect("the sibling invites")
        .invite_operation
        .unsigned
        .operation_id;
    let listed = |device: &Device| {
        device
            .app
            .scoped_rooms()
            .targeted_invites(room_id, None, base + 1_000)
            .expect("read the sent invites")
            .rows
            .into_iter()
            .find(|row| row.invite_operation_id == invite)
    };
    assert!(listed(&a).is_none(), "not held here yet");
    import_scope(&b, &a, room_id, authoring::space_scope(room_id));
    let row = listed(&a).expect("held now");
    assert_eq!(row.target_account_id, target);
    assert_eq!(row.lifecycle, "available");
    assert_eq!(listed(&b).map(|row| row.lifecycle), Some("available"));
}

/// P-SPACE-SCALE R-SPACE-4, decision D6a: the owner of a deleted Space, who
/// cannot leave it, records its `LEFT` at the next upkeep, which drops it
/// from the owner's directory; a Space deleted before the upkeep ever
/// recorded it gets no `JOINED`.
#[tokio::test(start_paused = true)]
async fn owner_records_left_for_a_deleted_space() {
    let owner = Device::create("ss3-deleted-owner").await;
    let base = test_now_ms();
    let (recorded, _, _) = room_with_members(&owner, &[], base);
    assert_eq!(record_directory(&owner), 1, "the Space is recorded");
    let (unrecorded, _, _) = room_with_members(&owner, &[], base + 1_000);
    let rooms = owner.app.scoped_rooms();
    for room_id in [recorded, unrecorded] {
        rooms
            .archive_space(&owner.device, room_id, base + 2_000)
            .expect("the owner deletes the Space");
    }

    assert_eq!(
        record_directory(&owner),
        1,
        "one LEFT for the recorded Space, no JOINED for the other"
    );
    let directory = rooms.space_directory().expect("read the directory");
    assert!(directory.entries().is_empty());
    let incarnation = space_state(&owner, recorded)
        .membership(owner.account_id())
        .expect("the owner's own state still shows its membership");
    assert!(directory.has_left(recorded, incarnation));
    assert_eq!(record_directory(&owner), 0, "nothing more to record");
    assert!(!lists_space(&owner, recorded) && !lists_space(&owner, unrecorded));
}

/// P-SPACE-SCALE R-SPACE-4, decision D6a: a member's directory keeps a
/// deleted Space, which its list shows deleted, until the member leaves it.
#[tokio::test(start_paused = true)]
async fn member_keeps_a_deleted_space_until_it_leaves() {
    let owner = Device::create("ss3-deleted-space-owner").await;
    let member = Device::create("ss3-deleted-space-member").await;
    let base = test_now_ms();
    let (room_id, _, _) = room_with_members(&owner, &[&member], base);
    assert_eq!(record_directory(&member), 1, "the Space is recorded");
    owner
        .app
        .scoped_rooms()
        .archive_space(&owner.device, room_id, base + 1_000)
        .expect("the owner deletes the Space");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));

    let rooms = member.app.scoped_rooms();
    let incarnation = space_state(&member, room_id)
        .membership(member.account_id())
        .expect("a member");
    assert_eq!(record_directory(&member), 0, "the member records nothing");
    let directory = rooms.space_directory().expect("read the directory");
    assert!(super::space_directory::directory_lists(&directory, room_id));
    let spaces = rooms.list_spaces().expect("list the Spaces");
    let summary = spaces
        .iter()
        .find(|summary| summary.room_id == room_id)
        .expect("the deleted Space is listed");
    assert!(summary.archived, "shown deleted");

    rooms
        .leave_space(&member.device, room_id, base + 2_000)
        .expect("remove the deleted Space by leaving it");
    let directory = rooms.space_directory().expect("read the directory");
    assert!(
        directory.has_left(room_id, incarnation),
        "the leave recorded LEFT"
    );
    assert!(!super::space_directory::directory_lists(
        &directory, room_id
    ));
    assert!(!lists_space(&member, room_id));
}

mod authority_refresh_tests;
mod departure_hint_tests;
mod own_read_through_tests;
mod pending_leave_tests;
mod read_receipts_clock_tests;
mod read_sync_tests;
mod restore_keys_tests;
mod restored_space_tests;

/// The revoked bundle recipient has never authored a Room Original. Its
/// signed account freeze must still cause actual rotation at the sealer.
#[tokio::test(start_paused = true)]
async fn a_revoked_only_reader_bundle_recipient_rotates_without_a_space_device_loss() {
    use std::collections::BTreeMap;
    let seed = fresh_seed();
    let owner = Device::create("kb4-only-reader-owner").await;
    let a = Device::import("kb4-only-reader-a", &seed).await;
    let b = Device::import("kb4-only-reader-b", &seed).await;
    pair(&a, &b);
    let mut others = Vec::new();
    for index in 0..63 {
        others.push(Device::create(&format!("kb4-only-reader-{index}")).await);
    }
    let mut joiners: Vec<&Device> = others.iter().collect();
    joiners.push(&a);
    let base = test_now_ms();
    let (room, channel, _) = room_with_members(&owner, &joiners, base);
    let rooms = owner.app.scoped_rooms();
    let authority = rooms.local_account_authority(room).unwrap();
    let prepared = rooms
        .author_channel_epoch_with_bundles(
            &owner.device,
            &authority,
            &space_state(&owner, room),
            channel,
            &[],
            base + 5000,
            true,
        )
        .unwrap();
    let old_epoch = prepared.epoch_id;
    let mut authorities = BTreeMap::new();
    authorities.insert((room, owner.account_id()), authority);
    rooms
        .commit_operations(
            room,
            prepared.operations,
            Vec::new(),
            &authorities,
            Vec::new(),
        )
        .unwrap();
    owner
        .app
        .scoped_room_runtime
        .cache_channel_epoch_key(old_epoch, prepared.epoch_key);
    let before_revoke = space_state(&owner, room);
    assert!(
        matches!(
            super::key_bundle::current_device_exposure(&owner.app, &before_revoke, channel),
            Err(super::ScopedRoomError::Pending { .. })
        ),
        "startup source discovery is a required negative proof"
    );
    let sources = owner.app.scoped_room_runtime.bundle_sources();
    let job = sources.prepare(&owner.app, room).unwrap().unwrap();
    assert_eq!(
        job.bounded_items(),
        64,
        "startup examines at most 64 membership sources"
    );
    let mut queue = super::key_bundle_sources::JobQueue::default();
    assert!(queue.enqueue(sources, job.clone()));
    assert!(
        !queue.enqueue(sources, job),
        "a busy actual owner queue refuses a second job"
    );
    assert!(
        sources.prepare(&owner.app, room).unwrap().is_none(),
        "accepted work has one owner"
    );
    sources.run(&owner.app, queue.take().unwrap()).unwrap();
    assert!(
        matches!(
            super::key_bundle::current_device_exposure(&owner.app, &before_revoke, channel),
            Err(super::ScopedRoomError::Pending { .. })
        ),
        "a 64/65 partial pass cannot bless Clear"
    );
    let continuation = sources.prepare(&owner.app, room).unwrap().unwrap();
    assert_eq!(
        continuation.bounded_items(),
        1,
        "the continuation seeks after the accepted cursor"
    );
    assert!(queue.enqueue(sources, continuation));
    // The queue accepted this final page against an earlier actual Room
    // snapshot. A concurrent signed role Original must defeat completion CAS.
    rooms
        .appoint_admin(&owner.device, room, others[1].account_id(), base + 5300)
        .unwrap();
    sources.run(&owner.app, queue.take().unwrap()).unwrap();
    assert!(
        matches!(
            super::key_bundle::current_device_exposure(
                &owner.app,
                &space_state(&owner, room),
                channel
            ),
            Err(super::ScopedRoomError::Pending { .. })
        ),
        "a stale accepted final source job cannot mark discovery complete"
    );
    let restarted = sources.prepare(&owner.app, room).unwrap().unwrap();
    assert_eq!(
        restarted.bounded_items(),
        64,
        "CAS rejection restarts a bounded metadata pass"
    );
    assert!(queue.enqueue(sources, restarted));
    sources.run(&owner.app, queue.take().unwrap()).unwrap();
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    assert_eq!(
        super::key_bundle::current_device_exposure(&owner.app, &space_state(&owner, room), channel)
            .unwrap(),
        None
    );
    // A real role-only Original must not trigger another member authority pass.
    rooms
        .appoint_admin(&owner.device, room, others[0].account_id(), base + 5500)
        .unwrap();
    assert_eq!(
        super::key_bundle::current_device_exposure(&owner.app, &space_state(&owner, room), channel)
            .unwrap(),
        None
    );
    assert!(
        sources.prepare(&owner.app, room).unwrap().is_none(),
        "role-only changes capture no unrelated member authorities"
    );
    import_room(&owner, &a, room, channel);
    assert_eq!(
        channel_operations(&b, room, channel),
        0,
        "b authored and stored no Room chain"
    );
    let captured_before_revoke = a.app.scoped_rooms().local_account_authority(room).unwrap();
    revoke(&a, &b);
    register(&owner, &a, room);
    // The revocation event invalidates the previous Clear. The one changed
    // account's authority and its epoch check are captured right on the
    // exposure path -- one account, not the member list -- so the proof is
    // there at once and no source job is left over.
    assert!(
        matches!(
            super::key_bundle::current_device_exposure(
                &owner.app,
                &space_state(&owner, room),
                channel
            ),
            Ok(Some(_))
        ),
        "the actual revocation event replaces a previous Clear with its proof"
    );
    assert!(
        sources.prepare(&owner.app, room).unwrap().is_none(),
        "one changed account captured on the exposure path leaves no job"
    );
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    import_room(&a, &owner, room, channel);
    let state = space_state(&owner, room);
    let revoked_authority = a.app.scoped_rooms().local_account_authority(room).unwrap();
    assert!(
        matches!(
            super::key_bundle::current_account_revocation_exposure(
                &owner.app,
                &state,
                channel,
                &captured_before_revoke
            ),
            Err(super::ScopedRoomError::Pending { .. })
        ),
        "an earlier accepted source cannot yield a cached negative after actual revocation"
    );
    let reader = &others[0];
    import_room(&owner, reader, room, channel);
    register(reader, &a, room);
    assert!(
        matches!(
            super::key_bundle::current_account_revocation_exposure(
                &reader.app,
                &space_state(reader, room),
                channel,
                &revoked_authority
            ),
            Err(super::ScopedRoomError::Pending { .. })
        ),
        "a receiver without the target custody chunk must report local proof unavailable"
    );
    let proof = super::key_bundle::current_account_revocation_exposure(
        &owner.app,
        &state,
        channel,
        &revoked_authority,
    )
    .unwrap()
    .expect("actual account Root revoke and target custody chunk");
    assert_eq!(proof.account, a.account_id());
    assert_eq!(proof.device, b.device_id());
    assert_eq!(proof.generation, b.device.generation());
    // A public channel's rotation rotates the Space's audience root: the
    // bundle the revoked device held is the root carrier's, the epoch the
    // channel's keys are sealed under (`key_bundle::current_sealing_epoch`).
    assert_eq!(
        Some(proof.epoch),
        super::key_bundle::current_sealing_epoch(&state, channel).map(|epoch| epoch.epoch_id)
    );
    assert_eq!(
        state.channel_key_epoch(channel).map(|epoch| epoch.epoch_id),
        Some(old_epoch)
    );
    assert_eq!(
        proof.original.unsigned.governance_op_id,
        proof.freeze.governance_op_id
    );
    assert_eq!(proof.authority_commitment, *revoked_authority.commitment());
    let _ = super::key_bundle::current_device_exposure(&owner.app, &state, channel);
    super::key_bundle_sources::drain_for_test(&owner.app, room).unwrap();
    let target = SweepTarget {
        channels: SweptChannels::Every,
        losses: Some(BTreeSet::new()),
        accounts: Some(BTreeSet::from([a.account_id()])),
        seal_others: true,
    };
    rooms
        .sweep_channels(&owner.device, room, &target, base + 9000)
        .unwrap();
    assert_ne!(
        space_state(&owner, room)
            .channel_key_epoch(channel)
            .unwrap()
            .epoch_id,
        old_epoch,
        "targeted actual sweep must replace the exposed bundle epoch"
    );
    assert!(
        !current_epoch_devices(&owner, room, channel).contains(&b.device_id()),
        "the revoked receiver must get no replacement key"
    );
}

/// One connected pair of `ScopedLink`s between the endpoints the devices'
/// manifests name (TH-35): the dialer's link and the one accepted.
async fn device_link_pair(
    network: &MemoryNetwork,
    dialer_id: IrohEndpointId,
    listener_id: IrohEndpointId,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let listener_public =
        iroh::EndpointId::from_bytes(listener_id.as_bytes()).expect("a valid endpoint key");
    let listener = network.listen(listener_id, ROOM_SCOPED_SESSION_ALPN);
    let dialer = network.dialer(dialer_id);
    let (dialed, accepted) = tokio::join!(
        dialer.dial(
            iroh::EndpointAddr::new(listener_public),
            ROOM_SCOPED_SESSION_ALPN
        ),
        listener.accept()
    );
    (
        dialed.expect("dial scoped link"),
        accepted.expect("accept scoped link"),
    )
}

/// A sync session in `room_id` that `dialer` opens with `acceptor` by hand:
/// both ends running, no session runtime choosing who talks to whom.
async fn hand_session(
    network: &MemoryNetwork,
    dialer: &Device,
    acceptor: &Device,
    room_id: RoomId,
) -> [sync::ScopedSyncHandle; 2] {
    let (dialed, accepted) =
        device_link_pair(network, dialer.endpoint_id(), acceptor.endpoint_id()).await;
    let now_ms = test_now_ms();
    let (initiated, acceptance) = tokio::join!(
        scoped_session_initiate(&dialer.app, dialed.clone(), room_id, &dialer.device, now_ms),
        scoped_session_accept(&acceptor.app, accepted.clone(), &acceptor.device, now_ms),
    );
    [
        sync::spawn_scoped_sync(
            Arc::clone(&dialer.app),
            dialed,
            initiated.expect("the dialer initiates"),
            Arc::clone(&dialer.device),
        ),
        sync::spawn_scoped_sync(
            Arc::clone(&acceptor.app),
            accepted,
            acceptance.expect("the acceptor accepts"),
            Arc::clone(&acceptor.device),
        ),
    ]
}

/// The devices `device` lists in `voice_id`, the voice census the swarm
/// reads.
fn voice_devices(device: &Device, room_id: RoomId, voice_id: RoomChannelId) -> Vec<DeviceId> {
    device
        .app
        .scoped_rooms()
        .voice_participants(room_id, voice_id)
        .map(|participants| {
            participants
                .into_iter()
                .map(|participant| participant.device_id)
                .collect()
        })
        .unwrap_or_default()
}

/// Swarm seed 3 (`voice_membership_mismatch`): a device sees another device
/// of its own account join and leave a voice call although it holds no
/// session with it -- a member of another account it holds one with forwards
/// the states, as it forwards them to every other reader. The member used to
/// forward a state to no device of the account it came from, so a sibling
/// whose one sibling session (the session runtime keeps one per Space) went
/// to a third device of the account never saw the call, nor its end.
#[tokio::test(start_paused = true)]
async fn a_sibling_sees_its_accounts_voice_call_through_a_member_of_another_account() {
    let seed = fresh_seed();
    let owner = Device::create("voice-sibling-owner").await;
    let speaker = Device::import("voice-sibling-speaker", &seed).await;
    let sibling = Device::import("voice-sibling-sibling", &seed).await;
    pair(&speaker, &sibling);
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = room_with_members(&owner, &[&speaker], base);
    register(&sibling, &owner, room_id);
    register(&owner, &speaker, room_id);
    import_room(&owner, &sibling, room_id, channel_id);
    let voice_id = owner
        .app
        .scoped_rooms()
        .create_voice_channel(
            &owner.device,
            room_id,
            "lounge",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            base + 1_000,
        )
        .expect("open a voice channel");
    for device in [&speaker, &sibling] {
        import_scope(&owner, device, room_id, authoring::space_scope(room_id));
        import_scope(
            &owner,
            device,
            room_id,
            authoring::channel_scope(room_id, voice_id),
        );
    }

    // The speaker and its sibling each hold a session with the owner, none
    // with each other.
    let network = MemoryNetwork::new();
    let speaker_sessions = hand_session(&network, &speaker, &owner, room_id).await;
    let sibling_sessions = hand_session(&network, &sibling, &owner, room_id).await;
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }

    speaker
        .app
        .scoped_rooms()
        .join_voice(&speaker.device, room_id, voice_id)
        .expect("the speaker joins the call");
    let speaker_id = speaker.device_id();
    let within = Duration::from_secs(10);
    let owner_sees = tokio::time::timeout(within, async {
        while voice_devices(&owner, room_id, voice_id) != [speaker_id] {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(owner_sees.is_ok(), "the owner never saw the speaker join");
    let sibling_sees = tokio::time::timeout(within, async {
        while voice_devices(&sibling, room_id, voice_id) != [speaker_id] {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        sibling_sees.is_ok(),
        "the sibling never saw its own account's device in the call"
    );

    speaker
        .app
        .scoped_rooms()
        .leave_voice()
        .expect("the speaker leaves the call");
    let sibling_sees_leave = tokio::time::timeout(within, async {
        while !voice_devices(&sibling, room_id, voice_id).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        sibling_sees_leave.is_ok(),
        "the sibling never saw the call end"
    );

    for handle in speaker_sessions.into_iter().chain(sibling_sessions) {
        let _ = handle.stop().await;
    }
}

mod sibling_wake_tests;

mod sibling_wake_gateway_tests;

/// R2-C-01, retargeted for 9420193d8: a sibling that arrives after the
/// rotation holds no grant for any epoch, so its keys reach it only from the
/// late own-device seal after the sweep. An earlier sibling holds the
/// rotation's current root and reads the epoch before it through the history
/// link.
#[tokio::test(start_paused = true)]
async fn a_late_key_after_the_own_device_sweep_reaches_the_sibling_and_the_history_link_opens_the_linked_epoch()
 {
    let seed = fresh_seed();
    let owner = Device::create("r2c01-owner").await;
    let a1 = Device::import("r2c01-a1", &seed).await;
    let early = Device::import("r2c01-early", &seed).await;
    let base = test_now_ms() - 60_000;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", base)
        .expect("create space")
        .room_id;
    register(&owner, &a1, room_id);
    register(&a1, &owner, room_id);
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", base + 10)
        .expect("create channel");
    let (acceptance, _) = admit(&owner, &a1, room_id, base + 20);
    rooms
        .grant_channel_access_with_history(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: a1.account_id(),
                membership_operation_id: acceptance,
            },
            RoomChannelAccessMode::READ_WRITE,
            Some(hub_core::room_permissions::RoomHistoryEntitlement::FROM_GRANT),
            base + 50,
        )
        .expect("grant channel access from the grant");
    send(
        &owner,
        room_id,
        channel_id,
        "before the rotation",
        base + 60,
    );
    // The early sibling pairs and the owner learns of it: the rotation seals
    // its new root to it, and that root's history link opens epoch 1.
    pair(&a1, &early);
    register(&owner, &a1, room_id);
    register(&early, &owner, room_id);
    rotate(&owner, room_id, channel_id, base + 100);
    send(
        &owner,
        room_id,
        channel_id,
        "after the rotation",
        base + 110,
    );

    // The first device holds the governance but not yet the owner's lane, so
    // its own-device sweep can seal its sibling nothing.
    import_scope(&owner, &a1, room_id, authoring::space_scope(room_id));
    import_scope(
        &owner,
        &a1,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    a1.app
        .scoped_rooms()
        .sweep_channels(
            &a1.device,
            room_id,
            &own_devices(a1.account_id()),
            test_now_ms(),
        )
        .expect("sweep the own devices");
    import_room(&owner, &early, room_id, channel_id);
    import_room(&a1, &early, room_id, channel_id);
    assert!(
        shows_text(&early, room_id, channel_id, "before the rotation"),
        "the rotation's history link opens the epoch before it after the sweep"
    );
    assert!(shows_text(
        &early,
        room_id,
        channel_id,
        "after the rotation"
    ));

    // The late sibling is paired after the rotation: no grant targets it, so
    // the current root's key cannot reach it until the late seal.
    let late = Device::import("r2c01-late", &seed).await;
    pair(&a1, &late);
    register(&late, &owner, room_id);
    a1.app
        .scoped_rooms()
        .sweep_channels(
            &a1.device,
            room_id,
            &own_devices(a1.account_id()),
            test_now_ms(),
        )
        .expect("sweep again now the late sibling exists");
    import_room(&owner, &late, room_id, channel_id);
    import_room(&a1, &late, room_id, channel_id);
    assert!(!shows_text(
        &late,
        room_id,
        channel_id,
        "before the rotation"
    ));
    assert!(!shows_text(
        &late,
        room_id,
        channel_id,
        "after the rotation"
    ));

    // The owner's lane arrives late, with both epochs' keys for the first device.
    let mut admissions = a1.app.scoped_room_runtime.subscribe_live(room_id);
    for lane in authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
        .expect("list the channel's writer lanes")
    {
        import_scope(&owner, &a1, room_id, lane);
    }
    assert!(shows_text(&a1, room_id, channel_id, "before the rotation"));
    assert!(shows_text(&a1, room_id, channel_id, "after the rotation"));
    let mut sealed = BTreeSet::new();
    while let Ok(admission) = admissions.try_recv() {
        sealed.extend(own_seal_channels(&admission, a1.account_id()));
    }
    assert_eq!(sealed, BTreeSet::from([channel_id]));
    a1.app
        .scoped_rooms()
        .seal_own_devices(&a1.device, room_id, &sealed, test_now_ms())
        .expect("seal the late keys to the sibling");
    import_room(&a1, &late, room_id, channel_id);
    assert!(
        shows_text(&late, room_id, channel_id, "before the rotation"),
        "the late seal carries the epoch's key to the sibling"
    );
    assert!(shows_text(&late, room_id, channel_id, "after the rotation"));
}

#[tokio::test]
async fn reporting_second_devices_are_admitted_more_than_five_minutes_after_filing() {
    use hub_core::{
        bounded::{BoundedString, BoundedVec},
        reporting::{ReportStatement, ReportStatusBytes},
    };
    let owner_seed = fresh_seed();
    let reporter_seed = fresh_seed();
    let owner = Device::import("report-owner-a", &owner_seed).await;
    let moderator = Device::import("report-owner-b", &owner_seed).await;
    let reporter = Device::import("report-author-a", &reporter_seed).await;
    let phone = Device::import("report-author-b", &reporter_seed).await;
    pair(&owner, &moderator);
    pair(&reporter, &phone);
    let base = test_now_ms() - 1_000_000;
    let (room, channel, _) = room_with_members(&owner, &[&reporter], base);
    register(&phone, &owner, room);
    register(&moderator, &reporter, room);
    sync_account_core(&reporter, &phone);
    sync_account_core(&owner, &moderator);
    import_room(&owner, &phone, room, channel);
    import_room(&owner, &moderator, room, channel);
    send(&phone, room, channel, "establish author lane", base + 5000);
    import_room(&phone, &reporter, room, channel);
    import_room(&phone, &owner, room, channel);
    send(
        &moderator,
        room,
        channel,
        "establish moderator lane",
        base + 6000,
    );
    import_room(&moderator, &owner, room, channel);
    let filed = base + 10_000;
    let id = phone
        .app
        .scoped_rooms()
        .submit_report(
            &phone.device,
            ReportStatement {
                version: hub_core::wire::WireVersion::new(),
                room_id: room,
                reporter: phone.account_id(),
                device_id: phone.device_id(),
                device_generation: phone.device.generation(),
                author_manifest_id: phone
                    .app
                    .scoped_rooms()
                    .resolve_authority(room, phone.account_id())
                    .unwrap()
                    .current_manifest()
                    .manifest_id,
                nonce: [1; 16],
                created_at_ms: filed,
                target_kind: 2,
                target_account: Some(AccountId::from_bytes([99; 32])),
                channel_id: None,
                message_id: None,
                reason: 1,
                note: BoundedString::new(String::new()).unwrap(),
                evidence: BoundedVec::new(vec![]).unwrap(),
                ext: Default::default(),
            },
            filed,
        )
        .unwrap();
    let report = phone.app.store().private_report(room, id).unwrap().unwrap();
    let topic = derive_room_scope_id(&authoring::space_scope(room)).unwrap();
    for receiver in [&moderator, &owner] {
        receiver
            .app
            .scoped_rooms()
            .receive_report(
                room,
                phone.account_id(),
                topic,
                report.clone(),
                filed + 600_001,
            )
            .unwrap();
    }
    moderator
        .app
        .scoped_rooms()
        .resolve_report(
            &moderator.device,
            room,
            id,
            hub_core::reporting::ReportDecision::RESOLVED,
            filed + 1,
        )
        .unwrap();
    let status: ReportStatusBytes = moderator
        .app
        .store()
        .private_report_status(room, id)
        .unwrap()
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .receive_report_status(
            room,
            moderator.account_id(),
            topic,
            status.clone(),
            filed + 600_001,
        )
        .unwrap();
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .reports(room, None, filed + 600_001)
            .unwrap()
            .rows[0]
            .meta
            .state,
        hub_core::reporting::ReportState::Resolved
    );
    // ADR 0062: both devices keep what they signed before their removal, and cannot
    // introduce report or status statements after it.
    revoke(&reporter, &phone);
    register(&owner, &reporter, room);
    let removed_at = test_now_ms();
    let mut historical = report.decode().unwrap().statement.decode().unwrap();
    historical.nonce = [3; 16];
    let historical = hub_core::reporting::ReportBytes::from_value(
        &phone.device.sign_space_report(historical).unwrap(),
    )
    .unwrap();
    owner
        .app
        .scoped_rooms()
        .receive_report(room, owner.account_id(), topic, historical, filed + 600_001)
        .expect("a report signed before the removal stays");
    let after_removal = removed_at + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1;
    let mut late = report.decode().unwrap().statement.decode().unwrap();
    late.created_at_ms = after_removal;
    late.nonce = [2; 16];
    let late = phone.device.sign_space_report(late).unwrap();
    assert!(
        owner
            .app
            .scoped_rooms()
            .receive_report(
                room,
                owner.account_id(),
                topic,
                hub_core::reporting::ReportBytes::from_value(&late).unwrap(),
                after_removal
            )
            .is_err()
    );
    revoke(&owner, &moderator);
    let mut historical = status.decode().unwrap().statement.decode().unwrap();
    historical.created_at_ms += 1;
    let historical = ReportStatusBytes::from_value(
        &moderator
            .device
            .sign_space_report_status(historical)
            .unwrap(),
    )
    .unwrap();
    owner
        .app
        .scoped_rooms()
        .receive_report_status(room, owner.account_id(), topic, historical, filed + 600_001)
        .expect("a status signed before the removal stays");
    let mut late = status.decode().unwrap().statement.decode().unwrap();
    late.created_at_ms = after_removal;
    let late = moderator.device.sign_space_report_status(late).unwrap();
    assert!(
        owner
            .app
            .scoped_rooms()
            .receive_report_status(
                room,
                owner.account_id(),
                topic,
                ReportStatusBytes::from_value(&late).unwrap(),
                after_removal
            )
            .is_err()
    );
}

#[tokio::test]
async fn empty_sibling_catch_up_keeps_the_first_live_message_unread_after_restart() {
    let seed = fresh_seed();
    let first = Device::import("empty-catch-up-first", &seed).await;
    let sibling = Device::import("empty-catch-up-sibling", &seed).await;
    let author = Device::create("empty-catch-up-author").await;
    pair(&first, &sibling);
    let base = test_now_ms() - 1_000;
    let (room, channel, _) = room_with_members(&author, &[&first], base);
    register(&sibling, &author, room);
    record_directory(&first);
    sync_account_core(&first, &sibling);
    import_room(&author, &sibling, room, channel);
    let topic = index::channel_topic(room, channel).unwrap();
    sibling
        .app
        .scoped_rooms()
        .note_channel_caught_up_on_exchange(room, topic, true)
        .unwrap();
    let marker = sibling
        .app
        .store()
        .room_scoped_read_marker(sibling.account_id(), room, channel)
        .unwrap();
    assert_eq!(
        marker.map(|m| m.created_at_ms),
        Some(0),
        "an empty catch-up keeps a durable boundary"
    );
    send(&author, room, channel, "first live message", base + 200);
    for recipient in [&first, &sibling] {
        import_room(&author, recipient, room, channel);
    }
    sibling
        .app
        .scoped_rooms()
        .note_channel_caught_up_on_exchange(room, topic, true)
        .unwrap();
    assert_eq!(unread_count(&first, room, channel), 1);
    assert_eq!(unread_count(&sibling, room, channel), 1);
    let sibling = sibling.restart().await;
    sibling
        .app
        .scoped_rooms()
        .note_channel_caught_up_on_exchange(room, topic, true)
        .unwrap();
    assert_eq!(unread_count(&sibling, room, channel), 1);
}

#[tokio::test]
async fn first_catch_up_preserves_live_mentions_received_with_the_initial_history() {
    let seed = fresh_seed();
    let first = Device::import("catch-up-race-first", &seed).await;
    let sibling = Device::import("catch-up-race-sibling", &seed).await;
    let author = Device::create("catch-up-race-author").await;
    pair(&first, &sibling);
    let base = test_now_ms() - 60_000;
    first
        .app
        .profile_authoring()
        .set(
            &first.device,
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Recipient".to_owned())
                    .unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            base,
        )
        .unwrap();
    first.app.rebuild_account_view(first.account_id()).unwrap();
    author.app.scoped_room_runtime.index_knobs().pace_freely();
    let (room, channel, _) = room_with_members(&author, &[&first], base);
    send(&author, room, channel, "old history", base + 100);
    register(&sibling, &author, room);
    record_directory(&first);
    sync_account_core(&first, &sibling);
    import_room(&author, &sibling, room, channel);
    let origin = sibling
        .app
        .store()
        .room_scoped_room_origin(room)
        .unwrap()
        .unwrap();
    assert_eq!(origin.origin, RoomScopedRoomOrigin::Synced);
    assert!(
        sibling
            .app
            .scoped_rooms()
            .channel_read_marker(room, channel)
            .unwrap()
            .is_none()
    );
    send(
        &author,
        room,
        channel,
        "@Recipient live",
        origin.first_admitted_ms + 10,
    );
    import_room(&author, &sibling, room, channel);
    for _ in 0..10 {
        if sibling
            .app
            .scoped_rooms()
            .run_decrypt_chunk(&sibling.device, room)
            .unwrap()
            .emptied
        {
            break;
        }
    }
    let before = sibling
        .app
        .scoped_rooms()
        .spaces_dashboard(&sibling.device)
        .unwrap();
    assert_eq!((before[0].unread_count, before[0].mention_count), (2, 1));
    let topic = index::channel_topic(room, channel).unwrap();
    sibling
        .app
        .scoped_rooms()
        .note_channel_caught_up_on_exchange(room, topic, true)
        .unwrap();
    let after = sibling
        .app
        .scoped_rooms()
        .spaces_dashboard_for(&sibling.device, &[room])
        .unwrap();
    assert_eq!((after[0].unread_count, after[0].mention_count), (1, 1));
    assert!(!after[0].mentions_partial);
    let sibling = sibling.restart().await;
    sibling
        .app
        .scoped_rooms()
        .note_channel_caught_up_on_exchange(room, topic, true)
        .unwrap();
    let after = sibling
        .app
        .scoped_rooms()
        .spaces_dashboard_for(&sibling.device, &[room])
        .unwrap();
    assert_eq!((after[0].unread_count, after[0].mention_count), (1, 1));
}

/// 0.0.1 test #75: a Space a device knows only from its account's directory
/// is never a dead entry: a retry of it is taken, and it can be left, after
/// which it is listed no more (#185: the leave waits for the Space's state).
/// The device holding the Space leaves it through the ordinary leave instead.
#[tokio::test(start_paused = true)]
async fn a_space_still_fetching_can_be_retried_and_removed() {
    let seed = fresh_seed();
    let a = Device::import("t75-remove-a", &seed).await;
    let b = Device::import("t75-remove-b", &seed).await;
    let base = test_now_ms() - 60_000;
    let room = a
        .app
        .scoped_rooms()
        .create_space(&a.device, "Kept", base)
        .expect("create the Space")
        .room_id;
    pair(&a, &b);
    assert_eq!(record_directory(&a), 1, "one JOINED for the Space");
    sync_account_core(&a, &b);

    let rooms = b.app.scoped_rooms();
    let listed = rooms.syncing_spaces().expect("list the syncing Spaces");
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (
            listed[0].room_id,
            listed[0].known_members,
            listed[0].last_attempt_ms
        ),
        (room, 0, None),
        "the owner's own account is no other member, and no runtime tried it"
    );
    rooms.retry_syncing_space(room).expect("retry the Space");
    assert!(matches!(
        a.app
            .scoped_rooms()
            .leave_syncing_space(&a.device, room, test_now_ms()),
        Err(super::ScopedRoomError::SpaceNotFound { .. })
    ));

    assert_eq!(
        rooms
            .leave_syncing_space(&b.device, room, test_now_ms())
            .expect("leave the Space being fetched"),
        super::ScopedLeaveOutcome::Pending,
        "a device holding nothing of the Space cannot sign its leave yet"
    );
    assert!(
        rooms
            .syncing_spaces()
            .expect("list the syncing Spaces")
            .is_empty(),
        "a Space being left is listed no more"
    );
    assert!(!lists_space(&b, room));
    assert_eq!(b.app.store().pending_leaves().unwrap(), vec![room]);
}

/// ADR 0062: a device of the account deletes, through the ordinary delete, what its removed
/// sibling wrote in the window -- deleting is decided by the author's account, not its device --
/// and the delete reaches the Space's owner.
#[tokio::test(start_paused = true)]
async fn a_sibling_deletes_its_removed_devices_recent_messages_everywhere() {
    let seed = fresh_seed();
    let owner = Device::create("devloss-clean-owner").await;
    let a = Device::import("devloss-clean-a", &seed).await;
    let d = Device::import("devloss-clean-d", &seed).await;
    let base = test_now_ms() - 60_000;
    let (room_id, channel_id, _) = member_account_with_a_writing_sibling(&owner, &a, &d, base);
    send(&a, room_id, channel_id, "from the sibling", base + 2_500);
    register(&owner, &a, room_id);
    import_room(&a, &owner, room_id, channel_id);
    assert!(shows_text(
        &owner,
        room_id,
        channel_id,
        "before the revocation"
    ));

    revoke(&a, &d);
    let rooms = a.app.scoped_rooms();
    let messages = rooms
        .device_messages_since(d.device_id(), d.device.generation(), base)
        .expect("list the removed device's messages");
    assert_eq!(
        messages.len(),
        1,
        "only the removed device's message counts"
    );
    assert_eq!(
        rooms.delete_device_messages(&a.device, &messages, test_now_ms()),
        1
    );
    assert!(!shows_text(
        &a,
        room_id,
        channel_id,
        "before the revocation"
    ));
    assert!(shows_text(&a, room_id, channel_id, "from the sibling"));
    assert!(
        rooms
            .device_messages_since(d.device_id(), d.device.generation(), base)
            .expect("list again")
            .is_empty()
    );
    // The owner learns the account's authority after the removal, as a session does.
    register(&owner, &a, room_id);
    import_room(&a, &owner, room_id, channel_id);
    assert!(!shows_text(
        &owner,
        room_id,
        channel_id,
        "before the revocation"
    ));
    assert!(shows_text(&owner, room_id, channel_id, "from the sibling"));
}

/// Space flood #1 from several devices: three devices of one account each
/// post a message and flood it with large edits. A member that receives
/// every device's lane keeps, of the account's 99 publications, only the
/// three creates' objects and the three current revisions'.
#[tokio::test]
async fn an_edit_flood_from_three_devices_keeps_each_current_revision_only() {
    const EDITS: u64 = 32;
    let seed = fresh_seed();
    let first = Device::import("flood3-first", &seed).await;
    let second = Device::import("flood3-second", &seed).await;
    let third = Device::import("flood3-third", &seed).await;
    pair_all(&[&first, &second, &third]);
    let reader = Device::create("flood3-reader").await;
    let base = test_now_ms() - 3_600_000;
    let (room_id, channel_id, _) = room_with_members(&first, &[&reader], base);
    for device in [&second, &third] {
        import_room(&first, device, room_id, channel_id);
    }
    // Four-byte characters: about 4 KiB of text within the character limit.
    let large = |label: String| format!("{label} {}", "\u{1D54F}".repeat(1_000));
    let mut lasts = Vec::new();
    for (index, device) in [&first, &second, &third].into_iter().enumerate() {
        let rooms = device.app.scoped_rooms();
        let at = base + 10_000 + u64::try_from(index).unwrap() * 600_000;
        rooms
            .ensure_writer_lane(&device.device, room_id, channel_id, at)
            .expect("open the writer lane");
        let create = rooms
            .send_text(&device.device, room_id, channel_id, "flood", at + 1)
            .expect("post the message")
            .operation_id;
        let mut last = String::new();
        for edit in 1..=EDITS {
            last = large(format!("device {index} edit {edit}"));
            rooms
                .edit_text(
                    &device.device,
                    room_id,
                    channel_id,
                    create,
                    &last,
                    &[],
                    at + 1 + edit * 2_000,
                )
                .expect("edit the message");
        }
        lasts.push((create, last));
    }
    for device in [&first, &second, &third] {
        import_room(device, &reader, room_id, channel_id);
    }
    let membership = space_state(&first, room_id)
        .channel_lane_basis(channel_id, first.account_id())
        .expect("the account reads the channel");
    let lane = authoring::writer_scope(room_id, channel_id, first.account_id(), membership);
    let operations = authoring::fetch_scope_operations(reader.app.store(), lane)
        .expect("read the account's lane");
    let objects: Vec<_> = operations
        .iter()
        .filter(|operation| operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE)
        .filter_map(|operation| {
            let publication = decode_scoped_channel_publication(operation).ok()?;
            derive_channel_object_commitment_digest(&publication.commitment).ok()
        })
        .collect();
    assert_eq!(objects.len(), 3 * (1 + usize::try_from(EDITS).unwrap()));
    let held = objects
        .iter()
        .filter(|digest| {
            reader
                .app
                .store()
                .room_scoped_object_exists(**digest)
                .unwrap()
        })
        .count();
    assert_eq!(held, 6, "the creates and the current revisions alone");
    let page = reader
        .app
        .scoped_rooms()
        .messages(
            &reader.device,
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .expect("read the channel")
        .messages;
    for (create, last) in lasts {
        let view = page
            .iter()
            .find(|view| view.create_operation_id == create)
            .expect("the message shows");
        assert!(
            matches!(
                &view.content,
                super::ScopedMessageContent::Available { text: Some(text), .. } if *text == last
            ),
            "{:?}",
            view.content
        );
    }
}
