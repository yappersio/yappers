//! In-process tests for ADR 0055 plan slice S11c:
//! [`super::ScopedRoomSessionRuntime`], over `hub_net::scoped_link::MemoryNetwork`
//! with a paused clock. No real network, iroh endpoint bind for its own
//! sake, or account network runtime is started anywhere in this file --
//! `TestAccount::create` binds one throwaway `LocalOnly` endpoint per
//! account purely to move its already-established `DeviceKeyBundle` out of
//! its vault session as an owned, `Arc`-shared value (that type deliberately
//! has no `Clone`); the bound endpoint itself is never dialed or accepted
//! on, since every session below runs over `MemoryNetwork` instead.
//!
//! `TestAccount`/`endpoint_id_from_seed`/`dial_pair`/`join_space`/
//! `open_and_reveal`/`wait_for`/`settle`/`has_message_text` are trimmed,
//! adapted copies of `sync_tests.rs`'s own helpers of the same name, per
//! that module's own doc comment about copying rather than sharing across
//! sibling test modules.
//!
//! Every test that needs an accept side to actually exist, but is not
//! itself testing the accept side's own scheduling, drives it by hand
//! ([`spawn_manual_acceptor`]) rather than spinning up a second full
//! runtime: this both keeps each test focused on the one behaviour it
//! names and gives it an independent `dial_count` no runtime API exposes,
//! for the timing assertions `runtime_backs_off_when_the_peer_refuses_busy`/
//! `runtime_reconnects_after_a_session_ends` need. Only the end-to-end test
//! runs two full runtimes with no manual session call at all.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener};
use hub_store::LocalIdentity;
use tokio::io::AsyncWriteExt;

use crate::{HubApp, InitialVaultProtector};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, ScopedRoomSessionRuntime, authoring,
    establish_and_join_scoped_session, scoped_session_accept, sync,
};

const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Unlike `sync_tests.rs`'s own `TestAccount`, this keeps an owned
/// `Arc<DeviceKeyBundle>` (never just a borrow), since
/// `ScopedRoomSessionRuntime::spawn` -- unlike every S11a/b/b2 function this
/// file's siblings drive directly -- must hold the device for its own
/// long-running task, exactly like `JoinedSpaceLifecycleRuntime`/
/// `RoomLiveSessionRuntime` already do for the same reason.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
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
        // `DeviceKeyBundle` deliberately has no `Clone` (it carries secret
        // key material); binding is the only way to move this account's
        // already-established device out of its vault session as an owned
        // value. The resulting endpoint is otherwise unused and simply
        // dropped once its device is extracted.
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
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

/// Derives a valid Iroh endpoint identity from a byte seed, along with the
/// raw `hub-core` identity `MemoryNetwork` keys endpoints by. Copied from
/// `sync_tests.rs`'s own helper of the same name; used here only for the
/// filler connections `runtime_backs_off_when_the_peer_refuses_busy` opens
/// against no particular account.
fn endpoint_id_from_seed(seed: u8) -> (iroh::EndpointId, hub_core::ids::IrohEndpointId) {
    let secret = iroh::SecretKey::from_bytes(&[seed; 32]);
    let public = secret.public();
    let core_id = hub_core::ids::IrohEndpointId::from_bytes(*public.as_bytes());
    (public, core_id)
}

