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
//! sibling test modules. [`owner_creates_space_with_history_and_invite`] is
//! copied the same way from `join_tests.rs`'s own helper of the same
//! (singular) name.
//!
//! Every test that needs an accept side to actually exist, but is not
//! itself testing the accept side's own scheduling, drives it by hand
//! ([`spawn_manual_acceptor`]) rather than spinning up a second full
//! runtime: this both keeps each test focused on the one behaviour it
//! names and gives it an independent `dial_count` no runtime API exposes,
//! for the timing assertions `runtime_backs_off_when_the_peer_refuses_busy`/
//! `runtime_reconnects_after_a_session_ends`/
//! `redeemed_session_keeps_syncing_without_a_further_dial` need. Only the
//! end-to-end test and [`redeem_invite_joins_the_space_with_pre_join_history`]
//! run two full runtimes with no manual session call at all -- the latter
//! because ADR 0055 plan slice S15's own requirement is specifically that
//! redeeming an invite works over a genuine, fully self-scheduled invitee
//! runtime, exactly as `redeem_invite`'s own doc comment says.
//!
//! The `redeem_invite_*`/`redeemed_session_*` tests below (S15) are the one
//! place in this file where authored timestamps are offset from
//! [`test_now_ms`] rather than a small virtual constant -- see
//! `end_to_end_tests.rs`'s own `invitee_joins_over_the_runtimes_and_receives_history`
//! doc comment for exactly why: the issuing runtime's inbound admission
//! stamps `current_time_ms()` (real wall time) on the very dial a
//! redemption drives, however paused this test's own timers are, so a
//! small constant would make the invite look years expired by the time the
//! handshake classifies it.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    room_scoped_session::{ROOM_SCOPED_SESSION_ALPN, RoomScopedAttachmentPermitRefusal},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener};
use hub_store::LocalIdentity;
use tokio::io::AsyncWriteExt;

use crate::{HubApp, InitialVaultProtector};

use super::{
    ScopedInviteRedemptionError, ScopedInviteTicket, ScopedMessageContent,
    ScopedMessagePageRequest, ScopedRoomSessionRuntime, authoring,
    establish_and_join_scoped_session, scoped_session_accept, session_runtime, sync,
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

/// Like [`join_space`], but for `owner` plus every account in `members`:
/// creates one Space and one channel, invites and admits each member into
/// the Space (into `owner`'s own store only -- see below), and grants each
/// one access to the channel. ADR 0055 plan slice S27's own bounded-fan-out
/// tests (`bounded_fanout_still_converges_a_message_to_every_member`,
/// `busy_refused_member_still_converges_through_another_member`) use this
/// for a Space with more than one non-owner member.
///
/// Every pair among `owner` and `members` -- not just `owner` with each
/// member, unlike [`join_space`] -- registers the other's own account
/// authority: `peer_active_endpoint_ids` (`mod.rs`'s own `resolve_authority`)
/// needs a registered authority to resolve *any* endpoint for a peer at
/// all, so without this, which pairs end up connected would be decided by
/// which pairs happen to have a resolvable address, not purely by the
/// bounded fan-out logic under test.
///
/// Unlike `join_space`, no member's own store is seeded with any sibling's
/// history here -- only `owner`'s store admits every invite/acceptance/grant
/// (`owner`'s own space-scope operations, imported once into each member the
/// same way `join_space` does for its own single member). Each member
/// instead learns about its siblings, the channel and any message a test
/// sends entirely through its own runtime's real, bounded sync -- exactly
/// the behaviour under test.
fn join_space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, hub_core::ids::RoomChannelId) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    // Every account learns every other's authority before anyone joins:
    // each join imports the Space scope, which already holds the earlier
    // members' acceptances, and admitting those needs their authors'
    // authority. The runtimes under test relay authorities themselves
    // (decision 25); this in-process setup has no session to do it.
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
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .expect("open owner's writer lane");

    let mut step_ms = base_ms + 100;
    for member in members {
        let member_account = member.account_id();
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room_id, member_account, step_ms)
            .expect("invite member");
        step_ms += 10;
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
            .request_join(&member.device, &ticket, step_ms)
            .expect("build join request");
        step_ms += 10;
        let accept_op = member
            .app
            .scoped_rooms()
            .accept_join(&member.device, &ticket, request, step_ms)
            .expect("member accepts invite");
        step_ms += 10;
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
            .expect("owner imports acceptance");
        assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                member_account,
                accept_op.unsigned.operation_id,
                true,
                step_ms,
            )
            .expect("grant member channel access");
        step_ms += 10;
    }

    (room_id, channel_id)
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
    page.messages.iter().any(|message| {
        matches!(
            &message.content,
            ScopedMessageContent::Available { text: Some(value), .. } if value == text
        )
    })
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
                let _ = establish_and_join_scoped_session(app, link, session, device, None, now_ms)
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

