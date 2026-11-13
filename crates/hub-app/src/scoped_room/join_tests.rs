//! In-process tests for ADR 0055 plan slice S11b2: the invitee join
//! exchange over a scoped session, over `hub_net::scoped_link::MemoryNetwork`
//! with a paused clock. No real network, iroh endpoint bind, or account
//! network runtime is started anywhere in this file. `TestAccount` is
//! trimmed from `scoped_room::tests::TestAccount` to exactly what this file
//! needs, per that module's own doc comment about copying rather than
//! sharing across sibling test modules -- matching `sync_tests.rs`'s own
//! copy.
//!
//! Unlike `sync_tests.rs`'s `join_space` helper (which bootstraps
//! membership directly through the S6/S10 in-process authoring/import path,
//! deliberately bypassing the network so that module's own sync-loop tests
//! are unambiguous), every test here drives the *real* S11a handshake
//! (`scoped_session_initiate`/`scoped_session_accept`) and then the S11b2
//! join exchange under test (`join::establish_and_join_scoped_session`):
//! the invited account never imports or registers anything about the room
//! before dialing in with only its out-of-band invite ticket, exactly the
//! first-time-joiner scenario this slice exists to cover.

use std::{sync::Arc, time::Duration};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::encode_canonical_body,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    message::MessageType,
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, default_room_target_invite_expiry},
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedCloseCode, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedWantOpsList,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, ScopedSessionVisibility, authoring, governance,
    index, join, scoped_session_accept, scoped_session_initiate,
};

const TEST_TIMEOUT: Duration = Duration::from_secs(5);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Trimmed to exactly what this file's tests use. Unlike this
/// struct's own pre-S23c2a shape, `device` is an owned `Arc<DeviceKeyBundle>`
/// rather than a borrow through `UnlockedLocalDevice`: ADR 0055 plan slice
/// S23c2a's `join::establish_and_join_scoped_session` must move a device
/// into the session task it spawns, and `DeviceKeyBundle` has no `Clone`, so
/// an `Arc` -- obtained the same way `session_runtime_tests.rs`'s own
/// `TestAccount` already does, by binding one throwaway `LocalOnly` endpoint
/// purely to move the device out of its vault session -- is the only way to
/// share it. `.device()` keeps returning a bare `&DeviceKeyBundle` for
/// every other call site here that only ever needs to borrow it.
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

    fn device(&self) -> &DeviceKeyBundle {
        &self.device
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    /// The iroh endpoint this device's manifest entry names (TH-35).
    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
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

/// Hard ceiling embedded in [`wait_for`] itself (virtual time). Mirrors
/// `sync_tests.rs`'s own constant of the same name and purpose.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// Polls `condition`, sleeping between checks under a paused clock. See
/// `sync_tests.rs`'s own `wait_for` doc for why this sleeps rather than
/// yields.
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

/// Owner creates a Space, a channel, opens its own writer lane and sends
/// one message -- all before the invitee even exists to the room -- then
/// issues an out-of-band invite ticket for `member_account`. Returns the
/// room, channel and ticket; `member` itself imports and registers
/// nothing, exactly the first-time-joiner starting point this slice's join
/// exchange must handle on its own.
fn owner_creates_space_with_history_and_invites(
    owner: &TestAccount,
    member_account: AccountId,
    base_ms: u64,
) -> (RoomId, RoomChannelId, super::ScopedInviteTicket) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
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
    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "before you joined",
            base_ms + 30,
        )
        .expect("owner sends text before the invite");
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, base_ms + 40)
        .expect("invite member");
    (room_id, channel_id, ticket)
}

