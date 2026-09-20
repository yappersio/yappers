//! In-process tests for ADR 0055 plan slice S11b1: the scoped session sync
//! loop, over `hub_net::scoped_link::MemoryNetwork` with a paused clock. No
//! real network, iroh endpoint bind, or account network runtime is started
//! anywhere in this file. `TestAccount` is trimmed from
//! `scoped_room::tests::TestAccount` to exactly what this file needs
//! (no `restart`), per that module's own doc comment about copying rather
//! than sharing across sibling test modules.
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

use hub_core::{
    bounded::BoundedBytes,
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    message::MessageType,
    room_operation::RoomOperationKind,
    room_scope::RoomScopeKind,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedCloseCode, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedObjectPush,
    },
};
use hub_crypto::{DeviceKeyBundle, MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES, VaultPassword};
use hub_net::{MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener};
use hub_store::LocalIdentity;
use tokio::io::AsyncWriteExt;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, authoring, scoped_session_accept,
    scoped_session_initiate, sync,
};

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Trimmed to exactly what this file's tests use: no `restart`.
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
}

/// Derives a valid Iroh endpoint identity from a byte seed, along with the
/// raw `hub-core` identity `MemoryNetwork` keys endpoints by. Copied from
/// `session_tests.rs`'s own helper of the same name.
fn endpoint_id_from_seed(seed: u8) -> (iroh::EndpointId, hub_core::ids::IrohEndpointId) {
    let secret = iroh::SecretKey::from_bytes(&[seed; 32]);
    let public = secret.public();
    let core_id = hub_core::ids::IrohEndpointId::from_bytes(*public.as_bytes());
    (public, core_id)
}

/// Establishes one connected pair of `ScopedLink`s over `network`: the
/// dialer's own link and the corresponding link the listener accepted.
/// Copied from `session_tests.rs`'s own helper of the same name.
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

