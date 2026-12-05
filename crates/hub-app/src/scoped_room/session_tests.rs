//! In-process tests for ADR 0055 plan slice S11a: the scoped session
//! handshake and G11 account-authority exchange, over
//! `hub_net::scoped_link::MemoryNetwork` with a paused clock. No real
//! network, iroh endpoint bind, or account network runtime is started
//! anywhere in this file. `TestAccount` and `space_ops` are copied from
//! `scoped_room::tests` (only what this file needs), per that module's own
//! doc comment.

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{DeviceAuthorizedPayload, GovernanceRefs},
    ids::{AccountId, IrohEndpointId, ManifestId, RoomId},
    message::MessageType,
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedCloseCode, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedHello, RoomScopedSessionRole, RoomScopedSessionScopes, RoomScopedTranscript,
    },
    wire::{RoomScopedSessionNonce, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, OsEntropy, RoomScopedSessionExporterSecret, RootVaultSession, VaultPassword,
    VaultRecordKind, sign_room_scoped_proof,
};
use hub_net::{
    AuthenticatedTransportPeer, MemoryNetwork, ScopedDialer, ScopedLink, ScopedLinkClosed,
    ScopedLinkError, ScopedLinkFuture, ScopedListener, ScopedRecvStream, ScopedSendStream,
    read_frame_generic, write_frame_generic,
};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::{LocalIdentity, VaultKey};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use tokio::io::AsyncRead;

use crate::{
    HubApp, InitialVaultProtector, UnlockedLocalDevice,
    pairing_authorization::load_current_governance,
};

use super::session::{SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT, union_current_manifest};
use super::{
    ScopedSessionError, ScopedSessionVisibility, authoring, scoped_session_accept,
    scoped_session_initiate,
};

mod authority_budget_tests;
mod authority_contract_tests;
mod authority_exchange_tests;

const TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

struct DelayedFirstRead {
    inner: ScopedRecvStream,
    delay: Pin<Box<tokio::time::Sleep>>,
}

impl AsyncRead for DelayedFirstRead {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        std::task::ready!(self.delay.as_mut().poll(cx));
        self.inner.as_mut().poll_read(cx, buffer)
    }
}

struct DelayedAcceptReadLink {
    inner: Arc<dyn ScopedLink>,
    read_delay: Duration,
}

impl ScopedLink for DelayedAcceptReadLink {
    fn remote(&self) -> AuthenticatedTransportPeer {
        self.inner.remote()
    }

    fn export_secret(&self, label: &[u8], context: &[u8]) -> Result<[u8; 32], ScopedLinkError> {
        self.inner.export_secret(label, context)
    }