#[tokio::test(start_paused = true)]
async fn joined_member_continues_in_the_same_session() {
    let owner = TestAccount::create("s11b2-owner-2").await;
    let member = TestAccount::create("s11b2-member-2").await;
    let member_account = member.account_id();

    let (room_id, channel_id, ticket) =
        owner_creates_space_with_history_and_invites(&owner, member_account, 1_000);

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
    let member_session = init.expect("member initiates the handshake");
    let owner_session = acc.expect("owner accepts the handshake");
    assert_eq!(member_session.visibility, ScopedSessionVisibility::Invitee);
    assert_eq!(owner_session.visibility, ScopedSessionVisibility::Invitee);

    let (member_result, owner_result) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&member.app),
            dialer_link,
            member_session,
            Arc::clone(&member.device),
            Some(&ticket),
            2_100,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            acceptor_link,
            owner_session,
            Arc::clone(&owner.device),
            None,
            2_100,
        ),
    );
    let member_handle = member_result.expect("member joins over the session");
    let owner_handle = owner_result.expect("owner admits the join");

    tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| has_message_text(&member, room_id, channel_id, "before you joined")),
    )
    .await
    .expect("member converged on pre-existing history within 30 virtual seconds");
    let member_state =
        governance::state(&member.app, room_id).expect("member reads its own Space's governance");
    assert!(
        member_state.is_member(member_account),
        "member's own store must consider it a Space member after joining"
    );

    // A live message sent *after* the join, over the exact same session
    // (no reconnect anywhere in this test): must arrive through the same
    // live-push path S11b1 already proves, never a fresh handshake/join.
    owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "after you joined",
            2_500,
        )
        .expect("owner sends a live message");
    wait_for(|| has_message_text(&member, room_id, channel_id, "after you joined")).await;

    let _ = member_handle.stop().await;
    let _ = owner_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn expired_invite_join_is_refused() {
    let owner = TestAccount::create("s11b2-owner-3").await;
    let member = TestAccount::create("s11b2-member-3").await;
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .expect("invite member");
    let expires_at_ms =
        default_room_target_invite_expiry(1_010).expect("default invite expiry fits");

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
    let member_session = init.expect("member initiates the handshake");
    let owner_session = acc.expect("owner accepts the handshake");
    // The invite is still open as of the handshake's own clock: only the
    // later join-phase `now_ms` below is past its expiry, so this is
    // exercising the join exchange's own expiry check, not the handshake's
    // separate (and already-tested) visibility gate.
    assert_eq!(owner_session.visibility, ScopedSessionVisibility::Invitee);

    let join_now_ms = expires_at_ms + 1;
    let (member_result, owner_result) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&member.app),
            dialer_link,
            member_session,
            Arc::clone(&member.device),
            Some(&ticket),
            join_now_ms,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            acceptor_link,
            owner_session,
            Arc::clone(&owner.device),
            None,
            join_now_ms,
        ),
    );

    let owner_error = owner_result.expect_err("owner refuses an expired invite");
    assert!(
        matches!(owner_error, join::ScopedJoinError::Unauthorized),
        "expected Unauthorized, got {owner_error:?}"
    );
    let member_error = member_result.expect_err("member observes the owner's refusal");
    match member_error {
        join::ScopedJoinError::ClosedByPeer { code, .. } => {
            assert_eq!(code, RoomScopedCloseCode::UNAUTHORIZED.code());
        }
        other => panic!("expected ClosedByPeer(UNAUTHORIZED), got {other:?}"),
    }

    let state =
        governance::state(&owner.app, room_id).expect("owner reads its own Space's governance");
    assert!(
        !state.is_member(member_account),
        "nothing must be admitted for a refused join"
    );
}