fn space_ops(app: &Arc<HubApp>, room_id: RoomId) -> Vec<SignedRoomScopedOperation> {
    authoring::fetch_scope_operations(app.store(), authoring::space_scope(room_id))
        .expect("read space scope operations")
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
        .import_operations(
            room_id,
            space_ops(&owner.app, room_id),
            Vec::new(),
            Vec::new(),
        )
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
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    (room_id, accept_op.unsigned.operation_id)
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
            member_account,
            accept_operation_id,
            true,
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

/// One account's current `CHANNEL_ACCESS_GRANTED` operation id for
/// `subject_account_id`, read back out of `account`'s own folded state.
/// Mirrors `tests.rs`'s own `channel_grant_id` helper.
fn channel_grant_id(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject_account_id: AccountId,
) -> RoomOperationId {
    let state = authoring::fetch_state(
        account.app.store(),
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold space and channel state");
    state
        .channel_access_grant(channel_id, subject_account_id)
        .expect("account holds a channel access grant")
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
    grant_id: RoomOperationId,
) -> (Vec<SignedRoomScopedOperation>, Vec<RoomScopedObjectPush>) {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, grant_id);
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
    page.messages.iter().any(
        |message| matches!(&message.content, ScopedMessageContent::Text(value) if value == text),
    )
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
    let owner = TestAccount::create("s11b1-owner-1");
    let member = TestAccount::create("s11b1-member-1");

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
    let (dialer_link, acceptor_link) = dial_pair(&network, 10, 11).await;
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
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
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

#[tokio::test(start_paused = true)]
async fn live_message_reaches_connected_peer() {
    let owner = TestAccount::create("s11b1-owner-2");
    let member = TestAccount::create("s11b1-member-2");

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_pair(&network, 20, 21).await;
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
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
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
    let owner = TestAccount::create("s11b1-owner-3");
    let member = TestAccount::create("s11b1-member-3");

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let member_core_id = endpoint_id_from_seed(30).1;
    let owner_core_id = endpoint_id_from_seed(31).1;

    let (dialer_link, acceptor_link) = dial_pair(&network, 30, 31).await;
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
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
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
    let (dialer_link, acceptor_link) = dial_pair(&network, 30, 31).await;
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
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner re-accepts after heal"),
    );

    // Exercises the same reconciliation `send_all_heads` runs for the new
    // session's own "on start" round and for every anti-entropy tick;
    // advancing past one full interval proves the periodic path itself
    // never panics or stalls, on top of the convergence `wait_for` checks.
    tokio::time::advance(sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + Duration::from_millis(1)).await;
    wait_for(|| has_message_text(&member, room_id, channel_id, "during partition")).await;

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

#[test]
fn peer_without_channel_access_gets_no_channel_heads() {
    let owner = TestAccount::create("s11b1-owner-4");
    let member = TestAccount::create("s11b1-member-4");
    let member_account = member.account_id();

    let (room_id, _accept_operation_id) = join_space(&owner, &member, 1_000);
    owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_040)
        .expect("create channel");

    let visible = sync::visible_scopes_for_peer(owner.app.store(), room_id, member_account)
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

#[tokio::test(start_paused = true)]
async fn third_inbound_session_is_closed_busy() {
    let owner = TestAccount::create("s11b1-owner-5");
    let room_id = RoomId::from_bytes([77; 32]);

    let network = MemoryNetwork::new();
    let (dialer_link_1, acceptor_link_1) = dial_pair(&network, 50, 49).await;
    let (dialer_link_2, acceptor_link_2) = dial_pair(&network, 51, 49).await;
    let (dialer_link_3, acceptor_link_3) = dial_pair(&network, 52, 49).await;

    let (admission_1, _dialer_1) = tokio::join!(
        sync::accept_inbound_sync_stream(&owner.app, &acceptor_link_1, room_id),
        open_and_reveal(&dialer_link_1),
    );
    let _admission_1 = admission_1.expect("first inbound session admits");

    let (admission_2, _dialer_2) = tokio::join!(
        sync::accept_inbound_sync_stream(&owner.app, &acceptor_link_2, room_id),
        open_and_reveal(&dialer_link_2),
    );
    let _admission_2 = admission_2.expect("second inbound session admits");

    let (admission_3, dialer_3) = tokio::join!(
        sync::accept_inbound_sync_stream(&owner.app, &acceptor_link_3, room_id),
        open_and_reveal(&dialer_link_3),
    );
    // Not a catch-all `{other:?}` panic: the `Ok` side is a raw stream tuple
    // that does not implement `Debug`.
    let third_retry_after_ms = match admission_3 {
        Err(sync::ScopedSyncError::Busy { retry_after_ms }) => retry_after_ms,
        Ok(_) => panic!("expected the third inbound session to be busy, but it was admitted"),
        Err(other) => panic!("expected the third inbound session to be busy, got {other:?}"),
    };
    assert!((250..=5_000).contains(&third_retry_after_ms));

    let (_dialer_send, mut dialer_recv) = dialer_3;
    let close_frame =
        hub_net::read_frame_generic(&mut dialer_recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
            .await
            .expect("read close frame");
    let close: RoomScopedFrame =
        hub_core::codec::decode_canonical_body(close_frame.body()).expect("decode close frame");
    match close.kind {
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => {
            assert_eq!(code, RoomScopedCloseCode::BUSY);
            let retry_after_ms = retry_after_ms.expect("busy close carries retry_after_ms");
            assert!((250..=5_000).contains(&retry_after_ms));
        }
        other => panic!("expected a close frame, got {other:?}"),
    }
}

/// Opens a bidirectional stream on the dialer's own side of `link` and
/// reveals it to the peer's `accept_bi` by finishing the write half --
/// `MemoryNetwork`'s own doc notes a stream is visible to the peer only
/// after the opener's first write (a non-empty write, or a shutdown).
async fn open_and_reveal(
    link: &Arc<dyn ScopedLink>,
) -> (hub_net::ScopedSendStream, hub_net::ScopedRecvStream) {
    let (mut send, recv) = link.open_bi().await.expect("dialer open_bi");
    send.shutdown().await.expect("reveal stream to the peer");
    (send, recv)
}

#[test]
fn unknown_reference_rounds_are_bounded() {
    let owner = TestAccount::create("s11b1-owner-6");
    let importer = TestAccount::create("s11b1-importer-6");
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

    let grant_id = channel_grant_id(&owner, room_id, channel_id, owner_account);
    let writer = authoring::writer_scope(room_id, channel_id, owner_account, grant_id);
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
    // two) is what actually ends the session.
    let mut chase_budget = sync::ChaseBudget::default();
    let missing = sync::process_inbound_ops_push(
        &importer.app,
        room_id,
        vec![second_op],
        Vec::new(),
        Vec::new(),
        &mut chase_budget,
    )
    .expect("round 1 stays pending, not an error");
    assert!(!missing.is_empty());
    assert_eq!(chase_budget.rounds_without_progress(), 1);
    assert_eq!(chase_budget.total_rounds(), 1);

    // Every further round re-chases the exact same still-pending operation
    // out of the room's own bounded pending buffer, supplying nothing new,
    // until the no-progress bound is exceeded.
    for expected_round in 2..=sync::SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS {
        let missing = sync::process_inbound_ops_push(
            &importer.app,
            room_id,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            &mut chase_budget,
        )
        .unwrap_or_else(|error| {
            panic!("round {expected_round} must still be pending, got {error:?}")
        });
        assert!(!missing.is_empty());
        assert_eq!(chase_budget.rounds_without_progress(), expected_round);
        assert_eq!(chase_budget.total_rounds(), expected_round);
    }

    let result = sync::process_inbound_ops_push(
        &importer.app,
        room_id,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        &mut chase_budget,
    );
    assert!(matches!(
        result,
        Err(sync::ScopedSyncError::UnknownReferenceRoundsExceeded)
    ));
}

#[test]
fn duplicate_push_is_idempotent() {
    let owner = TestAccount::create("s11b1-owner-7");
    let member = TestAccount::create("s11b1-member-7");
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

    let grant_id = channel_grant_id(&owner, room_id, channel_id, owner_account);
    // The batch must be self-contained: `writer_lane_payload` alone only
    // covers the writer lane's own `OPENED`/`MESSAGE` operations, but their
    // authority (`authorizing_grant`/`channel_proof`) resolves against the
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
        writer_lane_payload(&owner.app, room_id, channel_id, owner_account, grant_id);
    let mut ops = channel_ops;
    ops.extend(writer_ops);

    // `ops` carries the channel's own `CHANNEL_KEY_EPOCH` announcement
    // alongside `CHANNEL_CREATED`/`CHANNEL_ACCESS_GRANTED`, so the matching
    // epoch key grant owner already sealed to member's device can be pushed
    // in the very same batch -- exactly how `sync::serve_want_ops` attaches
    // one over the real wire (see that module's "Channel epoch key grants").
    let owner_state = authoring::fetch_state(
        owner.app.store(),
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold owner state");
    let epoch_id = derive_channel_key_epoch_id(
        &owner_state
            .channel_key_epoch(channel_id)
            .expect("channel has an epoch")
            .epoch_id_body,
    )
    .expect("derive epoch id");
    let epoch_grant = owner
        .app
        .store()
        .room_scoped_channel_epoch_grant(epoch_id, member.device().device_id())
        .expect("read owner's store")
        .expect("owner sealed member's epoch grant");

    let mut chase_rounds = sync::ChaseBudget::default();
    let first = sync::process_inbound_ops_push(
        &member.app,
        room_id,
        ops.clone(),
        objects.clone(),
        vec![epoch_grant.clone()],
        &mut chase_rounds,
    )
    .expect("first push admits");
    assert!(first.is_empty());
    let second = sync::process_inbound_ops_push(
        &member.app,
        room_id,
        ops,
        objects,
        vec![epoch_grant],
        &mut chase_rounds,
    )
    .expect("duplicate push is idempotent, not an error");
    assert!(second.is_empty());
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
        ScopedMessageContent::Text("hello twice".to_string())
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
/// what must trigger `send_live_admission`'s immediate heads round (see
/// `sync.rs`'s module doc step 6 and `note_visible_scopes_grew`).
#[tokio::test(start_paused = true)]
async fn grant_after_connect_delivers_existing_channel_history_promptly() {
    let owner = TestAccount::create("s16-owner-1");
    let member = TestAccount::create("s16-member-1");
    let member_account = member.account_id();

    let (room_id, accept_operation_id) = join_space(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_040)
        .expect("create channel");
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
    let (dialer_link, acceptor_link) = dial_pair(&network, 70, 71).await;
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
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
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
            member_account,
            accept_operation_id,
            true,
            2_100,
        )
        .expect("grant member channel access on the live session");

    // No `tokio::time::advance` anywhere in this test, past the
    // anti-entropy interval or otherwise -- that is the whole point (see
    // this test's own doc comment). Convergence must come from the S16
    // immediate heads round `send_live_admission` now fires the instant
    // this grant's own admission grows what owner's session judges member
    // may see, never from `sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`'s tick.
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
/// never trigger `send_live_admission`'s immediate heads round. Exercises
/// `note_visible_scopes_grew` directly against a real, already-granted
/// fixture's own `visible_scopes_for_peer` recompute -- the same style
/// `unknown_reference_rounds_are_bounded`/`duplicate_push_is_idempotent`
/// already use for a `sync.rs` internal a real wire round trip cannot
/// easily observe a *negative* about (there is no black-box way to prove
/// an extra `Heads` frame was *not* sent, short of instrumenting the
/// transport).
#[test]
fn ordinary_message_does_not_grow_visible_scopes() {
    let owner = TestAccount::create("s16-owner-3");
    let member = TestAccount::create("s16-member-3");
    let member_account = member.account_id();

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let visible_before = sync::visible_scopes_for_peer(owner.app.store(), room_id, member_account)
        .expect("compute visibility before the ordinary message");
    let mut known = sync::scope_id_set(&visible_before).expect("hash the visible scope set");

    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "ordinary", 1_100)
        .expect("owner sends an ordinary message");

    let visible_after = sync::visible_scopes_for_peer(owner.app.store(), room_id, member_account)
        .expect("compute visibility after the ordinary message");
    let after_ids = sync::scope_id_set(&visible_after).expect("hash the visible scope set");

    assert!(
        !sync::note_visible_scopes_grew(&mut known, &after_ids),
        "an ordinary message must never grow what a peer may see, so it must never trigger \
         the S16 immediate heads round"
    );
}

/// A message whose plaintext sits exactly at `MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES`
/// -- the largest `encrypt_channel_object` will ever accept, and so the
/// largest channel object the store will ever durably hold -- must still
/// reach a live peer and be readable there. Before the wire's own
/// per-object ceiling (`ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES`) was
/// derived from that same plaintext ceiling (plus the identity prefix and
/// content-container framing encryption always adds), this exact object
/// encrypted and committed to the store just fine, but
/// `resolve_object_for_operation`'s `BoundedBytes::new(stored.ciphertext)`
/// then refused it on every push -- ending the session and wedging sync
/// with that peer permanently, since the oversized object never left the
/// store. Mirrors `live_message_reaches_connected_peer`'s own shape.
#[tokio::test(start_paused = true)]
async fn maximum_plaintext_message_reaches_connected_peer() {
    let owner = TestAccount::create("s11b1-owner-8");
    let member = TestAccount::create("s11b1-member-8");

    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_pair(&network, 80, 81).await;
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
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
    );

    // Let the initial (empty) catch-up round settle before authoring
    // anything, so the assertion below is unambiguously about the live
    // push path, never the on-connect exchange.
    settle().await;

    let text = "m".repeat(MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES);
    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, &text, 2_500)
        .expect("owner sends a maximum-plaintext text message");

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