    fn open_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        self.inner.open_bi()
    }

    fn accept_bi(
        &self,
    ) -> ScopedLinkFuture<'_, Result<(ScopedSendStream, ScopedRecvStream), ScopedLinkError>> {
        Box::pin(async move {
            let (send, recv) = self.inner.accept_bi().await?;
            // The first stream is accepted now; only reading its bytes waits afterward.
            let recv: ScopedRecvStream = Box::pin(DelayedFirstRead {
                inner: recv,
                delay: Box::pin(tokio::time::sleep(self.read_delay)),
            });
            Ok((send, recv))
        })
    }

    fn close(&self, code: u32, reason: &[u8]) {
        self.inner.close(code, reason);
    }

    fn closed(&self) -> ScopedLinkFuture<'_, ScopedLinkClosed> {
        self.inner.closed()
    }
}

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. `restart` closes and reopens it from the same directory to
/// simulate a process restart. Copied from `scoped_room::tests::TestAccount`.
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

    /// The iroh endpoint this device's manifest entry names.
    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }

    /// Closes this account's `HubApp` and reopens it from the same
    /// directory, exactly like a process restart. The process-local
    /// `ScopedRoomRuntime` registry is recreated empty; only durable state
    /// survives.
    fn restart(self, now_ms: u64) -> Self {
        let TestAccount {
            dir,
            password,
            app,
            unlocked,
            ..
        } = self;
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

/// Derives a valid Iroh endpoint identity from a byte seed, along with the
/// raw `hub-core` identity `MemoryNetwork` keys endpoints by. Mirrors
/// `hub-net/tests/scoped_link.rs`'s own helper.
fn endpoint_id_from_seed(seed: u8) -> (iroh::EndpointId, hub_core::ids::IrohEndpointId) {
    let secret = iroh::SecretKey::from_bytes(&[seed; 32]);
    let public = secret.public();
    let core_id = hub_core::ids::IrohEndpointId::from_bytes(*public.as_bytes());
    (public, core_id)
}

/// Establishes one connected pair of `ScopedLink`s over `network`: the
/// dialer's own link and the corresponding link the listener accepted.
async fn dial_pair(
    network: &MemoryNetwork,
    dialer_seed: u8,
    listener_seed: u8,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let (_, listener_id) = endpoint_id_from_seed(listener_seed);
    let (_, dialer_id) = endpoint_id_from_seed(dialer_seed);
    dial_between(network, dialer_id, listener_id).await
}

/// [`dial_pair`] between two given endpoints, such as the ones two devices'
/// manifest entries name.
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

/// A structurally valid `RoomScopedHello` requesting only the room's
/// `SPACE_GOVERNANCE` scope, built directly from public carriers so a test
/// can drive a raw (non-`scoped_session_*`) peer. `nonce_byte` only needs to
/// be distinct within one transcript.
fn test_hello(
    room_id: RoomId,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    manifest_id: ManifestId,
    nonce_byte: u8,
    now_ms: u64,
) -> RoomScopedHello {
    let scope = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    RoomScopedHello {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id,
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        manifest_id,
        device_signing_public_key: device.signing_key().public_key(),
        requested_scopes: RoomScopedSessionScopes::new(vec![scope]).expect("bound test scopes"),
        nonce: RoomScopedSessionNonce::from_bytes([nonce_byte; 32]),
        issued_at_ms: now_ms,
        expires_at_ms: now_ms + 20_000,
    }
}

#[tokio::test(start_paused = true)]
async fn member_handshake_exchanges_and_persists_authorities() {
    let owner = TestAccount::create("s11a-owner-1");
    let member = TestAccount::create("s11a-member-1");
    let owner_account = owner.account_id();
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "S11a Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;

    // Bootstrap cross-account trust for the invite/join dance itself (S6/S10
    // machinery this slice does not change); the session handshake under
    // test is what durably persists authority afterward, independent of
    // this process-local registration.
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
        .invite(owner.device(), room_id, member_account, 1_010)
        .expect("invite member");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert_eq!(report.admitted, vec![accept_op.unsigned.operation_id]);

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;

    let (initiate_result, accept_result) = tokio::join!(
        scoped_session_initiate(&member.app, dialer_link, room_id, member.device(), 2_000),
        scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000),
    );

    let initiator_session = initiate_result.expect("member initiates scoped session");
    let acceptor_session = accept_result.expect("owner accepts scoped session");

    assert_eq!(acceptor_session.visibility, ScopedSessionVisibility::Member);
    assert_eq!(acceptor_session.peer_account_id, member_account);
    assert_eq!(acceptor_session.peer_device_id, member.device().device_id());
    assert_eq!(
        acceptor_session.local_role,
        RoomScopedSessionRole::RESPONDER
    );
    assert_eq!(initiator_session.peer_account_id, owner_account);
    assert_eq!(initiator_session.peer_device_id, owner.device().device_id());
    assert_eq!(
        initiator_session.local_role,
        RoomScopedSessionRole::INITIATOR
    );

    // The handshake durably persisted each side's authority into the
    // other's peer-governance store (G11), independent of the process-local
    // registry bootstrap above.
    let owner_view_of_member = owner
        .app
        .store()
        .peer_governance()
        .snapshot(owner_account, member_account)
        .expect("read owner's durable view of member")
        .expect("owner durably learned member's governance");
    assert!(!owner_view_of_member.operations.is_empty());

    let member_view_of_owner = member
        .app
        .store()
        .peer_governance()
        .snapshot(member_account, owner_account)
        .expect("read member's durable view of owner")
        .expect("member durably learned owner's governance");
    assert!(!member_view_of_owner.operations.is_empty());
}