/// Establishes one connected pair of `ScopedLink`s over `network`. Copied
/// from `sync_tests.rs`'s own helper of the same name.
async fn dial_pair(
    network: &MemoryNetwork,
    dialer_seed: u8,
    listener_seed: u8,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let (listener_public, listener_id) = endpoint_id_from_seed(listener_seed);
    let (_dialer_public, dialer_id) = endpoint_id_from_seed(dialer_seed);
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

/// Opens a bidirectional stream on the dialer's own side of `link` and
/// reveals it to the peer's `accept_bi` by finishing the write half.
/// Copied from `sync_tests.rs`'s own helper of the same name.
async fn open_and_reveal(
    link: &Arc<dyn ScopedLink>,
) -> (hub_net::ScopedSendStream, hub_net::ScopedRecvStream) {
    let (mut send, recv) = link.open_bi().await.expect("dialer open_bi");
    send.shutdown().await.expect("reveal stream to the peer");
    (send, recv)
}

/// Creates a Space as `owner`, invites `member`, and admits exactly the
/// S6/S10 bootstrapping needed for `member` to exist as a Space member from
/// `owner`'s own point of view -- adapted from `sync_tests.rs`'s own
/// `join_space` of the same shape. Returns the room id and the member's own
/// `TARGET_INVITE_ACCEPTED` operation id.
fn join_space(
    owner: &TestAccount,
    member: &TestAccount,
    base_ms: u64,
) -> (RoomId, RoomOperationId) {
    let member_account = member.account_id();
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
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
        .invite(&owner.device, room_id, member_account, base_ms + 10)
        .expect("invite member");
    let space_ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read owner's space scope operations");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new(), Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(&member.device, &ticket, base_ms + 20)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(&member.device, &ticket, request, base_ms + 30)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    (room_id, accept_op.unsigned.operation_id)
}

fn has_message_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: hub_core::ids::RoomChannelId,
    text: &str,
) -> bool {
    let Ok(page) = account.app.scoped_rooms().messages(
        &account.device,
        room_id,
        channel_id,
        ScopedMessagePageRequest {
            before: None,
            limit: 50,
        },
    ) else {
        return false;
    };
    page.messages.iter().any(
        |message| matches!(&message.content, ScopedMessageContent::Text(value) if value == text),
    )
}

/// Polls `condition` every 10 virtual ms (auto-advancing the paused clock as
/// needed) until it becomes true, bounded by [`WAIT_FOR_HARD_BOUND`] of
/// virtual time. Copied from `sync_tests.rs`'s own helper of the same name.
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
/// to settle, without advancing the clock. Copied from `sync_tests.rs`'s own
/// helper of the same name.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// Manually drives `listener`'s own accept loop, completing a real S11a
/// handshake and (for a not-yet-member peer) the join exchange for every
/// inbound link, exactly the accept path `ScopedRoomSessionRuntime` itself
/// runs -- hand-rolled here so a test can count every dial attempt through
/// `dial_count` independently of anything the runtime under test exposes.
/// Every established session is left running detached (never stopped),
/// matching `ScopedSyncHandle`'s own documented behaviour and production's
/// own accept side, which does exactly the same.
fn spawn_manual_acceptor(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    listener: Arc<dyn ScopedListener>,
    dial_count: Arc<AtomicUsize>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let Ok(link) = listener.accept().await else {
                return;
            };
            dial_count.fetch_add(1, Ordering::SeqCst);
            let app = Arc::clone(&app);
            let device = Arc::clone(&device);
            tokio::spawn(async move {
                let now_ms = test_now_ms();
                let Ok(session) =
                    scoped_session_accept(&app, Arc::clone(&link), &device, now_ms).await
                else {
                    return;
                };
                let _ =
                    establish_and_join_scoped_session(app, link, session, &device, None, now_ms)
                        .await;
            });
        }
    })
}

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