/// Creates a Space, a channel and one pre-join message as `owner`, then
/// issues `invitee_account` an invite ticket -- copied from `join_tests.rs`'s
/// own `owner_creates_space_with_history_and_invites`, per this file's own
/// doc comment about copying rather than sharing helpers across sibling
/// test modules. Unlike [`join_space`], `invitee_account`'s own store is
/// left completely untouched here (no `register_account_authority`, no
/// imported operations): every ADR 0055 plan slice S15 test below needs to
/// start from exactly "an account holding nothing but a ticket", which is
/// the one gap [`ScopedRoomSessionRuntime::redeem_invite`] exists to close.
fn owner_creates_space_with_history_and_invite(
    owner: &TestAccount,
    invitee_account: AccountId,
    base_ms: u64,
) -> (RoomId, hub_core::ids::RoomChannelId, ScopedInviteTicket) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", base_ms + 10)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base_ms + 20)
        .expect("open owner's writer lane");
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "before you joined",
            base_ms + 30,
        )
        .expect("owner sends text before the invite");
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, invitee_account, base_ms + 40)
        .expect("invite the invitee");
    (room_id, channel_id, ticket)
}

/// ADR 0055 plan slice S15, requirement 1: redeeming a ticket over the
/// invitee's own runtime -- started with *no* rooms at all, exactly the
/// "holds nothing but a ticket" starting point `redeem_invite` exists for --
/// must return the room id the ticket names and leave the invitee a local
/// Space member holding the issuer's pre-join history, with both runtimes
/// genuinely running and no manual session call anywhere (mirrors
/// `two_runtimes_converge_a_message_end_to_end`'s own "two full runtimes,
/// nothing hand-driven" shape).
#[tokio::test(start_paused = true)]
async fn redeem_invite_joins_the_space_with_pre_join_history() {
    let base = test_now_ms();
    let owner = TestAccount::create("s15-owner-1").await;
    let invitee = TestAccount::create("s15-invitee-1").await;
    let invitee_account = invitee.account_id();

    let (room_id, channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, base);

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let redeemed_room_id = invitee_runtime
        .redeem_invite(ticket)
        .await
        .expect("redeeming the ticket succeeds");
    assert_eq!(redeemed_room_id, room_id);

    wait_for(|| has_message_text(&invitee, room_id, channel_id, "before you joined")).await;

    let invitee_state = authoring::fetch_state(
        invitee.app.store(),
        room_id,
        &[authoring::space_scope(room_id)],
    )
    .expect("invitee folds its own space state");
    assert!(
        invitee_state.is_member(invitee_account),
        "invitee's own store must consider it a Space member after redeeming the ticket"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = invitee_runtime.shutdown().await;
}

/// ADR 0055 plan slice S15, requirement 2: the session a successful
/// `redeem_invite` installs is not a one-shot join-only link -- it keeps
/// syncing exactly like any other session `install_session` tracks
/// (`outbound = true`), so a message the issuer authors right after the
/// join arrives too, with no further dial. The issuer's own side is driven
/// by [`spawn_manual_acceptor`] here, rather than a second full
/// [`ScopedRoomSessionRuntime`] as in the previous test: this test's whole
/// point is proving *no further dial* happens, and `dial_count` is exactly
/// this file's own established way to observe that from outside a
/// runtime's otherwise-opaque reconcile loop
/// (`runtime_reconnects_after_a_session_ends` and siblings already rely on
/// it the same way). The invitee's own side is still a genuine
/// [`ScopedRoomSessionRuntime`], since that is what `redeem_invite` lives
/// on and is exactly what must be proven to keep using its own installed
/// session rather than reconnecting.
#[tokio::test(start_paused = true)]
async fn redeemed_session_keeps_syncing_without_a_further_dial() {
    let base = test_now_ms();
    let owner = TestAccount::create("s15-owner-2").await;
    let invitee = TestAccount::create("s15-invitee-2").await;
    let invitee_account = invitee.account_id();

    let (room_id, channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, base);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&owner.app),
        Arc::clone(&owner.device),
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );

    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let redeemed_room_id = invitee_runtime
        .redeem_invite(ticket)
        .await
        .expect("redeeming the ticket succeeds");
    assert_eq!(redeemed_room_id, room_id);
    wait_for(|| has_message_text(&invitee, room_id, channel_id, "before you joined")).await;
    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        1,
        "the redemption's own dial must be the only one so far"
    );
    settle().await;

    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "after you joined",
            base + 2_000,
        )
        .expect("owner sends a live message");
    wait_for(|| has_message_text(&invitee, room_id, channel_id, "after you joined")).await;

    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        1,
        "the live message must arrive through the redemption's own session -- no further dial"
    );

    let _ = invitee_runtime.shutdown().await;
}