#[tokio::test(start_paused = true)]
async fn peer_authority_resolves_after_restart() {
    let owner = TestAccount::create("s11a-owner-2");
    let member = TestAccount::create("s11a-member-2");
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "S11a Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_005)
        .expect("create channel");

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
        .invite(owner.device(), room_id, member_account, 1_010)
        .expect("invite member");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .expect("member accepts invite");
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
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
            1_040,
        )
        .expect("grant member channel access");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (initiate_result, accept_result) = tokio::join!(
        scoped_session_initiate(&member.app, dialer_link, room_id, member.device(), 2_000),
        scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000),
    );
    initiate_result.expect("member initiates scoped session");
    accept_result.expect("owner accepts scoped session");

    // Restarting drops `owner`'s process-local `ScopedRoomRuntime` registry;
    // only durably persisted peer authority can make the send below work.
    let owner = owner.restart(3_000);

    owner
        .app
        .scoped_rooms()
        .send_text(owner.device(), room_id, channel_id, "after restart", 3_010)
        .expect(
            "owner resolves member's durably persisted authority for the \
             message key grant after restart, with no registered fallback",
        );
}

/// TH-35: a member's device key opening a session from an iroh endpoint its
/// manifest entry does not name is refused, as an unauthorized peer is; the
/// same key from its own endpoint is accepted.
#[tokio::test(start_paused = true)]
async fn a_device_key_from_a_foreign_endpoint_is_refused() {
    let owner = TestAccount::create("th35-owner");
    let member = TestAccount::create("th35-member");
    let member_account = member.account_id();
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "TH-35 Space", 1_000)
        .expect("create space")
        .room_id;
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
        .invite(owner.device(), room_id, member_account, 1_010)
        .expect("invite member");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, 1_020)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, 1_030)
        .expect("member accepts invite");
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op], Vec::new())
        .expect("owner imports acceptance");

    let network = MemoryNetwork::new();
    let (_, foreign) = endpoint_id_from_seed(0x35);
    let (dialer_link, acceptor_link) = dial_between(&network, foreign, owner.endpoint_id()).await;
    let (_, accept_result) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            Arc::clone(&dialer_link),
            room_id,
            member.device(),
            2_000
        ),
        scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000),
    );
    assert!(
        matches!(accept_result, Err(ScopedSessionError::Unauthorized)),
        "{accept_result:?}"
    );

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (initiate_result, accept_result) = tokio::join!(
        scoped_session_initiate(&member.app, dialer_link, room_id, member.device(), 2_000),
        scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000),
    );
    initiate_result.expect("the member's own endpoint initiates");
    assert_eq!(
        accept_result
            .expect("the member's own endpoint is accepted")
            .visibility,
        ScopedSessionVisibility::Member
    );
}

/// Review G3-04: an account that never joined a known invite-only Space
/// completes the handshake classified for the governance catch-up alone, and
/// so does one dialing for a Space this device does not know: the handshake
/// shows a stranger nothing of which Spaces this device is in.
#[tokio::test(start_paused = true)]
async fn non_member_and_unknown_room_both_reach_only_the_catch_up() {
    let owner = TestAccount::create("s11a-owner-3");
    let outsider = TestAccount::create("s11a-outsider-3");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "S11a Space", 1_000)
        .expect("create space");

    for room_id in [space.room_id, RoomId::from_bytes([0x5c; 32])] {
        let network = MemoryNetwork::new();
        let (dialer_link, acceptor_link) =
            dial_between(&network, outsider.endpoint_id(), owner.endpoint_id()).await;
        let (initiate_result, accept_result) = tokio::join!(
            scoped_session_initiate(
                &outsider.app,
                Arc::clone(&dialer_link),
                room_id,
                outsider.device(),
                2_000
            ),
            scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000),
        );
        initiate_result.expect("the outsider's handshake completes");
        assert_eq!(
            accept_result
                .expect("the outsider is classified")
                .visibility,
            ScopedSessionVisibility::CatchUp
        );
    }
}