/// ADR 0055 plan slice S19: `join.rs`'s own `validate_join_request` already
/// refused a cancelled invite before this slice added any way to cancel
/// one; this exercises that existing refusal now that
/// `ScopedRoomUseCases::cancel_invite` can actually produce a cancelled
/// invite. Mirrors `expired_invite_join_is_refused` above exactly, swapping
/// "wait past expiry" for "cancel before dialing in" -- both trip the same
/// `if` in `validate_join_request`, just a different one of its
/// conditions.
#[tokio::test(start_paused = true)]
async fn cancelled_invite_join_is_refused() {
    let owner = TestAccount::create("s19-owner-1").await;
    let member = TestAccount::create("s19-member-1").await;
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
        .expect("invite member");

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
    let member_session = init.expect("member initiates the handshake");
    let owner_session = acc.expect("owner accepts the handshake");
    assert_eq!(owner_session.visibility, ScopedSessionVisibility::Invitee);

    // Cancelled only now, between the handshake and the join exchange, and
    // that ordering is forced rather than chosen: `has_active_invite` --
    // the handshake's own visibility gate -- already treats a cancelled
    // invite as no invite, so cancelling any earlier leaves the dial the
    // governance catch-up alone and the join exchange is never reached at all
    // (which `cancelled_invite_is_refused_before_the_join_exchange` covers).
    // Unlike expiry, which the sibling test above stages purely by moving
    // the join phase's own `now_ms` past it, cancellation is state and not
    // time, so there is no clock that makes it visible to one phase and not
    // the other. What this proves is therefore worth more than the ordering
    // costs: the join exchange re-checks the invite itself rather than
    // trusting the handshake that admitted the dial, which is exactly the
    // race a real cancellation lands in.
    owner
        .app
        .scoped_rooms()
        .cancel_invite(
            owner.device(),
            room_id,
            ticket.invite_operation.unsigned.operation_id,
            2_050,
        )
        .expect("owner cancels the invite while the member is mid-join");

    let (member_result, owner_result) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&member.app),
            dialer_link,
            member_session,
            Arc::clone(&member.device),
            Some(&ticket),
            2_100,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            acceptor_link,
            owner_session,
            Arc::clone(&owner.device),
            None,
            2_100,
        ),
    );

    let owner_error = owner_result.expect_err("owner refuses a cancelled invite");
    assert!(
        matches!(owner_error, join::ScopedJoinError::Unauthorized),
        "expected Unauthorized, got {owner_error:?}"
    );
    let member_error = member_result.expect_err("member observes the owner's refusal");
    match member_error {
        join::ScopedJoinError::ClosedByPeer { code, .. } => {
            assert_eq!(code, RoomScopedCloseCode::UNAUTHORIZED.code());
        }
        other => panic!("expected ClosedByPeer(UNAUTHORIZED), got {other:?}"),
    }

    let state =
        governance::state(&owner.app, room_id).expect("owner reads its own Space's governance");
    assert!(
        !state.is_member(member_account),
        "nothing must be admitted for a refused join"
    );
}

/// ADR 0055 plan slice S19: a cancelled invite is refused before any join
/// exchange runs, unlike the mid-join race
/// [`cancelled_invite_join_is_refused`] exercises, because
/// `session::active_invite_operation`, the acceptor's own visibility gate,
/// counts an invite that an admitted `TARGET_INVITE_CANCELLED` resolved as
/// no invite at all. Since review G3-04 the account, never joined, passes the
/// handshake of the invite-only Space for the governance catch-up alone, so
/// its join request is closed `UNAUTHORIZED` right after it, admitting nothing.
#[tokio::test(start_paused = true)]
async fn cancelled_invite_is_refused_before_the_join_exchange() {
    let owner = TestAccount::create("s19-owner-2").await;
    let member = TestAccount::create("s19-member-2").await;
    let member_account = member.account_id();

    let (room_id, _channel_id, ticket) =
        owner_creates_space_with_history_and_invites(&owner, member_account, 1_000);
    owner
        .app
        .scoped_rooms()
        .cancel_invite(
            owner.device(),
            room_id,
            ticket.invite_operation.unsigned.operation_id,
            1_050,
        )
        .expect("owner cancels the invite before the member ever dials in");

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
    let member_session = init.expect("member initiates the handshake");
    let owner_session = acc.expect("owner accepts the handshake for the catch-up alone");
    assert_eq!(owner_session.visibility, ScopedSessionVisibility::CatchUp);

    let (member_result, owner_result) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&member.app),
            dialer_link,
            member_session,
            Arc::clone(&member.device),
            Some(&ticket),
            2_100,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            acceptor_link,
            owner_session,
            Arc::clone(&owner.device),
            None,
            2_100,
        ),
    );
    let owner_error = owner_result.expect_err("owner refuses a dial backed by a cancelled invite");
    assert!(
        matches!(owner_error, join::ScopedJoinError::Unauthorized),
        "expected Unauthorized, got {owner_error:?}"
    );
    let member_error = member_result.expect_err("member observes the owner's refusal");
    match member_error {
        join::ScopedJoinError::ClosedByPeer { code, .. } => {
            assert_eq!(code, RoomScopedCloseCode::UNAUTHORIZED.code());
        }
        other => panic!("expected ClosedByPeer(UNAUTHORIZED), got {other:?}"),
    }
    assert!(
        !governance::state(&owner.app, room_id)
            .expect("owner reads its own Space's governance")
            .is_member(member_account),
        "nothing must be admitted for a refused join"
    );
}