#[tokio::test(start_paused = true)]
async fn runtime_starts_sessions_for_known_rooms_on_startup() {
    let owner = TestAccount::create("s11c-owner-1").await;
    let member = TestAccount::create("s11c-member-1").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let _ = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| {
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner_account, member_account)
            .unwrap_or(None)
            .is_some()
    })
    .await;

    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn runtime_starts_a_session_when_a_new_room_is_authored() {
    let owner = TestAccount::create("s11c-owner-2").await;
    let member = TestAccount::create("s11c-member-2").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // A few idle reconcile passes with no room to act on yet.
    tokio::time::advance(Duration::from_secs(3)).await;
    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        0,
        "no room exists yet, so nothing should be dialed"
    );

    let _ = join_space(&owner, &member, 10_000);

    wait_for(|| {
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner_account, member_account)
            .unwrap_or(None)
            .is_some()
    })
    .await;

    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn runtime_reconnects_after_a_session_ends() {
    let owner = TestAccount::create("s11c-owner-3").await;
    let member = TestAccount::create("s11c-member-3").await;
    let _ = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| dial_count.load(Ordering::SeqCst) >= 1).await;

    // `MemoryNetwork::partition` force-closes the already-open link, ending
    // the owner's established session out from underneath the runtime;
    // `heal` only re-enables a *new* dial, it never resurrects the old one.
    network.partition(owner.endpoint_id(), member.endpoint_id());
    network.heal(owner.endpoint_id(), member.endpoint_id());

    wait_for(|| dial_count.load(Ordering::SeqCst) >= 2).await;

    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn runtime_backs_off_when_the_peer_refuses_busy() {
    let owner = TestAccount::create("s11c-owner-4").await;
    let member = TestAccount::create("s11c-member-4").await;
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();

    // Saturate the member's own inbound recovery budget for this room (2
    // permits) so the owner's dial, once it reaches the sync-stream
    // establishment phase, is genuinely refused `BUSY` -- exactly
    // `sync_tests.rs`'s own `third_inbound_session_is_closed_busy`
    // technique. The budget is keyed only by (app instance, room id), never
    // by which link supplied the stream, so these filler links need not
    // resemble any real account.
    let (filler_dialer_1, filler_acceptor_1) = dial_pair(&network, 90, 91).await;
    let (filler_admission_1, _filler_stream_1) = tokio::join!(
        sync::accept_inbound_sync_stream(&member.app, &filler_acceptor_1, room_id),
        open_and_reveal(&filler_dialer_1),
    );
    let _filler_admission_1 = filler_admission_1.expect("first filler session admits");
    let (filler_dialer_2, filler_acceptor_2) = dial_pair(&network, 92, 93).await;
    let (filler_admission_2, _filler_stream_2) = tokio::join!(
        sync::accept_inbound_sync_stream(&member.app, &filler_acceptor_2, room_id),
        open_and_reveal(&filler_dialer_2),
    );
    let _filler_admission_2 = filler_admission_2.expect("second filler session admits");

    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| dial_count.load(Ordering::SeqCst) >= 1).await;
    let first_attempt_at = tokio::time::Instant::now();

    wait_for(|| dial_count.load(Ordering::SeqCst) >= 2).await;
    let second_attempt_at = tokio::time::Instant::now();

    assert!(
        second_attempt_at.duration_since(first_attempt_at) >= Duration::from_millis(900),
        "a busy refusal must back off through the retry schedule, not retry immediately \
         (waited only {:?})",
        second_attempt_at.duration_since(first_attempt_at)
    );

    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn runtime_stops_cleanly_on_shutdown() {
    let owner = TestAccount::create("s11c-owner-5").await;
    let member = TestAccount::create("s11c-member-5").await;
    let _ = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&member.app),
        Arc::clone(&member.device),
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // Let a real session establish before stopping, so this proves shutdown
    // tears an active session down cleanly, not just an idle runtime.
    wait_for(|| dial_count.load(Ordering::SeqCst) >= 1).await;

    let result = tokio::time::timeout(Duration::from_secs(30), owner_runtime.shutdown()).await;
    assert!(result.is_ok(), "shutdown must complete promptly, not hang");
    assert!(
        result.expect("bounded above").is_ok(),
        "shutdown must report success"
    );
}

#[tokio::test(start_paused = true)]
async fn two_runtimes_converge_a_message_end_to_end() {
    let owner = TestAccount::create("s11c-owner-6").await;
    let member = TestAccount::create("s11c-member-6").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let (room_id, accept_operation_id) = join_space(&owner, &member, 1_000);

    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", 1_040)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            member_account,
            accept_operation_id,
            true,
            1_050,
        )
        .expect("grant member channel access");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_060)
        .expect("open owner's writer lane");

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let member_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member.app),
        member.identity,
        Arc::clone(&member.device),
        network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // No manual session call anywhere in this test: both sides' own
    // runtimes must discover each other, dial, handshake and sync entirely
    // on their own.
    wait_for(|| {
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner_account, member_account)
            .unwrap_or(None)
            .is_some()
    })
    .await;
    // Let the initial (empty) catch-up round settle before authoring
    // anything, so the assertion below is unambiguously about live push.
    settle().await;

    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "hello from s11c", 2_000)
        .expect("owner sends text");

    wait_for(|| has_message_text(&member, room_id, channel_id, "hello from s11c")).await;

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}