/// NW-1 and NW-16: a stranger's Hello for a room this device does not know, repeated with a
/// fresh random room id each time, leaves neither a governance slot nor a copy of the local
/// account's authority behind per room id.
#[tokio::test(start_paused = true)]
async fn a_strangers_hellos_for_unknown_rooms_leave_nothing_behind_per_room() {
    let owner = TestAccount::create("nw1-owner");
    let outsider = TestAccount::create("nw1-outsider");
    let local = owner.app.scoped_rooms().local_account_id().unwrap();
    let before = super::governance::rooms_tracked(&owner.app);
    let mut rooms = Vec::new();
    for marker in 0..64_u8 {
        let network = MemoryNetwork::new();
        let (dialer_link, acceptor_link) =
            dial_between(&network, outsider.endpoint_id(), owner.endpoint_id()).await;
        let room_id = RoomId::from_bytes([marker.wrapping_add(0x80); 32]);
        rooms.push(room_id);
        let (initiated, accepted) = tokio::join!(
            scoped_session_initiate(
                &outsider.app,
                Arc::clone(&dialer_link),
                room_id,
                outsider.device(),
                2_000
            ),
            scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000),
        );
        initiated.expect("the outsider's handshake completes");
        assert_eq!(
            accepted.expect("the outsider is classified").visibility,
            ScopedSessionVisibility::CatchUp
        );
    }
    assert_eq!(
        super::governance::rooms_tracked(&owner.app),
        before,
        "no governance slot kept per unknown room"
    );
    let cache = owner.app.scoped_room_runtime.authority_cache();
    let kept = rooms
        .iter()
        .filter(|room| cache.holds(**room, local))
        .count();
    assert_eq!(
        kept, 0,
        "{kept} copies of the local authority kept for unknown rooms"
    );
}

#[tokio::test(start_paused = true)]
async fn inbound_without_stream_is_closed_by_whole_handshake_deadline() {
    let owner = TestAccount::create("batch-cr02-no-stream");
    let network = MemoryNetwork::new();
    let (dialer, accepted) = dial_pair(&network, 97, 98).await;
    let started = tokio::time::Instant::now();
    let now_ms = super::session_runtime::current_time_ms().unwrap();
    let result = scoped_session_accept(&owner.app, accepted, owner.device(), now_ms).await;
    assert!(matches!(
        result,
        Err(ScopedSessionError::Frame(
            hub_net::GenericFrameIoError::ReadTimeout
        ))
    ));
    assert_eq!(
        started.elapsed(),
        super::session::SCOPED_SESSION_ACCEPT_DEADLINE
    );
    let closed = tokio::time::timeout(TEST_TIMEOUT, dialer.closed())
        .await
        .unwrap();
    assert_eq!(closed.code, u32::from(RoomScopedCloseCode::PROTOCOL.code()));
}

#[tokio::test(start_paused = true)]
async fn unknown_inbound_without_stream_closes_at_the_five_second_first_stream_deadline() {
    let owner = TestAccount::create("batch-a3-short-first-stream");
    let network = MemoryNetwork::new();
    let (dialer, accepted) = dial_pair(&network, 101, 102).await;
    let started = tokio::time::Instant::now();
    let result = super::session::scoped_session_accept_with_first_stream_deadline(
        &owner.app,
        accepted,
        owner.device(),
        super::session_runtime::current_time_ms().unwrap(),
        Duration::from_secs(5),
    )
    .await;
    assert!(matches!(
        result,
        Err(ScopedSessionError::Frame(
            hub_net::GenericFrameIoError::ReadTimeout
        ))
    ));
    assert_eq!(started.elapsed(), Duration::from_secs(5));
    assert_eq!(
        dialer.closed().await.code,
        u32::from(RoomScopedCloseCode::PROTOCOL.code())
    );
}

/// R03: an unknown transport must deliver its whole Hello within the five
/// seconds; opening the stream and sending one byte no longer buys the
/// ordinary Hello read budget.
#[tokio::test(start_paused = true)]
async fn unknown_inbound_trickling_its_hello_closes_at_the_five_second_deadline() {
    use tokio::io::AsyncWriteExt;

    let owner = TestAccount::create("batch-r03-trickled-hello");
    let network = MemoryNetwork::new();
    let (dialer, accepted) = dial_pair(&network, 105, 106).await;
    let (mut send, recv) = dialer.open_bi().await.unwrap();
    send.write_all(&[0]).await.unwrap();
    send.flush().await.unwrap();
    let started = tokio::time::Instant::now();
    let result = super::session::scoped_session_accept_with_first_stream_deadline(
        &owner.app,
        accepted,
        owner.device(),
        super::session_runtime::current_time_ms().unwrap(),
        Duration::from_secs(5),
    )
    .await;
    assert!(matches!(
        result,
        Err(ScopedSessionError::Frame(
            hub_net::GenericFrameIoError::ReadTimeout
        ))
    ));
    assert_eq!(started.elapsed(), Duration::from_secs(5));
    assert_eq!(
        dialer.closed().await.code,
        u32::from(RoomScopedCloseCode::PROTOCOL.code())
    );
    drop((send, recv));
}