#[tokio::test(start_paused = true)]
async fn invitee_cannot_send_ops_before_joining() {
    let owner = TestAccount::create("s11b2-owner-4").await;
    let member = TestAccount::create("s11b2-member-4").await;
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space");
    let room_id = space.room_id;
    owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, 1_010)
        .expect("invite member");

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
    let _ = init.expect("member initiates the handshake");
    let owner_session = acc.expect("owner accepts the handshake");
    assert_eq!(owner_session.visibility, ScopedSessionVisibility::Invitee);

    // The real driver defers ordinary sync without supplying local Space data.
    // A genuine non-member never becomes a member merely by asking for an operation.
    let (owner_result, _) = tokio::join!(
        join::establish_and_join_scoped_session_outcome(
            Arc::clone(&owner.app),
            acceptor_link,
            owner_session,
            Arc::clone(&owner.device),
            None,
            2_100,
        ),
        async move {
            let (mut member_send, mut member_recv) = dialer_link
                .open_bi()
                .await
                .expect("member opens the second stream");
            let bogus = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::WantOps {
                    operation_ids: RoomScopedWantOpsList::new(vec![RoomOperationId::from_bytes(
                        [9; 32],
                    )])
                    .expect("one bounded operation id"),
                },
            };
            let body = encode_canonical_body(&bogus).expect("encode bogus frame");
            hub_net::write_frame_generic(
                &mut member_send,
                MessageType::RoomScoped,
                &body,
                TEST_TIMEOUT,
            )
            .await
            .expect("write bogus frame");
            let raw = hub_net::read_frame_generic(
                &mut member_recv,
                &[MessageType::RoomScoped],
                Duration::from_secs(20),
            )
            .await
            .unwrap();
            let frame: RoomScopedFrame =
                hub_core::codec::decode_canonical_body(raw.body()).unwrap();
            assert!(matches!(
                frame.kind,
                RoomScopedFrameKind::Close {
                    code: RoomScopedCloseCode::BUSY,
                    retry_after_ms: Some(5_000)
                }
            ));
            tokio::io::AsyncWriteExt::shutdown(&mut member_send)
                .await
                .unwrap();
        },
    );

    assert!(matches!(
        owner_result,
        Ok(join::ScopedJoinLinkAnswer::Ended {
            retry_after_ms: Some(5_000)
        })
    ));
    assert!(
        !governance::state(&owner.app, room_id)
            .unwrap()
            .is_member(member_account)
    );
}

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, and requires nothing to be rejected: an in-process
/// stand-in for a member that already synced it. Copied from
/// `roles_tests.rs`.
fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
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
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// ADR 0055 plan slice S34d: a join through an issuer whose role gives it
/// `invite` without `manage_channels` completes. The issuer grants the new
/// member no channel -- the open channel's grant to everyone already gives
/// it access -- and seals the channel's current epoch to the new member's
/// devices, which needs access alone; the new member then reads the
/// channel's history from the issuer.
#[tokio::test(start_paused = true)]
async fn issuer_with_invite_but_not_manage_channels_completes_a_join() {
    let owner = TestAccount::create("s34d-join-owner").await;
    let greeter = TestAccount::create("s34d-join-greeter").await;
    let joiner = TestAccount::create("s34d-join-joiner").await;
    let owner_account = owner.account_id();
    let greeter_account = greeter.account_id();
    let joiner_account = joiner.account_id();
    let (room_id, channel_id, greeter_ticket) =
        owner_creates_space_with_history_and_invites(&owner, greeter_account, 1_000);

    // The greeter joins in process and receives, from the owner, a role
    // giving it `invite` alone, the channel's current epoch and its history.
    let owner_rooms = owner.app.scoped_rooms();
    let greeter_rooms = greeter.app.scoped_rooms();
    greeter_rooms.register_account_authority(
        owner_rooms
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner_rooms.register_account_authority(
        greeter_rooms
            .local_account_authority(room_id)
            .expect("greeter local authority"),
    );
    let space_scope = authoring::space_scope(room_id);
    import_scope(&owner, &greeter, room_id, space_scope);
    let request = greeter_rooms
        .request_join(greeter.device(), &greeter_ticket, 1_050)
        .expect("build the greeter's join request");
    let acceptance = greeter_rooms
        .accept_join(greeter.device(), &greeter_ticket, request, 1_060)
        .expect("the greeter accepts its invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("owner imports the greeter's acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    let greeters = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Greeters",
            RoomPermissions::INVITE,
            Default::default(),
            1_100,
        )
        .expect("define the greeters' role");
    owner_rooms
        .assign_role(owner.device(), room_id, greeters, greeter_account, 1_110)
        .expect("assign it to the greeter");
    owner_rooms
        .seal_open_channels(owner.device(), room_id, greeter_account, 1_120)
        .expect("seal the channel's key to the greeter");
    let channel_scope = authoring::channel_scope(room_id, channel_id);
    let owner_membership = governance::state(&owner.app, room_id)
        .expect("read the owner's governance")
        .membership(owner_account)
        .expect("the owner is a member");
    let owner_lane = authoring::writer_scope(room_id, channel_id, owner_account, owner_membership);
    for scope in [space_scope, channel_scope, owner_lane] {
        import_scope(&owner, &greeter, room_id, scope);
    }
    let greeter_permission = governance::state(&greeter.app, room_id)
        .expect("read the greeter's governance")
        .permission_of(greeter_account)
        .expect("the greeter is a member");
    assert!(greeter_permission.contains(RoomPermissions::INVITE));
    assert!(!greeter_permission.contains(RoomPermissions::MANAGE_CHANNELS));

    let ticket = greeter_rooms
        .invite(greeter.device(), room_id, joiner_account, 1_200)
        .expect("the greeter invites the joiner");
    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, joiner.endpoint_id(), greeter.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &joiner.app,
            dialer_link.clone(),
            room_id,
            joiner.device(),
            2_000
        ),
        scoped_session_accept(&greeter.app, acceptor_link.clone(), greeter.device(), 2_000),
    );
    let joiner_session = init.expect("joiner initiates the handshake");
    let greeter_session = acc.expect("greeter accepts the handshake");
    let (joiner_result, greeter_result) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&joiner.app),
            dialer_link,
            joiner_session,
            Arc::clone(&joiner.device),
            Some(&ticket),
            2_100,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&greeter.app),
            acceptor_link,
            greeter_session,
            Arc::clone(&greeter.device),
            None,
            2_100,
        ),
    );
    let joiner_handle = joiner_result.expect("joiner joins over the session");
    let greeter_handle = greeter_result.expect("the greeter completes the join");

    let greeter_channel =
        governance::state(&greeter.app, room_id).expect("read the greeter's governance");
    let epoch = greeter_channel
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id;
    assert!(
        index::counted_key_grants(greeter.app.store(), &greeter_channel, epoch, None)
            .expect("read the greeter's sealed keys")
            .iter()
            .any(|counted| counted.target_account_id == joiner_account),
        "the greeter seals the channel's current epoch to the joiner"
    );
    let granted_to_joiner = greeter_channel
        .live_access_grants(channel_id)
        .into_values()
        .any(|(grantee, _)| match grantee {
            RoomChannelAccessGrantee::Member { account_id, .. } => account_id == joiner_account,
            _ => false,
        });
    assert!(
        !granted_to_joiner,
        "the greeter grants the joiner no channel"
    );

    tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| has_message_text(&joiner, room_id, channel_id, "before you joined")),
    )
    .await
    .expect("joiner read the channel's history within 30 virtual seconds");

    let _ = joiner_handle.stop().await;
    let _ = greeter_handle.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_ticket_issued_before_full_is_refused_before_acceptance_import() {
    let owner = TestAccount::create("mc3-ticket-full-owner").await;
    let member = TestAccount::create("mc3-ticket-full-member").await;
    let (room_id, _, ticket) =
        owner_creates_space_with_history_and_invites(&owner, member.account_id(), 1_000);
    owner.app.scoped_rooms().set_member_cap_for_test(1);
    let network = MemoryNetwork::new();
    let (dialer, acceptor) =
        dial_between(&network, member.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(&member.app, dialer.clone(), room_id, member.device(), 2_000),
        scoped_session_accept(&owner.app, acceptor.clone(), owner.device(), 2_000)
    );
    let init = init.unwrap();
    let acc = acc.unwrap();
    let result = tokio::time::timeout(TEST_TIMEOUT, async {
        tokio::join!(
            join::establish_and_join_scoped_session(
                Arc::clone(&member.app),
                dialer,
                init,
                Arc::clone(&member.device),
                Some(&ticket),
                2_100
            ),
            join::establish_and_join_scoped_session(
                Arc::clone(&owner.app),
                acceptor,
                acc,
                Arc::clone(&owner.device),
                None,
                2_100
            )
        )
    })
    .await
    .expect("full ticket refusal must not wait for establishment timeout");
    assert!(
        matches!(
            result.1,
            Err(join::ScopedJoinError::App(
                super::ScopedRoomError::Rejected(hub_room::ScopedRejectReason::SpaceFull)
            ))
        ),
        "issuer refusal: {:?}",
        result.1
    );
    assert!(result.0.is_err());
    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(state.member_count(), 1);
    assert!(!state.is_member(member.account_id()));
}