/// ADR 0055 plan slice S15, requirement 3: G15's endpoint hint is
/// best-effort and sometimes simply absent (see
/// `super::ScopedInviteEndpointHint`'s own doc) -- redeeming such a ticket
/// has nothing to dial at all, so it must fail with the typed
/// `ScopedInviteRedemptionError::NoEndpointHint` rather than hang or panic,
/// and the runtime itself must come through unaffected: shutdown afterward
/// still completes promptly and cleanly, exactly as
/// `runtime_stops_cleanly_on_shutdown` already proves for an otherwise-idle
/// runtime.
#[tokio::test(start_paused = true)]
async fn redeem_invite_without_an_endpoint_hint_fails() {
    let base = test_now_ms();
    let owner = TestAccount::create("s15-owner-3").await;
    let invitee = TestAccount::create("s15-invitee-3").await;
    let invitee_account = invitee.account_id();

    let (_room_id, _channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, base);
    let ticket_without_hint = ScopedInviteTicket {
        issuer_endpoint_hint: None,
        ..ticket
    };

    let network = MemoryNetwork::new();
    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let error = invitee_runtime
        .redeem_invite(ticket_without_hint)
        .await
        .expect_err("redeeming a ticket with no endpoint hint must fail");
    assert!(
        matches!(error, ScopedInviteRedemptionError::NoEndpointHint),
        "expected NoEndpointHint, got {error:?}"
    );

    let result = tokio::time::timeout(Duration::from_secs(30), invitee_runtime.shutdown()).await;
    assert!(result.is_ok(), "shutdown must complete promptly, not hang");
    assert!(
        result.expect("bounded above").is_ok(),
        "shutdown must report success"
    );
}