#[tokio::test(start_paused = true)]
async fn a_hello_completed_within_five_seconds_is_accepted_after_a_late_first_stream() {
    let owner = TestAccount::create("batch-a3-late-hello-owner");
    let member = TestAccount::create("batch-a3-late-hello-member");
    let base = super::session_runtime::current_time_ms().unwrap();
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "First-stream budget", base)
        .unwrap()
        .room_id;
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
        .invite(owner.device(), room_id, member.account_id(), base + 10)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .unwrap();
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base + 20)
        .unwrap();
    let accepted = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base + 30)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accepted], Vec::new())
        .unwrap();
    let network = MemoryNetwork::new();
    let (dialer, accepted) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let delayed: Arc<dyn ScopedLink> = Arc::new(DelayedAcceptReadLink {
        inner: accepted,
        read_delay: Duration::from_millis(500),
    });
    let started = tokio::time::Instant::now();
    let initiate = async {
        tokio::time::sleep(Duration::from_secs(4)).await;
        scoped_session_initiate(&member.app, dialer, room_id, member.device(), base + 100).await
    };
    let accept = super::session::scoped_session_accept_with_first_stream_deadline(
        &owner.app,
        delayed,
        owner.device(),
        base + 100,
        Duration::from_secs(5),
    );
    let (initiated, accepted) = tokio::join!(initiate, accept);
    initiated.expect("the member completes the genuine signed authority handshake");
    let accepted = accepted.expect("a Hello read inside the five seconds completes the handshake");
    assert_eq!(accepted.visibility, ScopedSessionVisibility::Member);
    assert_eq!(accepted.peer_account_id, member.account_id());
    assert_eq!(started.elapsed(), Duration::from_millis(4_500));
}

#[tokio::test(start_paused = true)]
async fn cancelling_an_inbound_handshake_closes_its_transport() {
    let owner = TestAccount::create("batch-cr02-cancel-accept");
    let network = MemoryNetwork::new();
    let (dialer, accepted) = dial_pair(&network, 99, 100).await;
    let result = tokio::time::timeout(
        std::time::Duration::from_millis(1),
        scoped_session_accept(
            &owner.app,
            accepted,
            owner.device(),
            super::session_runtime::current_time_ms().unwrap(),
        ),
    )
    .await;
    assert!(result.is_err());
    let closed = tokio::time::timeout(TEST_TIMEOUT, dialer.closed())
        .await
        .unwrap();
    assert_eq!(closed.code, u32::from(RoomScopedCloseCode::PROTOCOL.code()));
}

