//! In-process tests for ADR 0055 plan slice S25b2, owner decision 23:
//! approval joins' session half, over `hub_net::scoped_link::MemoryNetwork`
//! with a paused clock. Every test here runs two full
//! [`ScopedRoomSessionRuntime`]s with no manual session call anywhere --
//! mirroring `session_runtime_tests.rs`'s own
//! `redeem_invite_joins_the_space_with_pre_join_history`, per that file's
//! own doc comment about why: S15/S25b2 alike need the redeeming side's
//! runtime to genuinely self-schedule the dial from a cold start ("holds
//! nothing but a link"), never a hand-driven acceptor.
//!
//! `TestAccount`/`wait_for`/`settle`/`has_message_text`/`test_now_ms` are
//! trimmed, adapted copies of `session_runtime_tests.rs`'s own helpers of
//! the same name, per that module's own doc comment about copying rather
//! than sharing across sibling test modules.

use std::{sync::Arc, time::Duration};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId},
    room_scoped_control::RoomScopedJoinPolicy,
    room_scoped_session::{ROOM_SCOPED_SESSION_ALPN, RoomScopedCloseCode},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedListener};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, ScopedJoinLink};

use super::{
    ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError, ScopedMessageContent,
    ScopedMessagePageRequest, ScopedRoomSessionRuntime, ScopedSessionError, authoring, governance,
};

const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Copied from `session_runtime_tests.rs`'s own `TestAccount`.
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
        // `DeviceKeyBundle` deliberately has no `Clone`; binding is the only
        // way to move this account's already-established device out of its
        // vault session as an owned value -- see
        // `session_runtime_tests.rs`'s own `TestAccount::create` doc.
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

fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// A dialable hint naming `id` at one loopback address -- what
/// `AccountNetworkRuntime::create_scoped_join_link` reads from its own live
/// endpoint (ADR 0055 plan slice S17b). Copied from
/// `session_runtime_tests.rs`: `MemoryNetwork` routes by endpoint id alone
/// and never reads the address.
fn loopback_endpoint_hint(id: hub_core::ids::IrohEndpointId) -> super::ScopedEndpointHint {
    let loopback = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 4_433));
    let address = hub_net::endpoint_addr_from_id(id)
        .expect("an account's endpoint id is a valid key")
        .with_ip_addr(loopback);
    super::ScopedEndpointHint::from_endpoint_addr(&address).expect("a loopback hint")
}

/// Polls `condition` every 10 virtual ms (auto-advancing the paused clock as
/// needed) until it becomes true, bounded by [`WAIT_FOR_HARD_BOUND`] of
/// virtual time. Copied from `session_runtime_tests.rs`'s own helper.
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
/// to settle, without advancing the clock. Copied from
/// `session_runtime_tests.rs`'s own helper.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

fn has_message_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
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

/// Creates a Space, a channel and one pre-join message as `owner`, sets the
/// Space's join policy, and builds a join link naming `owner`'s own
/// endpoint ([`loopback_endpoint_hint`]) -- unlike `session_runtime_tests.rs`'s own
/// `owner_creates_space_with_history_and_invite`, the requester's account is
/// never named anywhere here: a join link carries no target account at all
/// (ADR 0055 plan slice S25b1's own `ScopedJoinLink` doc), which is exactly
/// what lets the very same link be redeemed by whichever account dials in.
fn owner_creates_space_with_history_and_join_link(
    owner: &TestAccount,
    policy: RoomScopedJoinPolicy,
    base_ms: u64,
) -> (RoomId, RoomChannelId, ScopedJoinLink) {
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
        .expect("owner sends text before the link is ever used");
    owner
        .app
        .scoped_rooms()
        .set_join_policy(&owner.device, room_id, policy, base_ms + 40)
        .expect("owner sets the join policy");
    let link = owner
        .app
        .scoped_rooms()
        .create_join_link(room_id, loopback_endpoint_hint(owner.endpoint_id()))
        .expect("owner builds a join link");
    (room_id, channel_id, link)
}

fn spawn_runtime(account: &TestAccount, network: &MemoryNetwork) -> ScopedRoomSessionRuntime {
    ScopedRoomSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    )
}