/// ADR 0055 plan slice S15, requirement 4: an issuer nobody can actually
/// reach -- here, simply nobody ever calls `network.listen` for the
/// owner's own endpoint id, so the ticket's own hint names an address with
/// no registered listener at all -- must fail the redemption with the
/// typed dial error, promptly (this test needs no virtual clock advance at
/// all: `MemoryScopedDialer::dial` refuses an unregistered endpoint
/// synchronously, so the elapsed-time assertion below also incidentally
/// shows the failure path never waits out the full recovery deadline for a
/// failure this immediate), and the runtime must still shut down cleanly
/// afterward.
#[tokio::test(start_paused = true)]
async fn redeem_invite_with_an_unreachable_issuer_fails() {
    let base = test_now_ms();
    let owner = TestAccount::create("s15-owner-4").await;
    let invitee = TestAccount::create("s15-invitee-4").await;
    let invitee_account = invitee.account_id();

    let (_room_id, _channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, base);

    let network = MemoryNetwork::new();
    let invitee_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&invitee.app),
        invitee.identity,
        Arc::clone(&invitee.device),
        network.dialer(invitee.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(invitee.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let started_at = tokio::time::Instant::now();
    let error = invitee_runtime
        .redeem_invite(ticket)
        .await
        .expect_err("redeeming against an unreachable issuer must fail");
    assert!(
        matches!(error, ScopedInviteRedemptionError::DialFailed(_)),
        "expected DialFailed, got {error:?}"
    );
    assert!(
        tokio::time::Instant::now().duration_since(started_at) < Duration::from_secs(5),
        "an unreachable endpoint must fail the dial immediately, not wait out the recovery deadline"
    );

    let result = tokio::time::timeout(Duration::from_secs(30), invitee_runtime.shutdown()).await;
    assert!(result.is_ok(), "shutdown must complete promptly, not hang");
    assert!(
        result.expect("bounded above").is_ok(),
        "shutdown must report success"
    );
}

/// ADR 0055 plan slice S23c2a, owner decision 21: the runtime-level entry
/// points -- `ScopedRoomSessionRuntime::request_attachment_permit`/
/// `connected_peers` -- forwarding into a live session and back. The grant
/// decision itself (the four conditions) is exhaustively covered at the
/// session level already (`sync_tests.rs`, `attachment_permit.rs`'s own
/// S23c1 tests); a made-up origin id and a refusal are enough here to prove
/// this runtime's own command-forwarding plumbing (`RuntimeCommand`, the
/// `permit_request_tasks` `JoinSet`, `sync::AttachmentPermitRequester`)
/// carries a real answer all the way from one runtime's own public method,
/// through its loop and a live session's wire round trip, and back.
#[tokio::test(start_paused = true)]
async fn runtime_requests_attachment_permit_from_a_connected_peer() {
    let owner = TestAccount::create("s23c2a-runtime-owner-1").await;
    let member = TestAccount::create("s23c2a-runtime-member-1").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);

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
    settle().await;

    let peers = owner_runtime.connected_peers(room_id).await;
    assert_eq!(
        peers,
        vec![member_account],
        "owner's own runtime must report exactly member as a connected peer"
    );

    let bogus_origin_id = RoomOperationId::from_bytes([55; 32]);
    let error = owner_runtime
        .request_attachment_permit(room_id, member_account, bogus_origin_id)
        .await
        .expect_err("a made-up origin id can never be granted");
    assert!(
        matches!(
            error,
            sync::ScopedAttachmentPermitRequestError::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT
            )
        ),
        "expected a typed refusal forwarded from member's own live session, got {error:?}"
    );

    let _ = owner_runtime.shutdown().await;
}

/// ADR 0055 plan slice S23c2a: `request_attachment_permit` resolves
/// `NoLiveSession` itself, before ever touching a session, for a peer this
/// runtime has no live session with -- member's own runtime here never
/// reaches owner at all (nothing on `network` ever listens for owner), so
/// no session can ever be installed for this pair.
#[tokio::test(start_paused = true)]
async fn runtime_attachment_permit_request_fails_fast_with_no_live_session() {
    let owner = TestAccount::create("s23c2a-runtime-owner-2").await;
    let member = TestAccount::create("s23c2a-runtime-member-2").await;
    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let member_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member.app),
        member.identity,
        Arc::clone(&member.device),
        network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    settle().await;

    let bogus_origin_id = RoomOperationId::from_bytes([56; 32]);
    let error = member_runtime
        .request_attachment_permit(room_id, owner.account_id(), bogus_origin_id)
        .await
        .expect_err("no live session with owner exists");
    assert!(
        matches!(
            error,
            sync::ScopedAttachmentPermitRequestError::NoLiveSession
        ),
        "expected NoLiveSession, got {error:?}"
    );

    let _ = member_runtime.shutdown().await;
}