#[tokio::test(start_paused = true)]
async fn forged_proof_is_rejected() {
    let owner = TestAccount::create("s11a-owner-4");
    let attacker = TestAccount::create("s11a-attacker-4");
    let attacker_account = attacker.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "S11a Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;

    // Make the attacker a genuine member so the rejection below is provably
    // about the forged proof, not visibility (G12).
    attacker.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner.app.scoped_rooms().register_account_authority(
        attacker
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("attacker local authority"),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, attacker_account, 1_010)
        .expect("invite attacker");
    attacker
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops(&owner.app, room_id), Vec::new())
        .expect("attacker imports space ops");
    let request = attacker
        .app
        .scoped_rooms()
        .request_join(attacker.device(), &ticket, 1_020)
        .expect("build join request");
    let accept_op = attacker
        .app
        .scoped_rooms()
        .accept_join(attacker.device(), &ticket, request, 1_030)
        .expect("attacker accepts invite");
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op], Vec::new())
        .expect("owner imports acceptance");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_pair(&network, 40, 41).await;

    let attacker_manifest_id = attacker
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("attacker local authority")
        .current_manifest()
        .manifest_id;

    let accept_future = scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000);
    let attacker_future = async {
        let (mut send, mut recv) = dialer_link.open_bi().await.expect("attacker open_bi");
        let attacker_hello = test_hello(
            room_id,
            attacker.device(),
            attacker_account,
            attacker_manifest_id,
            50,
            2_000,
        );
        write_frame_generic(
            &mut send,
            MessageType::RoomScoped,
            &encode_canonical_body(&attacker_hello).expect("encode forged hello"),
            TEST_TIMEOUT,
        )
        .await
        .expect("write forged hello");

        let owner_hello_frame =
            read_frame_generic(&mut recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
                .await
                .expect("read owner hello");
        let owner_hello: RoomScopedHello =
            decode_canonical_body(owner_hello_frame.body()).expect("decode owner hello");

        let transcript = RoomScopedTranscript {
            version: WireVersion::new(),
            initiator: attacker_hello,
            responder: owner_hello,
        };
        // Signed by the attacker's own genuine device (so the Hello/proof
        // device binding is self-consistent), but bound to an exporter
        // secret unrelated to this link's real exported secret.
        let wrong_exporter =
            RoomScopedSessionExporterSecret::try_from_bytes([99; 32]).expect("wrong exporter");
        let forged_proof = sign_room_scoped_proof(
            attacker.device(),
            &transcript,
            RoomScopedSessionRole::INITIATOR,
            &wrong_exporter,
        )
        .expect("sign forged proof");
        write_frame_generic(
            &mut send,
            MessageType::RoomScoped,
            &encode_canonical_body(&forged_proof).expect("encode forged proof"),
            TEST_TIMEOUT,
        )
        .await
        .expect("write forged proof");

        let close_frame = read_frame_generic(&mut recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
            .await
            .expect("read close frame");
        decode_canonical_body::<RoomScopedFrame>(close_frame.body()).expect("decode close frame")
    };

    let (accept_result, close_frame) = tokio::join!(accept_future, attacker_future);
    assert!(matches!(
        accept_result,
        Err(ScopedSessionError::Unauthorized)
    ));
    assert!(matches!(
        close_frame.kind,
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms: None,
        } if code == RoomScopedCloseCode::UNAUTHORIZED
    ));
}

#[tokio::test(start_paused = true)]
async fn version_mismatch_closes_with_version() {
    let owner = TestAccount::create("s11a-owner-5");
    let attacker = TestAccount::create("s11a-attacker-5");

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "S11a Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_pair(&network, 50, 51).await;

    let attacker_manifest_id = attacker
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .expect("attacker local authority")
        .current_manifest()
        .manifest_id;

    let accept_future = scoped_session_accept(&owner.app, acceptor_link, owner.device(), 2_000);
    let attacker_future = async {
        let (mut send, mut recv) = dialer_link.open_bi().await.expect("attacker open_bi");
        let hello = test_hello(
            room_id,
            attacker.device(),
            attacker.account_id(),
            attacker_manifest_id,
            60,
            2_000,
        );
        let mut encoded = encode_canonical_body(&hello).expect("encode hello");
        // `version` is the first field of every carrier in this module; see
        // `hub-core`'s own `frame_rejects_version_mismatch` test for the same
        // byte-0 convention.
        encoded[0] = 2;
        write_frame_generic(&mut send, MessageType::RoomScoped, &encoded, TEST_TIMEOUT)
            .await
            .expect("write malformed hello");

        let close_frame = read_frame_generic(&mut recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
            .await
            .expect("read close frame");
        decode_canonical_body::<RoomScopedFrame>(close_frame.body()).expect("decode close frame")
    };

    let (accept_result, close_frame) = tokio::join!(accept_future, attacker_future);
    assert!(matches!(
        accept_result,
        Err(ScopedSessionError::VersionMismatch)
    ));
    assert!(matches!(
        close_frame.kind,
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms: None,
        } if code == RoomScopedCloseCode::VERSION
    ));
}