/// Requirement 1: under `APPROVAL`, a first redemption is stored (never
/// joined), the owner sees it in `pending_join_requests` with its own
/// self-asserted name and trimmed note, approving it lets a *second* redemption of the exact
/// same link join, and the newly joined requester reads the channel's
/// pre-join history.
#[tokio::test(start_paused = true)]
async fn approval_policy_stores_then_joins_after_the_owner_approves() {
    let base = test_now_ms();
    let owner = TestAccount::create("s25b2-owner-1").await;
    let requester = TestAccount::create("s25b2-requester-1").await;
    let requester_account = requester.account_id();

    let (room_id, channel_id, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);

    let first = requester_runtime
        .redeem_join_link(
            link.clone(),
            Some("Ada".to_owned()),
            Some("  Grace sent me.\nSee you there  ".to_owned()),
        )
        .await
        .expect("the first redemption succeeds");
    assert_eq!(first, ScopedJoinLinkRedemption::RequestPending(room_id));

    wait_for(|| {
        !owner
            .app
            .scoped_rooms()
            .pending_join_requests(room_id)
            .unwrap_or_default()
            .is_empty()
    })
    .await;
    let pending = owner
        .app
        .scoped_rooms()
        .pending_join_requests(room_id)
        .expect("owner reads its pending requests");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].requester_account_id, requester_account);
    assert_eq!(pending[0].display_name.as_deref(), Some("Ada"));
    assert_eq!(
        pending[0].note.as_deref(),
        Some("Grace sent me.\nSee you there")
    );
    // R-SYNC-6: a requester's handshake stores none of its governance.
    assert!(
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner.account_id(), requester_account)
            .expect("owner reads its peer governance")
            .is_none(),
        "a requester's handshake must persist nothing"
    );

    owner
        .app
        .scoped_rooms()
        .approve_join_request(&owner.device, room_id, requester_account, base + 1_000)
        .expect("owner approves the pending request");

    let second = requester_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect("the second redemption succeeds");
    assert_eq!(second, ScopedJoinLinkRedemption::Joined(room_id));

    wait_for(|| has_message_text(&requester, room_id, channel_id, "before you joined")).await;

    let requester_state = governance::state(&requester.app, room_id)
        .expect("requester reads its own Space's governance");
    assert!(
        requester_state.is_member(requester_account),
        "requester's own store must consider it a Space member after joining"
    );
    // R-SYNC-6: admitting the join stored the new member's governance.
    assert!(
        owner
            .app
            .store()
            .peer_governance()
            .snapshot(owner.account_id(), requester_account)
            .expect("owner reads its peer governance")
            .is_some(),
        "an admitted joiner's governance must be stored"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// Requirement 2: under `OPEN`, one redemption joins immediately and the
/// channel's pre-join history arrives, with no approval step at all.
#[tokio::test(start_paused = true)]
async fn open_policy_joins_on_the_first_redemption() {
    let base = test_now_ms();
    let owner = TestAccount::create("s25b2-owner-2").await;
    let requester = TestAccount::create("s25b2-requester-2").await;

    let (room_id, channel_id, link) =
        owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, base);

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);

    let outcome = requester_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect("the redemption succeeds");
    assert_eq!(outcome, ScopedJoinLinkRedemption::Joined(room_id));

    wait_for(|| has_message_text(&requester, room_id, channel_id, "before you joined")).await;

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// Requirement 3: a link whose Space has since switched back to
/// `INVITE_ONLY` (owner decision 23: "switching the policy back to
/// invite-only disables every link at once") is refused at the handshake
/// itself -- the same typed `UNAUTHORIZED` close every other non-member,
/// non-invitee dial already gets -- and nothing is stored on the owner's
/// side.
#[tokio::test(start_paused = true)]
async fn invite_only_policy_refuses_at_the_handshake_and_stores_nothing() {
    let base = test_now_ms();
    let owner = TestAccount::create("s25b2-owner-3").await;
    let requester = TestAccount::create("s25b2-requester-3").await;

    let (room_id, _channel_id, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            &owner.device,
            room_id,
            RoomScopedJoinPolicy::INVITE_ONLY,
            base + 50,
        )
        .expect("owner switches back to invite-only before the link is ever redeemed");

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);

    let error = requester_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect_err("an invite-only policy refuses the dial");
    assert!(
        matches!(
            error,
            ScopedJoinLinkRedemptionError::HandshakeFailed(ScopedSessionError::ClosedByPeer {
                code,
                ..
            }) if code == RoomScopedCloseCode::UNAUTHORIZED.code()
        ),
        "expected a handshake UNAUTHORIZED refusal, got {error:?}"
    );

    assert!(
        owner
            .app
            .scoped_rooms()
            .pending_join_requests(room_id)
            .expect("owner reads its pending requests")
            .is_empty(),
        "a refusal at the handshake must never store a request"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// Requirement 4: after a pending request, the owner denying it empties the
/// list, and a fresh redemption of the same link is pending again (a denial
/// is not remembered as a standing refusal -- the requester may simply ask
/// again).
#[tokio::test(start_paused = true)]
async fn owner_denies_a_pending_request_and_a_new_redemption_is_pending_again() {
    let base = test_now_ms();
    let owner = TestAccount::create("s25b2-owner-4").await;
    let requester = TestAccount::create("s25b2-requester-4").await;
    let requester_account = requester.account_id();

    let (room_id, _channel_id, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);

    let first = requester_runtime
        .redeem_join_link(link.clone(), None, None)
        .await
        .expect("the first redemption succeeds");
    assert_eq!(first, ScopedJoinLinkRedemption::RequestPending(room_id));
    wait_for(|| {
        !owner
            .app
            .scoped_rooms()
            .pending_join_requests(room_id)
            .unwrap_or_default()
            .is_empty()
    })
    .await;

    let denied = owner
        .app
        .scoped_rooms()
        .deny_join_request(room_id, requester_account)
        .expect("owner denies the pending request");
    assert!(denied);
    assert!(
        owner
            .app
            .scoped_rooms()
            .pending_join_requests(room_id)
            .expect("owner reads its pending requests")
            .is_empty()
    );

    let second = requester_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect("the second redemption succeeds");
    assert_eq!(second, ScopedJoinLinkRedemption::RequestPending(room_id));
    wait_for(|| {
        !owner
            .app
            .scoped_rooms()
            .pending_join_requests(room_id)
            .unwrap_or_default()
            .is_empty()
    })
    .await;

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// Requirement 5: a `Requester` session sees nothing (ADR 0055 plan slice
/// S25b2's own "A requester sees nothing" rule) -- after a `RequestPending`
/// redemption, the requester's own store knows no Space-scope operation at
/// all, proving the ordinary sync loop never ran for it and no Space
/// governance was ever pushed to a non-member.
#[tokio::test(start_paused = true)]
async fn requester_store_admits_no_space_operation_before_approval() {
    let base = test_now_ms();
    let owner = TestAccount::create("s25b2-owner-5").await;
    let requester = TestAccount::create("s25b2-requester-5").await;

    let (room_id, _channel_id, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);

    let outcome = requester_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect("the redemption succeeds");
    assert_eq!(outcome, ScopedJoinLinkRedemption::RequestPending(room_id));
    settle().await;

    let operations =
        authoring::fetch_scope_operations(requester.app.store(), authoring::space_scope(room_id))
            .expect("requester store read succeeds");
    assert!(
        operations.is_empty(),
        "a requester session must never receive any Space operation before approval, got \
         {operations:?}"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn join_refused_full_ends_without_wait() {
    let base = test_now_ms();
    let owner = TestAccount::create("mc3-link-full-owner").await;
    let requester = TestAccount::create("mc3-link-full-requester").await;
    let (room_id, _, link) =
        owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, base);
    // The link predates the capacity change, so redemption must re-check actual issuer state.
    owner.app.scoped_rooms().set_member_cap_for_test(1);
    assert_eq!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .member_count(),
        1
    );
    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        requester_runtime.redeem_join_link(link, None, None),
    )
    .await;
    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
    let error = result
        .expect("full Space returns a terminal error within five seconds")
        .expect_err("full Space refuses the request");
    assert!(
        matches!(error, ScopedJoinLinkRedemptionError::JoinRefused(
        super::join::ScopedJoinError::LinkRefused(code))
        if code == hub_core::room_scoped_session::RoomScopedJoinLinkRefusal::NOT_PERMITTED),
        "expected terminal full refusal, got {error:?}"
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_join_requests(room_id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .member_count(),
        1
    );
}
