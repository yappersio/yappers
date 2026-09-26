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
//! shows ([`init_test_logging`]).

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, DeviceId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId},
    limits::ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS,
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantee, RoomChannelAccessMode,
        decode_room_scoped_control_action,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, OsEntropy, RootVaultSession, VaultPassword, VaultRecordKind,
};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    scoped_link::{MemoryStreamWrite, MemoryWriteTap},
};
use hub_room::ScopedSpaceState;
use hub_store::{LocalIdentity, RoomScopedRoomOrigin, SourceSelector, VaultKey};
use hub_viewbase::{ExternalContactEvidenceCatalog, ManifestCatalog, validate_complete_governance};

use crate::{
    HubApp, InitialVaultProtector, ScopedJoinLink,
    pairing_authorization::load_current_governance,
    sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits, DocumentRegistry},
};

use super::{
    ScopedEndpointHint, ScopedInviteTicket, ScopedMessagePageRequest, ScopedRoomSessionRuntime,
    ScopedSessionError, ScopedSyncingState, authoring, scoped_session_accept,
    scoped_session_initiate,
    session_runtime::ScopedJoinLinkRedemption,
    sweep::{SweepTarget, SweptChannels},
};

/// Generous in virtual time: a sweep of another account's devices waits up
/// to five and a half minutes after the change (`super::sweep`'s "Who seals a
/// changed account's devices"), and a Space's keys travel after it.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(900);

/// How often a wait polls, in virtual time: the waits here run to minutes,
/// and the runtimes' own passes run once a second.
const WAIT_FOR_POLL: Duration = Duration::from_secs(1);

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
/// owned `Arc<DeviceKeyBundle>` a runtime can hold -- obtained, like
/// `denial_tests.rs`' own, by binding one throwaway `LocalOnly` endpoint
/// purely to move the device out of its vault session.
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
            Some(words) => app.import_account(words, protector),
            None => app.create_account(protector),
        }
        .expect("initialize the account");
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

    fn endpoint_id(&self) -> IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }

    fn device_id(&self) -> DeviceId {
        self.device.device_id()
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
        .rebuild_account(
            account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .expect("rebuild the account");
    to.app
        .rebuild_account_view(account_id)
        .expect("rebuild the account view");
    to.app.notify_account_projection_changed(account_id);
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
        .expect("import the operations");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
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
/// each access to the channel, and imports the owner's Space and channel
/// scopes into every member. Returns the Space, the channel and each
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
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        import_scope(
            owner,
            member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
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
    let state = channel_state(device, room_id, channel_id);
    device
        .app
        .scoped_rooms()
        .rotate_channel_epoch(&device.device, &state, channel_id, now_ms)
        .expect("rotate the channel's epoch");
}

fn channel_state(
    device: &Device,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Arc<ScopedSpaceState> {
    authoring::fetch_state(
        &device.app,
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold the Space and channel scopes")
}

fn space_state(device: &Device, room_id: RoomId) -> Arc<ScopedSpaceState> {
    authoring::fetch_state(&device.app, room_id, &[authoring::space_scope(room_id)])
        .expect("fold the Space scope")
}

/// Every device the current epoch of `channel_id` reached, as `device` sees
/// it.
fn current_epoch_devices(
    device: &Device,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> BTreeSet<DeviceId> {
    let state = channel_state(device, room_id, channel_id);
    let Some(current) = state.channel_key_epoch(channel_id) else {
        return BTreeSet::new();
    };
    state
        .channel_epoch_key_grants(current.epoch_id)
        .map(|grant| grant.unsigned.aad.target_device_id)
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
    authoring::fetch_state(&device.app, room_id, &[authoring::space_scope(room_id)])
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

/// Design test 1 (owner decisions 61, 63 and 65): a device paired after its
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

/// Design test 2 (owner decision 63): with its sibling offline, a new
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
    siblings_holding_a_space_keep_their_sessions(3).await;
}

#[tokio::test(start_paused = true)]
async fn four_siblings_holding_a_space_keep_their_sessions() {
    siblings_holding_a_space_keep_their_sessions(4).await;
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

/// Design test 3 (owner decisions 65, 66 and 68): a device recovered from the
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
    let link = ScopedJoinLink::new(room_id, loopback_endpoint_hint(owner.endpoint_id()));
    let redeemed = tokio::time::timeout(
        Duration::from_secs(60),
        recovered_runtime.redeem_join_link(link, None),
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

/// Design test 4 (owner decision 64): a new device's message reaches the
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

/// Design test 5 (owner decision 62): a leave on one device, and a kick one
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

/// ADR 0055 plan slice S37d (C3-5): revoking a sibling ends its live session
/// with every other device of the account, and a device paired in its place
/// gets one of its own.
#[tokio::test(start_paused = true)]
async fn a_revoked_siblings_session_ends_and_its_replacement_gets_one() {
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

/// Design test 6 (owner decision 66): a device its account revoked is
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

/// Design test 7 (owner decision 68): a device of a member account with no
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
    authoring::fetch_scope_operations(
        holder.app.store(),
        authoring::channel_scope(room_id, channel_id),
    )
    .expect("read the channel's operations")
    .len()
}

/// Imports `from`'s authority scope of each of `channels` into `to`.
fn import_channels(from: &Device, to: &Device, room_id: RoomId, channels: &[RoomChannelId]) {
    for channel_id in channels {
        import_scope(
            from,
            to,
            room_id,
            authoring::channel_scope(room_id, *channel_id),
        );
    }
}

/// Design test 8's body (owner decisions 65 and 66, C3-6): `members` other
/// accounts and one account that pairs a second device and then revokes
/// it, in a Space of two channels. The account's own device seals first,
/// and every other reader sweeps once that seal reached it, as each
/// reader's deferred sweep does (`super::sweep`'s "Who seals a changed
/// account's devices"): the pairing costs each channel one operation in
/// all. The revocation costs each channel one rotation by the owner, its
/// only `manage_channels` holder: its announcement and one operation per
/// [`ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS`] reader devices, and nothing from
/// any other reader. Returns what each cost one channel.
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
/// operation, a revocation one rotation.
#[tokio::test(start_paused = true)]
async fn a_pairing_and_a_revocation_cost_a_channel_a_bounded_number_of_operations() {
    let members = 4;
    let (pairing, revocation) = channel_operations_for_a_pairing_and_a_revocation(members).await;
    assert_eq!(pairing, 1, "one seal operation for the new device");
    // The owner's device, each member's and the account's remaining one.
    let reader_devices = members + 2;
    assert!(
        revocation <= 1 + reader_devices.div_ceil(ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS),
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
    assert_eq!(pairing, 1, "one seal operation for the new device");
    let reader_devices = members + 2;
    assert!(
        revocation <= 1 + reader_devices.div_ceil(ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS),
        "{revocation} operations for one rotation"
    );
}