/// The key-seal groups `owner`'s writer lane in `channel_id` holds for `target`.
fn seals_for(
    owner: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    target: AccountId,
) -> usize {
    let membership = governance::state(&owner.app, room_id)
        .expect("read the owner's governance")
        .channel_lane_basis(channel_id, owner.account_id())
        .expect("the owner holds channel access");
    let lane = authoring::writer_scope(room_id, channel_id, owner.account_id(), membership);
    authoring::fetch_scope_operations(owner.app.store(), lane)
        .expect("read the owner's writer lane")
        .iter()
        .filter_map(|op| {
            hub_core::room_scoped_writer::decode_room_scoped_writer_keys_sealed_v2(op).ok()
        })
        .flat_map(|sealed| sealed.groups.into_inner())
        .filter(|group| group.target_account_id == target)
        .count()
}

/// M17: the issuer commits a join acceptance and stops before the join's key seals commit --
/// a crash between the two commits. The acceptance's own write left the seals owed, and the
/// maintenance pass the next start runs pays them and clears the debt.
#[tokio::test(start_paused = true)]
async fn a_crash_between_the_join_commits_leaves_the_seals_owed_until_the_next_start() {
    let owner = TestAccount::create("m17-owner").await;
    let joiner = TestAccount::create("m17-joiner").await;
    let joiner_account = joiner.account_id();
    let (room_id, channel_id, ticket) =
        owner_creates_space_with_history_and_invites(&owner, joiner_account, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let joiner_rooms = joiner.app.scoped_rooms();
    joiner_rooms.register_account_authority(
        owner_rooms
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner_rooms.register_account_authority(
        joiner_rooms
            .local_account_authority(room_id)
            .expect("joiner local authority"),
    );
    import_scope(&owner, &joiner, room_id, authoring::space_scope(room_id));
    let request = joiner_rooms
        .request_join(joiner.device(), &ticket, 1_050)
        .expect("build the join request");
    let acceptance = joiner_rooms
        .accept_join(joiner.device(), &ticket, request, 1_060)
        .expect("the joiner accepts its invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    // The issuer's first commit, as `join::finish_ticket_join_inner` makes it; the crash comes
    // before `seal_join`.
    let report = owner_rooms
        .admit_batch_with_arrival(
            room_id,
            vec![acceptance],
            Vec::new(),
            super::admission::ScopedArrival::JoinAcceptance {
                origin: joiner_account,
            },
        )
        .expect("the issuer admits the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    assert!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .is_member(joiner_account)
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_owes_join_seals(room_id, joiner_account)
            .unwrap(),
        "the acceptance's write records the debt"
    );
    assert_eq!(seals_for(&owner, room_id, channel_id, joiner_account), 0);

    super::maintenance::pass(&owner.app, owner.device());

    assert!(
        !owner
            .app
            .store()
            .room_scoped_owes_join_seals(room_id, joiner_account)
            .unwrap()
    );
    assert!(seals_for(&owner, room_id, channel_id, joiner_account) > 0);
    // Paid once: another pass seals nothing more.
    let paid = seals_for(&owner, room_id, channel_id, joiner_account);
    super::maintenance::pass(&owner.app, owner.device());
    assert_eq!(seals_for(&owner, room_id, channel_id, joiner_account), paid);
}

/// The issuer side of a join whose acceptance committed and whose seals did not (M17): a crash
/// between the two commits. Answers the owner, the room and the admitted joiner.
async fn crashed_join_fixture(label: &str) -> (TestAccount, RoomId, AccountId) {
    let owner = TestAccount::create(&format!("{label}-owner")).await;
    let joiner = TestAccount::create(&format!("{label}-joiner")).await;
    let joiner_account = joiner.account_id();
    let (room_id, _channel_id, ticket) =
        owner_creates_space_with_history_and_invites(&owner, joiner_account, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let joiner_rooms = joiner.app.scoped_rooms();
    joiner_rooms.register_account_authority(
        owner_rooms
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    owner_rooms.register_account_authority(
        joiner_rooms
            .local_account_authority(room_id)
            .expect("joiner local authority"),
    );
    import_scope(&owner, &joiner, room_id, authoring::space_scope(room_id));
    let request = joiner_rooms
        .request_join(joiner.device(), &ticket, 1_050)
        .expect("build the join request");
    let acceptance = joiner_rooms
        .accept_join(joiner.device(), &ticket, request, 1_060)
        .expect("the joiner accepts its invite");
    owner_rooms
        .admit_batch_with_arrival(
            room_id,
            vec![acceptance],
            Vec::new(),
            super::admission::ScopedArrival::JoinAcceptance {
                origin: joiner_account,
            },
        )
        .expect("the issuer admits the acceptance");
    (owner, room_id, joiner_account)
}

/// T5/S5: an owed seal row that cannot be paid leaves after its tenth definitive failed try, so
/// it never holds the page (16 rows blocked the rest before).
#[tokio::test(start_paused = true)]
async fn an_unpayable_owed_seal_row_is_dropped_after_ten_definitive_failures() {
    let (owner, room_id, joiner_account) = crashed_join_fixture("t5").await;
    let store = owner.app.store();
    assert!(
        store
            .room_scoped_owes_join_seals(room_id, joiner_account)
            .unwrap()
    );
    let now_ms = hub_core::time::unix_now_ms_saturating();
    for _ in 1..hub_store::MAX_OWED_JOIN_SEAL_FAILURES {
        assert!(
            !store
                .record_room_scoped_owed_join_seal_failure(room_id, joiner_account, true, now_ms)
                .unwrap()
        );
    }
    assert!(
        store
            .room_scoped_owes_join_seals(room_id, joiner_account)
            .unwrap(),
        "nine definitive failures leave the debt"
    );
    assert!(
        store
            .record_room_scoped_owed_join_seal_failure(room_id, joiner_account, true, now_ms)
            .unwrap(),
        "the tenth definitive failure drops it"
    );
    assert!(
        !store
            .room_scoped_owes_join_seals(room_id, joiner_account)
            .unwrap()
    );
}

/// S5: only a definitive failure counts toward the drop, so a debt survives twenty transient
/// governance or store errors.
#[tokio::test(start_paused = true)]
async fn an_owed_seal_debt_survives_twenty_transient_failures() {
    let (owner, room_id, joiner_account) = crashed_join_fixture("s5").await;
    let store = owner.app.store();
    let now_ms = hub_core::time::unix_now_ms_saturating();
    for attempt in 0..20 {
        assert!(
            !store
                .record_room_scoped_owed_join_seal_failure(
                    room_id,
                    joiner_account,
                    false,
                    now_ms + attempt,
                )
                .unwrap()
        );
    }
    assert!(
        store
            .room_scoped_owes_join_seals(room_id, joiner_account)
            .unwrap(),
        "transient failures never drop the debt"
    );
    assert!(
        !store
            .room_scoped_owed_join_seal_due(room_id, joiner_account, now_ms + 20)
            .unwrap(),
        "the next try waits out the backoff"
    );
}