#[tokio::test(start_paused = true)]
async fn handshake_read_timeout_is_bounded() {
    let initiator_account = TestAccount::create("s11a-initiator-6");
    let space = initiator_account
        .app
        .scoped_rooms()
        .create_space(initiator_account.device(), "S11a Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) = dial_pair(&network, 60, 61).await;

    // The peer accepts the stream but never writes a Hello back, so the
    // initiator's read genuinely blocks on missing bytes rather than
    // observing an immediate EOF.
    let held_peer = tokio::spawn(async move {
        let (send, recv) = acceptor_link.accept_bi().await.expect("peer accept_bi");
        let _kept = (send, recv, acceptor_link);
        std::future::pending::<()>().await;
    });

    let started = tokio::time::Instant::now();
    let result = scoped_session_initiate(
        &initiator_account.app,
        dialer_link,
        room_id,
        initiator_account.device(),
        2_000,
    )
    .await;
    let elapsed = started.elapsed();

    assert!(
        matches!(result, Err(ScopedSessionError::Frame(_))),
        "expected a typed frame-read timeout, got {result:?}"
    );
    assert!(
        elapsed >= SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT,
        "expected the paused clock to auto-advance past the read timeout, elapsed {elapsed:?}"
    );

    held_peer.abort();
}

/// Unlocks `account`'s root vault with its own test password.
fn unlock_root(account: &TestAccount) -> RootVaultSession {
    account
        .app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account.account_id(), VaultRecordKind::Root),
            &VaultPassword::new(&account.password),
            0,
        )
        .expect("unlock root vault")
}

/// Authorizes `device` as another active device of `account`, the root
/// operation a completed pairing appends, and rebuilds the account view.
fn authorize_device(account: &TestAccount, device: &DeviceKeyBundle) {
    let account_id = account.account_id();
    let store = account.app.store();
    let current = load_current_governance(store, account_id).expect("load governance");
    let reduction = current.complete().reduction();
    let payload = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id: IrohEndpointId::from_bytes([70; 32]),
    };
    let highest = reduction
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .expect("accepted governance");
    let parents = GovernanceRefs::new(current.frontier().to_vec()).expect("governance parents");
    let root = unlock_root(account);
    let authorization = root
        .root()
        .authorize_device_payload(payload, parents, highest + 1)
        .expect("authorize device");
    root.lock();
    let mut operations = current.operations().to_vec();
    operations.push(authorization.clone());
    let updated = validate_complete_governance(account_id, &operations).expect("governance");
    let manifest = updated
        .authority_snapshot()
        .expect("authority snapshot")
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, &operations)
        .expect("validate manifest");
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .expect("validated manifest");
    store
        .append_governance_with_manifest(&authorization, current.frontier(), &validated)
        .expect("append authorization");
    account
        .app
        .rebuild_account(account_id, &[])
        .expect("rebuild account");
    account
        .app
        .rebuild_account_view(account_id)
        .expect("rebuild account view");
}

/// Whether `device` is an active device of the union's current manifest.
fn stands_in_union(
    stored: Option<&AcceptedRoomAccountAuthority>,
    presented: &AcceptedRoomAccountAuthority,
    device: &DeviceKeyBundle,
) -> bool {
    union_current_manifest(stored, presented)
        .expect("the union reduces")
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| entry.device_id == device.device_id())
}

/// ADR 0055 plan slice S37b, owner decision 64: a peer presenting its
/// account's governance from before a device's revocation cannot pass that
/// device off as active to a device that knows the revocation, while a
/// device that knows less takes the presented governance.
#[test]
fn union_of_stored_and_presented_governance_refuses_a_revoked_device() {
    let owner = TestAccount::create("s37b-union-owner");
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "S37b Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;
    let use_cases = owner.app.scoped_rooms();
    let before = use_cases
        .local_account_authority(room_id)
        .expect("authority before the second device");

    let added = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("generate a device");
    authorize_device(&owner, &added);
    let with_added = use_cases
        .local_account_authority(room_id)
        .expect("authority with the second device");

    let prepared = owner
        .app
        .devices()
        .prepare_revoke(added.device_id(), added.generation())
        .expect("prepare the revoke");
    owner
        .app
        .devices()
        .commit_revoke(unlock_root(&owner), prepared)
        .expect("commit the revoke");
    let after = use_cases
        .local_account_authority(room_id)
        .expect("authority after the revoke");

    assert!(stands_in_union(None, &with_added, &added));
    assert!(stands_in_union(Some(&*before), &with_added, &added));
    assert!(!stands_in_union(Some(&*after), &with_added, &added));
    assert!(stands_in_union(Some(&*after), &with_added, owner.device()));
}