/// ADR 0055 plan slice S27, owner decision 24: with a small
/// `outbound_target_per_room`, a device keeps sessions with only a bounded
/// subset of a Space's other members, yet the Space still converges -- an
/// operation a member authors reaches every other member -- because a
/// session already relays every operation both its own sides may see, not
/// only the peer's own (see `sync.rs`'s own module doc). Six accounts
/// (`owner` plus five members) all mutually Space members, each runtime
/// limited to at most 2 outbound sessions per room: with only 5 other
/// members each, no single device can directly reach everyone, so this can
/// only converge through relay for at least one pair -- deterministically,
/// not merely "likely" (`inbound_limit_per_room = 4`: even accepting every
/// inbound dialer on top of its own 2 outbound picks, a device's own total
/// live sessions for the room can never exceed 4, one short of the 5 peers
/// it actually has -- see `ScopedSessionFanout::inbound_limit_per_room`'s
/// own doc for why the same shared count this bounds also covers a
/// device's own outbound sessions).
#[ignore = "needs S27b: channel epoch key grants do not relay, so a member without a session to the issuer cannot decrypt"]
#[tokio::test(start_paused = true)]
async fn bounded_fanout_still_converges_a_message_to_every_member() {
    let fanout = session_runtime::ScopedSessionFanout {
        outbound_target_per_room: 2,
        inbound_limit_per_room: 4,
    };

    let owner = TestAccount::create("s27-bounded-owner").await;
    let member_1 = TestAccount::create("s27-bounded-member-1").await;
    let member_2 = TestAccount::create("s27-bounded-member-2").await;
    let member_3 = TestAccount::create("s27-bounded-member-3").await;
    let member_4 = TestAccount::create("s27-bounded-member-4").await;
    let member_5 = TestAccount::create("s27-bounded-member-5").await;
    let members = [&member_1, &member_2, &member_3, &member_4, &member_5];

    let (room_id, channel_id) = join_space_with_members(&owner, &members, 1_000);

    // Authored before any session exists: this must still reach every
    // member entirely through each runtime's own ordinary catch-up sync,
    // exactly `redeem_invite_joins_the_space_with_pre_join_history`'s own
    // "pre-join history" proof, never a manual import.
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "bounded fanout hello",
            5_000,
        )
        .expect("owner sends text");

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_1_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_1.app),
        member_1.identity,
        Arc::clone(&member_1.device),
        network.dialer(member_1.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_1.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_2_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_2.app),
        member_2.identity,
        Arc::clone(&member_2.device),
        network.dialer(member_2.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_2.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_3_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_3.app),
        member_3.identity,
        Arc::clone(&member_3.device),
        network.dialer(member_3.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_3.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_4_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_4.app),
        member_4.identity,
        Arc::clone(&member_4.device),
        network.dialer(member_4.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_4.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );
    let member_5_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&member_5.app),
        member_5.identity,
        Arc::clone(&member_5.device),
        network.dialer(member_5.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_5.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        fanout,
    );

    wait_for(|| {
        [&member_1, &member_2, &member_3, &member_4, &member_5]
            .iter()
            .all(|member| has_message_text(member, room_id, channel_id, "bounded fanout hello"))
    })
    .await;

    // By the time every member has the message, this graph has run many
    // reconcile passes -- exactly the point at which the outbound cap
    // invariant is worth checking: every runtime, for this room, must hold
    // at most its own configured `outbound_target_per_room` outbound
    // sessions, never more.
    for (label, runtime) in [
        ("owner", &owner_runtime),
        ("member_1", &member_1_runtime),
        ("member_2", &member_2_runtime),
        ("member_3", &member_3_runtime),
        ("member_4", &member_4_runtime),
        ("member_5", &member_5_runtime),
    ] {
        let outbound_count = runtime.outbound_session_count(room_id).await;
        assert!(
            outbound_count <= 2,
            "{label} holds {outbound_count} outbound sessions for the room, more than its own \
             outbound_target_per_room of 2"
        );
    }

    let _ = owner_runtime.shutdown().await;
    let _ = member_1_runtime.shutdown().await;
    let _ = member_2_runtime.shutdown().await;
    let _ = member_3_runtime.shutdown().await;
    let _ = member_4_runtime.shutdown().await;
    let _ = member_5_runtime.shutdown().await;
}