/// One root-signed governance operation of `account`: `device` authorized,
/// after `parents`, at `height`. What a pairing appends, signed here without
/// being stored, so two diverging branches of one account can be built.
fn signed_authorization(
    account: &TestAccount,
    device: &DeviceKeyBundle,
    parents: Vec<hub_core::ids::GovernanceOpId>,
    height: u64,
    endpoint_marker: u8,
) -> hub_core::governance::GovernanceEnvelope {
    let payload = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
    };
    let root = unlock_root(account);
    let authorization = root
        .root()
        .authorize_device_payload(
            payload,
            GovernanceRefs::new(parents).expect("governance parents"),
            height,
        )
        .expect("authorize device");
    root.lock();
    authorization
}

/// `account`'s accepted authority for `room_id` over exactly `operations`,
/// in the canonical order an evidence set requires: by operation id.
fn branch_authority(
    account: &TestAccount,
    room_id: RoomId,
    mut operations: Vec<hub_core::governance::GovernanceEnvelope>,
) -> AcceptedRoomAccountAuthority {
    operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let account_id = account.account_id();
    let manifest = validate_complete_governance(account_id, &operations)
        .expect("the branch reduces")
        .authority_snapshot()
        .expect("authority snapshot")
        .manifest()
        .clone();
    let commitment =
        hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &manifest,
            &operations,
        )
        .expect("commitment");
    AcceptedRoomAccountAuthority::new(room_id, account_id, commitment, operations, Vec::new())
        .expect("accepted branch authority")
}

/// ADR 0055 plan slice S37b, owner decision 64: when the governance this
/// device holds for an account and the governance a peer presents diverge
/// -- each holds an operation the other lacks -- the handshake checks the
/// peer device against their union, merged and reduced again: a device only
/// the presented branch authorized stands, and one only the stored branch
/// revoked does not, whichever branch the peer presents.
#[test]
fn union_of_diverging_closures_merges_both_branches() {
    let owner = TestAccount::create("s37b-diverging-owner");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "S37b Space", 1_000)
        .expect("create space")
        .room_id;
    let current =
        load_current_governance(owner.app.store(), owner.account_id()).expect("governance");
    let base = current.operations().to_vec();
    let frontier = current.frontier().to_vec();
    let highest = current
        .complete()
        .reduction()
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .expect("accepted governance");

    // Both branches fork from the account's frontier.
    let stored_device = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("generate a device");
    let presented_device = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("generate a device");
    let stored_add =
        signed_authorization(&owner, &stored_device, frontier.clone(), highest + 1, 71);
    let presented_add = signed_authorization(&owner, &presented_device, frontier, highest + 1, 72);
    let root = unlock_root(&owner);
    let stored_revoke = root
        .root()
        .revoke_device(
            stored_device.device_id(),
            stored_device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![stored_add.unsigned.governance_op_id])
                .expect("governance parents"),
            highest + 2,
        )
        .expect("revoke the stored branch's device");
    root.lock();

    let mut stored_operations = base.clone();
    stored_operations.push(stored_add.clone());
    let stored_before_revoke = branch_authority(&owner, room_id, stored_operations.clone());
    stored_operations.push(stored_revoke);
    let stored = branch_authority(&owner, room_id, stored_operations);
    let mut presented_operations = base;
    presented_operations.push(presented_add);
    let presented = branch_authority(&owner, room_id, presented_operations);

    // Neither closure holds the other.
    assert!(!stands_in_union(None, &presented, &stored_device));
    assert!(stands_in_union(
        Some(&stored_before_revoke),
        &presented,
        &stored_device
    ));
    assert!(stands_in_union(
        Some(&stored_before_revoke),
        &presented,
        &presented_device
    ));
    assert!(stands_in_union(
        Some(&stored),
        &presented,
        &presented_device
    ));
    assert!(stands_in_union(Some(&stored), &presented, owner.device()));
    assert!(!stands_in_union(Some(&stored), &presented, &stored_device));
    assert!(!stands_in_union(Some(&presented), &stored, &stored_device));
    assert!(stands_in_union(
        Some(&presented),
        &stored,
        &presented_device
    ));
}