/// ADR 0055 plan slice S27, owner decision 24: a second dialer beyond a
/// room's `inbound_limit_per_room` is refused a typed `BUSY` close instead
/// of a sync session, and does not retry forever against the now-permanently-full
/// peer -- it still converges, through a *different* member. Three accounts:
/// `hub` (`inbound_limit_per_room = 1`, and, just as load-bearing,
/// `outbound_target_per_room = 0` -- purely passive, so it never dials
/// `member_b` itself; without this, `hub`'s own generous default outbound
/// budget would happily dial `member_b` directly, both defeating the point
/// of this test and making `member_b`'s own convergence route ambiguous),
/// `member_a` (dials `hub` first and keeps that one session alive for the
/// rest of the test, permanently occupying `hub`'s one slot) and `member_b`
/// (started only once `member_a`'s own session with `hub` is confirmed
/// live, so `member_b`'s own first attempt at `hub` is deterministically
/// refused, never a race). `member_b` also knows `member_a` as a fellow
/// Space member from the start (`join_space_with_members` registers every
/// pair's authority up front), so its own reconciliation loop has a real
/// second candidate to fall back to rather than only ever retrying `hub`.
#[ignore = "needs S27b: channel epoch key grants do not relay, so a member without a session to the issuer cannot decrypt"]
#[tokio::test(start_paused = true)]
async fn busy_refused_member_still_converges_through_another_member() {
    let hub = TestAccount::create("s27-busy-hub").await;
    let member_a = TestAccount::create("s27-busy-member-a").await;
    let member_b = TestAccount::create("s27-busy-member-b").await;
    let member_a_account = member_a.account_id();

    let (room_id, channel_id) = join_space_with_members(&hub, &[&member_a, &member_b], 1_000);

    let network = MemoryNetwork::new();

    let hub_fanout = session_runtime::ScopedSessionFanout {
        outbound_target_per_room: 0,
        inbound_limit_per_room: 1,
    };
    let hub_runtime = ScopedRoomSessionRuntime::spawn_with_fanout(
        Arc::clone(&hub.app),
        hub.identity,
        Arc::clone(&hub.device),
        network.dialer(hub.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(hub.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        hub_fanout,
    );
    let member_a_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member_a.app),
        member_a.identity,
        Arc::clone(&member_a.device),
        network.dialer(member_a.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_a.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // `member_a` occupies `hub`'s one inbound slot before `member_b` ever
    // starts -- see this test's own doc for why the order matters.
    wait_for_connected_peer(&hub_runtime, room_id, member_a_account).await;

    let member_b_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member_b.app),
        member_b.identity,
        Arc::clone(&member_b.device),
        network.dialer(member_b.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member_b.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    hub.app
        .scoped_rooms()
        .send_text(
            &hub.device,
            room_id,
            channel_id,
            "relayed past a full hub",
            5_000,
        )
        .expect("hub sends text");

    // `member_b` can only ever receive this through `member_a`: `hub` stays
    // permanently full for the rest of the test, so this succeeding at all
    // already proves the relay path, not merely a slow direct dial.
    wait_for(|| has_message_text(&member_b, room_id, channel_id, "relayed past a full hub")).await;

    // `hub`'s own one slot is still held by `member_a`, never `member_b`:
    // the busy refusal never quietly let a later dialer displace the peer
    // already holding it.
    assert_eq!(
        hub_runtime.connected_peers(room_id).await,
        vec![member_a_account],
        "hub's one inbound slot must still be member_a's, never member_b's"
    );

    let _ = hub_runtime.shutdown().await;
    let _ = member_a_runtime.shutdown().await;
    let _ = member_b_runtime.shutdown().await;
}

/// Polls until `runtime` reports a live session with `expected` in
/// `room_id` -- `connected_peers` is itself `async`, so this cannot reuse
/// the plain synchronous [`wait_for`] above; mirrors
/// `scoped_attachment_fetch_tests.rs`'s own `wait_for_connected_peer` for
/// the identical reason, adapted to this file's own paused-clock polling
/// shape (virtual-time sleeps, [`WAIT_FOR_HARD_BOUND`] of virtual time)
/// rather than that file's real-time one.
async fn wait_for_connected_peer(
    runtime: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    expected: AccountId,
) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if runtime.connected_peers(room_id).await.contains(&expected) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "peer never connected within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
