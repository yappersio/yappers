//! In-process tests for ADR 0055 plan slice S25b2, owner decision 23, and
//! 6e E1 (join links as records): approval joins' session half, over
//! `hub_net::scoped_link::MemoryNetwork` with a paused clock. Every test here runs two full
//! [`ScopedRoomSessionRuntime`]s with no manual session call anywhere --
//! mirroring `end_to_end_tests.rs`'s
//! `invitee_joins_over_the_runtimes_and_receives_history`: S15/S25b2 alike
//! need the redeeming side's runtime to genuinely self-schedule the dial from
//! a cold start ("holds nothing but a link"), never a hand-driven acceptor.
//!
//! `TestAccount`/`wait_for`/`settle`/`has_message_text`/`test_now_ms` are
//! trimmed, adapted copies of `session_runtime_tests.rs`'s own helpers of
//! the same name, per that module's own doc comment about copying rather
//! than sharing across sibling test modules.

use std::{sync::Arc, time::Duration};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId},
    room_scoped_control::RoomScopedJoinPolicy,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedCloseCode, RoomScopedJoinLinkDisplayName,
        RoomScopedJoinLinkNote, RoomScopedJoinLinkRefusal,
    },
};
use hub_crypto::{DeviceKeyBundle, RoomJoinLinkKey, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedListener};
use hub_store::LocalIdentity;
use zeroize::Zeroizing;

use crate::{HubApp, InitialVaultProtector, ScopedInviteTicket, ScopedJoinLink};

use super::{
    ScopedJoinLinkOptions, ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError,
    ScopedMessageContent, ScopedMessagePageRequest, ScopedRoomSessionRuntime, authoring,
    governance,
    join::ScopedJoinError,
    join_guard::{CALM_JOIN_WORK_BITS, SURGE_MS, SURGE_SHORT_JOINS},
};

const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Copied from `session_runtime_tests.rs`'s own `TestAccount`.
pub(super) struct TestAccount {
    _dir: tempfile::TempDir,
    pub(super) app: Arc<HubApp>,
    pub(super) identity: LocalIdentity,
    pub(super) device: Arc<DeviceKeyBundle>,
}

impl TestAccount {
    pub(super) async fn create(password: &str) -> Self {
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

    pub(super) fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    pub(super) fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

pub(super) fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// A dialable hint naming `id` at one loopback address -- what the desktop
/// reads from its own live endpoint for a link (ADR 0055 plan slice S17b). Copied from
/// `session_runtime_tests.rs`: `MemoryNetwork` routes by endpoint id alone
/// and never reads the address.
pub(super) fn loopback_endpoint_hint(
    id: hub_core::ids::IrohEndpointId,
) -> super::ScopedEndpointHint {
    let loopback = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 4_433));
    let address = hub_net::endpoint_addr_from_id(id)
        .expect("an account's endpoint id is a valid key")
        .with_ip_addr(loopback);
    super::ScopedEndpointHint::from_endpoint_addr(&address).expect("a loopback hint")
}

/// Polls `condition` every 10 virtual ms (auto-advancing the paused clock as
/// needed) until it becomes true, bounded by [`WAIT_FOR_HARD_BOUND`] of
/// virtual time. Copied from `session_runtime_tests.rs`'s own helper.
pub(super) async fn wait_for(mut condition: impl FnMut() -> bool) {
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
pub(super) async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

pub(super) fn has_message_text(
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

/// The options of a link that admits for ever, without a limit or approval.
const PLAIN_LINK: ScopedJoinLinkOptions = ScopedJoinLinkOptions {
    expires_in_ms: None,
    max_uses: None,
    requires_approval: false,
};

/// [`owner_creates_space_with_history_and_link`] with a link of
/// [`PLAIN_LINK`].
pub(super) fn owner_creates_space_with_history_and_join_link(
    owner: &TestAccount,
    policy: RoomScopedJoinPolicy,
    base_ms: u64,
) -> (RoomId, RoomChannelId, ScopedJoinLink) {
    owner_creates_space_with_history_and_link(owner, policy, PLAIN_LINK, base_ms)
}

/// Creates a Space, a channel and one pre-join message as `owner`, sets the
/// Space's join policy, and creates a join link with `options` naming
/// `owner`'s own endpoint ([`loopback_endpoint_hint`]) -- unlike
/// `session_runtime_tests.rs`'s own `owner_creates_space_with_history_and_invite`,
/// the requester's account is never named anywhere here: a join link carries
/// no target account at all, which is exactly what lets the very same link be
/// redeemed by whichever account dials in.
fn owner_creates_space_with_history_and_link(
    owner: &TestAccount,
    policy: RoomScopedJoinPolicy,
    options: ScopedJoinLinkOptions,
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
        .create_join_link(
            &owner.device,
            room_id,
            options,
            loopback_endpoint_hint(owner.endpoint_id()),
            base_ms + 50,
        )
        .expect("owner creates a join link");
    (room_id, channel_id, link)
}

/// Whether `account` holds a pending join request of `room_id`.
fn has_pending(account: &TestAccount, room_id: RoomId) -> bool {
    !account
        .app
        .scoped_rooms()
        .pending_join_requests(room_id, test_now_ms())
        .unwrap_or_default()
        .is_empty()
}

/// Whether `error` is the link device's typed `refusal`.
fn refused(error: &ScopedJoinLinkRedemptionError, refusal: RoomScopedJoinLinkRefusal) -> bool {
    matches!(
        error,
        ScopedJoinLinkRedemptionError::JoinRefused(ScopedJoinError::LinkRefused(code))
            if *code == refusal
    )
}

pub(super) fn spawn_runtime(
    account: &TestAccount,
    network: &MemoryNetwork,
) -> ScopedRoomSessionRuntime {
    ScopedRoomSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    )
}

/// 0.0.1 test #165: a join whose link nobody answers is queued on this
/// device as "waiting for a member" and joins by itself once a member comes
/// online; nothing fails and nothing is lost across the wait.
#[tokio::test(start_paused = true)]
async fn a_join_nobody_answers_waits_for_a_member_and_joins_later() {
    let base = test_now_ms();
    let owner = TestAccount::create("q165-owner").await;
    let requester = TestAccount::create("q165-requester").await;
    let (room_id, _channel_id, link) =
        owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, base);

    // Only the requester runs: the link's own device is not listening.
    let network = MemoryNetwork::new();
    let requester_runtime = spawn_runtime(&requester, &network);
    let outcome = requester_runtime
        .redeem_join_link(link, Some("Ada".to_owned()), None)
        .await
        .expect("an unreachable link is queued, not failed");
    assert_eq!(outcome, ScopedJoinLinkRedemption::Queued(room_id));

    let pending = requester
        .app
        .scoped_rooms()
        .pending_joins(test_now_ms())
        .expect("the requester reads its queued join");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].room_id, room_id);
    assert!(pending[0].waiting_for_member);
    assert!(!pending[0].declined);

    // The owner's device comes online; the background task asks again and
    // the queued join completes without the reader doing anything.
    let owner_runtime = spawn_runtime(&owner, &network);
    wait_for(|| {
        requester
            .app
            .scoped_rooms()
            .pending_joins(test_now_ms())
            .is_ok_and(|joins| joins.is_empty())
    })
    .await;
    assert!(
        requester
            .app
            .scoped_rooms()
            .list_spaces()
            .expect("the requester lists its Spaces")
            .iter()
            .any(|space| space.room_id == room_id),
        "the queued join lands in the Space list"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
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

    wait_for(|| has_pending(&owner, room_id)).await;
    let pending = owner
        .app
        .scoped_rooms()
        .pending_join_requests(room_id, test_now_ms())
        .expect("owner reads its pending requests");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].requester_account_id, requester_account);
    assert_eq!(pending[0].link_operation_id, Some(link.link_operation_id()));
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

    let link_operation_id = link.link_operation_id();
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
    // 6e E1: the approval minted its invite through the link it came
    // through, which counts the join.
    assert_eq!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .join_link_uses(link_operation_id),
        1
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

/// A fresh link can be redeemed before the owner's listener is ready.
#[tokio::test(start_paused = true)]
async fn redemption_recovers_when_owner_listener_starts_during_backoff() {
    let owner = TestAccount::create("late-owner").await;
    let requester = TestAccount::create("late-requester").await;
    let (room_id, _, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::OPEN,
        test_now_ms(),
    );
    let network = MemoryNetwork::new();
    let requester_runtime = spawn_runtime(&requester, &network);
    let (result, owner_runtime) = tokio::join!(
        requester_runtime.redeem_join_link(link, None, None),
        async {
            tokio::time::sleep(Duration::from_millis(750)).await;
            spawn_runtime(&owner, &network)
        }
    );
    assert_eq!(result.unwrap(), ScopedJoinLinkRedemption::Joined(room_id));
    let _ = requester_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// A live listener can explicitly refuse BUSY until the owner is ready.
#[tokio::test(start_paused = true)]
async fn explicit_not_ready_busy_retries_then_joins_when_the_owner_starts() {
    let scenario = async {
        use hub_core::room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind};
        use hub_core::{codec::encode_canonical_body, message::MessageType, wire::WireVersion};
        use hub_net::{read_frame_generic, write_frame_generic};
        let owner = TestAccount::create("busy-owner").await;
        let requester = TestAccount::create("busy-requester").await;
        let (room, _, link) = owner_creates_space_with_history_and_join_link(
            &owner,
            RoomScopedJoinPolicy::OPEN,
            test_now_ms(),
        );
        let network = MemoryNetwork::new();
        let listener = network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN);
        let requester_runtime = spawn_runtime(&requester, &network);
        let started = tokio::time::Instant::now();
        let (result, owner_runtime) = tokio::join!(
            requester_runtime.redeem_join_link(link, None, None),
            async {
                let transport = listener.accept().await.unwrap();
                let (mut send, mut recv) = transport.accept_bi().await.unwrap();
                read_frame_generic(
                    &mut recv,
                    &[MessageType::RoomScoped],
                    Duration::from_secs(5),
                )
                .await
                .unwrap();
                let frame = RoomScopedFrame {
                    version: WireVersion::new(),
                    kind: RoomScopedFrameKind::Close {
                        code: RoomScopedCloseCode::BUSY,
                        retry_after_ms: Some(500),
                    },
                };
                write_frame_generic(
                    &mut send,
                    MessageType::RoomScoped,
                    &encode_canonical_body(&frame).unwrap(),
                    Duration::from_secs(5),
                )
                .await
                .unwrap();
                // Drain the requester's close/EOF, just as the real refusal path lingers.
                let _ = read_frame_generic(
                    &mut recv,
                    &[MessageType::RoomScoped],
                    Duration::from_secs(5),
                )
                .await;
                drop((send, recv, listener));
                spawn_runtime(&owner, &network)
            }
        );
        assert_eq!(result.unwrap(), ScopedJoinLinkRedemption::Joined(room));
        assert!(started.elapsed() >= Duration::from_millis(500));
        requester_runtime.shutdown().await.unwrap();
        owner_runtime.shutdown().await.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(120), scenario)
        .await
        .expect("startup scenario must end");
}

/// Requirement 3: a link whose Space has since switched back to
/// `INVITE_ONLY` (owner decision 23: "switching the policy back to
/// invite-only disables every link at once") is refused with a typed
/// `UNAUTHORIZED` close -- right after the handshake since review G3-04, which
/// lets a never-joined account reach the governance catch-up alone -- and
/// nothing is stored on the owner's side.
#[tokio::test(start_paused = true)]
async fn invite_only_policy_refuses_the_link_and_stores_nothing() {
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
            ScopedJoinLinkRedemptionError::JoinRefused(ScopedJoinError::ClosedByPeer {
                code,
                ..
            }) if code == RoomScopedCloseCode::UNAUTHORIZED.code()
        ),
        "expected an UNAUTHORIZED refusal, got {error:?}"
    );

    assert!(
        !has_pending(&owner, room_id),
        "a refusal at the handshake must never store a request"
    );

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// A retained denial covers the same link even when a new redemption omits
/// pending_since and signs a fresh request time.
#[tokio::test(start_paused = true)]
async fn owner_denies_a_pending_request_and_a_new_redemption_stays_denied() {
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
    wait_for(|| has_pending(&owner, room_id)).await;

    let denied = owner
        .app
        .scoped_rooms()
        .deny_join_request(room_id, requester_account)
        .expect("owner denies the pending request");
    assert!(denied);
    assert!(!has_pending(&owner, room_id));

    let second = requester_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect_err("a retained same-link denial refuses a new redemption");
    assert!(refused(&second, RoomScopedJoinLinkRefusal::POLICY_CLOSED));
    assert!(!has_pending(&owner, room_id));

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

/// 6e E1: a link with one use admits one join, then answers every other
/// requester `POLICY_CLOSED`; the count is the record's, on every device.
#[tokio::test(start_paused = true)]
async fn a_used_up_link_admits_its_uses_then_refuses() {
    let base = test_now_ms();
    let owner = TestAccount::create("6e-owner-used-up").await;
    let first = TestAccount::create("6e-first-used-up").await;
    let second = TestAccount::create("6e-second-used-up").await;
    let options = ScopedJoinLinkOptions {
        max_uses: Some(1),
        ..PLAIN_LINK
    };
    let (room_id, _, link) = owner_creates_space_with_history_and_link(
        &owner,
        RoomScopedJoinPolicy::OPEN,
        options,
        base,
    );

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let first_runtime = spawn_runtime(&first, &network);
    let second_runtime = spawn_runtime(&second, &network);

    let joined = first_runtime
        .redeem_join_link(link.clone(), None, None)
        .await
        .expect("the first requester joins");
    assert_eq!(joined, ScopedJoinLinkRedemption::Joined(room_id));
    let error = second_runtime
        .redeem_join_link(link.clone(), None, None)
        .await
        .expect_err("the link has no use left");
    assert!(
        refused(&error, RoomScopedJoinLinkRefusal::POLICY_CLOSED),
        "expected POLICY_CLOSED, got {error:?}"
    );
    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(state.join_link_uses(link.link_operation_id()), 1);
    assert!(!state.join_link_admits(link.link_operation_id(), test_now_ms()));
    assert!(!state.is_member(second.account_id()));

    let _ = owner_runtime.shutdown().await;
    let _ = first_runtime.shutdown().await;
    let _ = second_runtime.shutdown().await;
}

/// 6e E1: resetting a link -- revoking it and creating another -- refuses
/// the old one's holders and admits through the new one; the device keeps
/// the new link's key only, and shows its text again from it.
#[tokio::test(start_paused = true)]
async fn a_reset_link_refuses_the_old_key() {
    let base = test_now_ms();
    let owner = TestAccount::create("6e-owner-reset").await;
    let requester = TestAccount::create("6e-requester-reset").await;
    let (room_id, _, old) =
        owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, base);
    let rooms = owner.app.scoped_rooms();
    rooms
        .revoke_join_link(&owner.device, room_id, old.link_operation_id(), base + 60)
        .expect("owner revokes the link");
    let hint = loopback_endpoint_hint(owner.endpoint_id());
    let new = rooms
        .create_join_link(&owner.device, room_id, PLAIN_LINK, hint.clone(), base + 70)
        .expect("owner creates its replacement");
    assert_eq!(
        owner
            .app
            .store()
            .own_room_link_key(room_id, old.link_operation_id())
            .unwrap(),
        None
    );
    let shown = rooms
        .join_link(
            &owner.device,
            room_id,
            new.link_operation_id(),
            hint,
            base + 80,
        )
        .expect("owner shows its link again");
    assert_eq!(shown, new);
    let links = rooms
        .join_links(room_id, base + 80)
        .expect("owner lists the Space's links");
    assert_eq!(links.len(), 1, "a revoked link is listed no more");
    assert_eq!(links[0].link_operation_id, new.link_operation_id());
    assert!(links[0].own && links[0].admits);

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);
    let error = requester_runtime
        .redeem_join_link(old, None, None)
        .await
        .expect_err("the revoked link admits nobody");
    assert!(
        refused(&error, RoomScopedJoinLinkRefusal::POLICY_CLOSED),
        "expected POLICY_CLOSED, got {error:?}"
    );
    let joined = requester_runtime
        .redeem_join_link(new, None, None)
        .await
        .expect("the new link admits");
    assert_eq!(joined, ScopedJoinLinkRedemption::Joined(room_id));

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// 6e E1: a request whose proof another key signed -- a link text forged
/// for a real link -- is closed `UNAUTHORIZED`, and nothing is stored or
/// minted.
#[tokio::test(start_paused = true)]
async fn a_forged_link_key_is_refused() {
    let base = test_now_ms();
    let owner = TestAccount::create("6e-owner-forged").await;
    let requester = TestAccount::create("6e-requester-forged").await;
    let (room_id, _, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );
    let forged = ScopedJoinLink::new(
        room_id,
        link.link_operation_id(),
        RoomJoinLinkKey::from_seed(Zeroizing::new([0x5a; 32])),
        link.issuer_endpoint_hint().clone(),
    );

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);
    let error = requester_runtime
        .redeem_join_link(forged, None, None)
        .await
        .expect_err("a forged proof is refused");
    assert!(
        matches!(
            error,
            ScopedJoinLinkRedemptionError::JoinRefused(ScopedJoinError::ClosedByPeer {
                code,
                ..
            }) if code == RoomScopedCloseCode::UNAUTHORIZED.code()
        ),
        "expected an UNAUTHORIZED close, got {error:?}"
    );
    settle().await;
    assert!(!has_pending(&owner, room_id));

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// 6e E1: a link that asks for approval queues its requests even while the
/// Space is `OPEN`.
#[tokio::test(start_paused = true)]
async fn a_link_asking_for_approval_queues_under_an_open_policy() {
    let base = test_now_ms();
    let owner = TestAccount::create("6e-owner-approval-link").await;
    let requester = TestAccount::create("6e-requester-approval-link").await;
    let options = ScopedJoinLinkOptions {
        requires_approval: true,
        ..PLAIN_LINK
    };
    let (room_id, _, link) = owner_creates_space_with_history_and_link(
        &owner,
        RoomScopedJoinPolicy::OPEN,
        options,
        base,
    );

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);
    let outcome = requester_runtime
        .redeem_join_link(link, Some("Ada".to_owned()), None)
        .await
        .expect("the redemption succeeds");
    assert_eq!(outcome, ScopedJoinLinkRedemption::RequestPending(room_id));
    wait_for(|| has_pending(&owner, room_id)).await;

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// 6e E2: a join through a link pays the work its link device asks: the
/// requester's first ask is answered with the work, the next carries it,
/// and the link device checked it once before it admitted the join.
#[tokio::test(start_paused = true)]
async fn a_link_join_pays_the_work_its_link_device_asks() {
    let base = test_now_ms();
    let owner = TestAccount::create("6e-owner-work").await;
    let requester = TestAccount::create("6e-requester-work").await;
    let (room_id, _, link) =
        owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, base);

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);
    let outcome = requester_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect("the redemption succeeds");
    assert_eq!(outcome, ScopedJoinLinkRedemption::Joined(room_id));
    let guard = owner.app.scoped_room_runtime.join_guard();
    assert_eq!(guard.verifications(), 1);
    let status = owner
        .app
        .scoped_rooms()
        .join_guard_status(room_id, test_now_ms())
        .expect("the owner reads the join guard");
    assert_eq!(status.work_bits, CALM_JOIN_WORK_BITS);
    assert_eq!(status.recent_joins, 1);
    assert_eq!(status.surge_until_ms, None);

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// 6e E3: past the surge trigger, a join through a link of an `OPEN` Space
/// waits for approval like a request, and the Space's settings read the
/// surge until it ends.
#[tokio::test(start_paused = true)]
async fn a_surge_sends_open_link_joins_to_approval() {
    let base = test_now_ms();
    let owner = TestAccount::create("6e-owner-surge").await;
    let requester = TestAccount::create("6e-requester-surge").await;
    let (room_id, _, link) =
        owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, base);
    let now = test_now_ms();
    let guard = owner.app.scoped_room_runtime.join_guard();
    let turned_on = (0..=SURGE_SHORT_JOINS).any(|_| guard.note_link_join(room_id, 0, now));
    assert!(turned_on);
    let status = owner
        .app
        .scoped_rooms()
        .join_guard_status(room_id, now)
        .expect("the owner reads the join guard");
    assert_eq!(status.surge_until_ms, Some(now + SURGE_MS));

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);
    let outcome = requester_runtime
        .redeem_join_link(link, Some("Ada".to_owned()), None)
        .await
        .expect("the redemption succeeds");
    assert_eq!(outcome, ScopedJoinLinkRedemption::RequestPending(room_id));
    wait_for(|| has_pending(&owner, room_id)).await;
    let after = owner
        .app
        .scoped_rooms()
        .join_guard_status(room_id, now + SURGE_MS)
        .expect("the owner reads the join guard");
    assert_eq!(after.surge_until_ms, None);

    let _ = owner_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// 6e E1 (R-SPACE-3): a request the link's device stores reaches every
/// device holding `invite` it holds a session with; one of them approves
/// it, and the requester's next redemption of the same link, at the link's
/// own device, joins through the invite that approval minted.
#[tokio::test(start_paused = true)]
async fn an_approval_reaches_every_gatekeeper() {
    let base = test_now_ms();
    let owner = TestAccount::create("6e-owner-gatekeepers").await;
    let admin = TestAccount::create("6e-admin-gatekeepers").await;
    let requester = TestAccount::create("6e-requester-gatekeepers").await;
    let admin_account = admin.account_id();
    let requester_account = requester.account_id();
    let (room_id, _, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, admin_account, base + 60)
        .expect("owner invites the admin");
    let ticket = ScopedInviteTicket {
        issuer_endpoint_hint: Some(loopback_endpoint_hint(owner.endpoint_id())),
        ..ticket
    };

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let admin_runtime = spawn_runtime(&admin, &network);
    let requester_runtime = spawn_runtime(&requester, &network);
    admin_runtime
        .redeem_invite(ticket)
        .await
        .expect("the admin joins");
    wait_for(|| {
        governance::state(&owner.app, room_id).is_ok_and(|state| state.is_member(admin_account))
    })
    .await;
    owner
        .app
        .scoped_rooms()
        .appoint_admin(&owner.device, room_id, admin_account, test_now_ms())
        .expect("owner appoints the admin");
    let holds_invite = |account: &TestAccount| {
        governance::state(&account.app, room_id).is_ok_and(|state| {
            state
                .permission_of(admin_account)
                .is_some_and(|permissions| {
                    permissions.contains(hub_core::room_permissions::RoomPermissions::INVITE)
                })
        })
    };
    wait_for(|| holds_invite(&admin)).await;

    let outcome = requester_runtime
        .redeem_join_link(link.clone(), Some("Ada".to_owned()), None)
        .await
        .expect("the redemption succeeds");
    assert_eq!(outcome, ScopedJoinLinkRedemption::RequestPending(room_id));
    wait_for(|| has_pending(&admin, room_id)).await;
    let relayed = admin
        .app
        .scoped_rooms()
        .pending_join_requests(room_id, test_now_ms())
        .unwrap();
    assert_eq!(relayed[0].requester_account_id, requester_account);
    assert_eq!(relayed[0].display_name.as_deref(), Some("Ada"));
    assert_eq!(relayed[0].link_operation_id, Some(link.link_operation_id()));

    admin
        .app
        .scoped_rooms()
        .approve_join_request(&admin.device, room_id, requester_account, test_now_ms())
        .expect("the admin approves on its own device");
    wait_for(|| {
        governance::state(&owner.app, room_id).is_ok_and(|state| {
            state
                .open_invites_to(requester_account, test_now_ms())
                .next()
                .is_some()
        })
    })
    .await;
    // The owner's copy is resolved by the admin's invite.
    assert!(!has_pending(&owner, room_id));

    let joined = requester_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect("the second redemption joins");
    assert_eq!(joined, ScopedJoinLinkRedemption::Joined(room_id));
    wait_for(|| {
        governance::state(&requester.app, room_id)
            .is_ok_and(|state| state.is_member(requester_account))
    })
    .await;

    let _ = owner_runtime.shutdown().await;
    let _ = admin_runtime.shutdown().await;
    let _ = requester_runtime.shutdown().await;
}

/// TH-36: a device holding `invite` relays join requests to a gatekeeper,
/// which takes only a request its requester's own device signed: one naming
/// an account that never asked, one whose root authorization was tampered
/// with, one whose note a relayer changed, one of another Space and a denial
/// its requester never asked are all refused; the requester's own request,
/// verbatim, is taken. The relay comes from a session peer of the owner's
/// own account, which holds `invite`.
#[tokio::test(start_paused = true)]
async fn a_relayed_request_its_requester_never_signed_is_refused() {
    use hub_core::{
        bounded::BoundedString, room_scope::derive_room_scope_id,
        room_scoped_session::RoomScopedRelayedJoinRequest, wire::Ed25519Signature,
    };
    let base = test_now_ms();
    let owner = TestAccount::create("th36-owner-forged").await;
    let requester = TestAccount::create("th36-requester").await;
    let mallory = TestAccount::create("th36-mallory").await;
    let (room_id, _, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );
    let topic = derive_room_scope_id(&authoring::space_scope(room_id)).expect("the Space's topic");
    let sign = |account: &TestAccount, room_id: RoomId, note: Option<&str>| {
        super::join::sign_link_request(
            &account.app,
            &account.device,
            room_id,
            link.link_operation_id(),
            Some(RoomScopedJoinLinkDisplayName::new("Ada".to_owned()).unwrap()),
            note.map(|note| RoomScopedJoinLinkNote::new(note.to_owned()).unwrap()),
            test_now_ms(),
        )
        .expect("a device signs its own request")
    };
    let relay = |request, denied| {
        super::join_request_relay::received(
            &owner.app,
            room_id,
            owner.account_id(),
            topic,
            vec![RoomScopedRelayedJoinRequest { request, denied }],
        );
    };

    // Mallory's device signs a request naming the requester, who never asked.
    let mut forged = sign(&mallory, room_id, None);
    forged.statement.requester_account_id = requester.account_id();
    relay(forged, false);
    assert!(!has_pending(&owner, room_id));
    // The requester's own request, its root's signature on the device's
    // authorization tampered with.
    let mut tampered = sign(&requester, room_id, None);
    let mut root_signature = *tampered.device_authorization.signature.as_bytes();
    root_signature[0] ^= 1;
    tampered.device_authorization.signature = Ed25519Signature::from_bytes(root_signature);
    relay(tampered, false);
    assert!(!has_pending(&owner, room_id));
    // The requester's own request, its note changed on the way.
    let mut altered = sign(&requester, room_id, Some("let me in"));
    altered.statement.note = Some(BoundedString::new("the owner said yes".to_owned()).unwrap());
    relay(altered, false);
    assert!(!has_pending(&owner, room_id));
    // The requester's own request, for another Space.
    relay(
        sign(&requester, RoomId::from_bytes([0x36; 32]), None),
        false,
    );
    assert!(!has_pending(&owner, room_id));

    // The requester's own request, verbatim, is taken.
    relay(sign(&requester, room_id, Some("let me in")), false);
    let pending = owner
        .app
        .scoped_rooms()
        .pending_join_requests(room_id, test_now_ms())
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].requester_account_id, requester.account_id());
    assert_eq!(pending[0].note.as_deref(), Some("let me in"));

    // A denial its requester never asked -- Mallory's request naming the
    // requester -- removes nothing.
    let mut denial = sign(&mallory, room_id, None);
    denial.statement.requester_account_id = requester.account_id();
    relay(denial, true);
    assert!(has_pending(&owner, room_id));
}

/// TH-36: a request denied once stays denied however often a member relays
/// it again, at a gatekeeper and at the link's own device alike: the
/// denial is held for the account and link, regardless of a new signed
/// time. A different link remains independent of that retained denial.
#[tokio::test(start_paused = true)]
async fn a_denied_request_relayed_again_stays_denied() {
    use hub_core::{
        room_scope::derive_room_scope_id, room_scoped_session::RoomScopedRelayedJoinRequest,
    };
    let base = test_now_ms();
    let owner = TestAccount::create("th36-owner-replay").await;
    let requester = TestAccount::create("th36-requester-replay").await;
    let (room_id, _, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );
    let topic = derive_room_scope_id(&authoring::space_scope(room_id)).expect("the Space's topic");
    let sign = |requested_at_ms: u64| {
        super::join::sign_link_request(
            &requester.app,
            &requester.device,
            room_id,
            link.link_operation_id(),
            Some(RoomScopedJoinLinkDisplayName::new("Ada".to_owned()).unwrap()),
            None,
            requested_at_ms,
        )
        .expect("the requester signs its request")
    };
    let relay = |request, denied| {
        super::join_request_relay::received(
            &owner.app,
            room_id,
            owner.account_id(),
            topic,
            vec![RoomScopedRelayedJoinRequest { request, denied }],
        );
    };

    let asked = sign(base + 1_000);
    relay(asked.clone(), false);
    assert!(has_pending(&owner, room_id));
    // Another device holding `invite` denies it and relays the denial.
    relay(asked.clone(), true);
    assert!(!has_pending(&owner, room_id));
    // A member relays the denied request again: it stays denied.
    relay(asked.clone(), false);
    assert!(!has_pending(&owner, room_id), "a denied request came back");

    relay(sign(base + 2_000), false);
    assert!(
        !has_pending(&owner, room_id),
        "new signed time bypassed denial"
    );

    // A different link may be requested. Replaying the old link's denial
    // must not erase it; a local denial of this new link also stays binding.
    let next_link = owner
        .app
        .scoped_rooms()
        .create_join_link(
            &owner.device,
            room_id,
            PLAIN_LINK,
            loopback_endpoint_hint(owner.endpoint_id()),
            base + 3_000,
        )
        .unwrap();
    let sign_next = |at| {
        super::join::sign_link_request(
            &requester.app,
            &requester.device,
            room_id,
            next_link.link_operation_id(),
            Some(RoomScopedJoinLinkDisplayName::new("Ada".to_owned()).unwrap()),
            None,
            at,
        )
        .unwrap()
    };
    relay(sign_next(base + 4_000), false);
    assert!(has_pending(&owner, room_id));
    relay(asked, true);
    assert!(
        has_pending(&owner, room_id),
        "another link's denial erased the request"
    );
    assert!(
        owner
            .app
            .scoped_rooms()
            .deny_join_request(room_id, requester.account_id())
            .unwrap()
    );
    relay(sign_next(base + 5_000), false);
    assert!(
        !has_pending(&owner, room_id),
        "a request denied here came back"
    );
}

/// R5-B-01: a moderator offline while another denied a request still holds
/// it and offers it at its next session; the denying device answers with
/// its denial of that very request, which clears the stale copy as any
/// relayed denial does (`a_denied_request_relayed_again_stays_denied`). A
/// request the denial does not cover gets no answer.
#[tokio::test(start_paused = true)]
async fn a_stale_request_offered_back_is_answered_with_the_denial() {
    use hub_core::{
        room_scope::derive_room_scope_id, room_scoped_session::RoomScopedRelayedJoinRequest,
    };
    let base = test_now_ms();
    let owner = TestAccount::create("r5b01-owner").await;
    let requester = TestAccount::create("r5b01-requester").await;
    let (room_id, _, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );
    let topic = derive_room_scope_id(&authoring::space_scope(room_id)).expect("the Space's topic");
    let sign = |requested_at_ms: u64| {
        super::join::sign_link_request(
            &requester.app,
            &requester.device,
            room_id,
            link.link_operation_id(),
            Some(RoomScopedJoinLinkDisplayName::new("Ada".to_owned()).unwrap()),
            None,
            requested_at_ms,
        )
        .expect("the requester signs its request")
    };
    let offer = |request, denied| {
        super::join_request_relay::receive_stored(
            &owner.app,
            room_id,
            owner.account_id(),
            topic,
            vec![RoomScopedRelayedJoinRequest { request, denied }],
        )
    };

    let asked = sign(base + 1_000);
    assert!(offer(asked.clone(), false).is_empty());
    assert!(has_pending(&owner, room_id));
    assert!(
        owner
            .app
            .scoped_rooms()
            .deny_join_request(room_id, requester.account_id())
            .unwrap()
    );
    // The offline moderator's book comes in at its next session.
    assert_eq!(
        offer(asked.clone(), false),
        vec![RoomScopedRelayedJoinRequest {
            request: asked.clone(),
            denied: true,
        }],
        "the stale request is answered with its denial"
    );
    assert!(!has_pending(&owner, room_id));
    // A newer request than the one denied is not covered: no answer.
    assert!(offer(sign(base + 2_000), false).is_empty());
}

#[tokio::test(start_paused = true)]
async fn group_link_invite_only_redemption_history_and_presence_priority() {
    let base = test_now_ms();
    let owner = TestAccount::create("group-link-owner").await;
    let member = TestAccount::create("group-link-member").await;
    let group = owner
        .app
        .scoped_rooms()
        .create_group(&owner.device, "Friends", base)
        .unwrap();
    let room = group.room_id;
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room,
            group.text_channel_id,
            "before joining",
            base + 1,
        )
        .unwrap();
    let link = owner
        .app
        .scoped_rooms()
        .create_join_link(
            &owner.device,
            room,
            PLAIN_LINK,
            loopback_endpoint_hint(owner.endpoint_id()),
            base + 2,
        )
        .unwrap();
    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let member_runtime = spawn_runtime(&member, &network);
    assert_eq!(
        member_runtime
            .redeem_join_link(link, None, None)
            .await
            .unwrap(),
        ScopedJoinLinkRedemption::Joined(room)
    );
    wait_for(|| has_message_text(&member, room, group.text_channel_id, "before joining")).await;
    assert!(!member.app.scoped_rooms().group_info(room).unwrap().syncing);
    owner
        .app
        .scoped_rooms()
        .join_group_call(&owner.device, room)
        .unwrap();
    wait_for(|| {
        member
            .app
            .scoped_rooms()
            .group_call(room)
            .is_ok_and(|call| call.ringing)
    })
    .await;
    settle().await;
    let budget = member_runtime.session_budget_snapshot(Some(room)).await;
    assert!(
        budget.room_priority.unwrap().pending_mention,
        "active group call wakes the priority room"
    );
    member.app.scoped_rooms().decline_group_call(room).unwrap();
    assert!(!member.app.scoped_rooms().group_call(room).unwrap().ringing);
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .group_call(room)
            .unwrap()
            .participants,
        vec![owner.account_id()]
    );
    owner.app.scoped_rooms().leave_voice().unwrap();
    wait_for(|| {
        member
            .app
            .scoped_rooms()
            .group_call(room)
            .is_ok_and(|call| call.participants.is_empty())
    })
    .await;
    settle().await;
    assert!(
        !member_runtime
            .session_budget_snapshot(Some(room))
            .await
            .room_priority
            .unwrap()
            .pending_mention
    );
    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn group_link_from_join_history_does_not_show_old_text() {
    // The old text lies past the clock-skew margin before the join (HUNT-sync-3/4).
    let base = test_now_ms() - hub_core::limits::ALLOWED_CLOCK_SKEW_MS - 60_000;
    let owner = TestAccount::create("group-link-from-owner").await;
    let member = TestAccount::create("group-link-from-member").await;
    let group = owner
        .app
        .scoped_rooms()
        .create_group(&owner.device, "Friends", base)
        .unwrap();
    let room = group.room_id;
    owner
        .app
        .scoped_rooms()
        .set_history_policy(
            &owner.device,
            room,
            hub_core::room_permissions::RoomHistoryEntitlement::FROM_GRANT,
            base + 1,
        )
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room,
            group.text_channel_id,
            "hidden old text",
            base + 2,
        )
        .unwrap();
    let link = owner
        .app
        .scoped_rooms()
        .create_join_link(
            &owner.device,
            room,
            PLAIN_LINK,
            loopback_endpoint_hint(owner.endpoint_id()),
            base + 3,
        )
        .unwrap();
    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let member_runtime = spawn_runtime(&member, &network);
    assert_eq!(
        member_runtime
            .redeem_join_link(link, None, None)
            .await
            .unwrap(),
        ScopedJoinLinkRedemption::Joined(room)
    );
    settle().await;
    assert!(!has_message_text(
        &member,
        room,
        group.text_channel_id,
        "hidden old text"
    ));
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room,
            group.text_channel_id,
            "new text",
            test_now_ms().saturating_add(1),
        )
        .unwrap();
    wait_for(|| has_message_text(&member, room, group.text_channel_id, "new text")).await;
    assert!(!has_message_text(
        &member,
        room,
        group.text_channel_id,
        "hidden old text"
    ));
    let search = member
        .app
        .scoped_rooms()
        .search_messages(
            &member.device,
            room,
            group.text_channel_id,
            "hidden old text",
            None,
            10,
        )
        .unwrap();
    assert!(search.results.is_empty());
    let info = member.app.scoped_rooms().group_info(room).unwrap();
    assert_eq!(info.unread_count, Some(1));
    assert!(info.last_activity_ms >= base);
    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn group_link_approval_false_flag_still_queues_until_admin_approval() {
    let owner = TestAccount::create("group-link-approval-owner").await;
    let member = TestAccount::create("group-link-approval-member").await;
    let base = test_now_ms();
    let group = owner
        .app
        .scoped_rooms()
        .create_group(&owner.device, "Friends", base)
        .unwrap();
    let room = group.room_id;
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            &owner.device,
            room,
            RoomScopedJoinPolicy::APPROVAL,
            base + 1,
        )
        .unwrap();
    let link = owner
        .app
        .scoped_rooms()
        .create_join_link(
            &owner.device,
            room,
            PLAIN_LINK,
            loopback_endpoint_hint(owner.endpoint_id()),
            base + 2,
        )
        .unwrap();
    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let member_runtime = spawn_runtime(&member, &network);
    assert_eq!(
        member_runtime
            .redeem_join_link(link.clone(), None, None)
            .await
            .unwrap(),
        ScopedJoinLinkRedemption::RequestPending(room)
    );
    assert_eq!(
        owner
            .app
            .scoped_rooms()
            .pending_join_requests(room, test_now_ms())
            .unwrap()
            .len(),
        1
    );
    assert!(
        !governance::state(&owner.app, room)
            .unwrap()
            .is_member(member.account_id())
    );
    owner
        .app
        .scoped_rooms()
        .approve_join_request(&owner.device, room, member.account_id(), test_now_ms())
        .unwrap();
    assert_eq!(
        member_runtime
            .redeem_join_link(link, None, None)
            .await
            .unwrap(),
        ScopedJoinLinkRedemption::Joined(room)
    );
    wait_for(|| {
        member
            .app
            .scoped_rooms()
            .group_info(room)
            .is_ok_and(|group| !group.syncing)
    })
    .await;
    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn group_direct_invite_text_and_admin_approval_redeem_end_to_end() {
    for approval in [None, Some(true), Some(false)] {
        let owner = TestAccount::create("group-direct-owner").await;
        let member = TestAccount::create("group-direct-member").await;
        let target = TestAccount::create("group-direct-target").await;
        let base = test_now_ms();
        let group = owner
            .app
            .scoped_rooms()
            .create_group(&owner.device, "Friends", base)
            .unwrap();
        let room = group.room_id;
        let network = MemoryNetwork::new();
        let owner_runtime = spawn_runtime(&owner, &network);
        let member_runtime = spawn_runtime(&member, &network);
        let target_runtime = spawn_runtime(&target, &network);
        let text = |ticket, issuer: &TestAccount| {
            crate::ScopedInviteLink::from_ticket(ScopedInviteTicket {
                issuer_endpoint_hint: Some(loopback_endpoint_hint(issuer.endpoint_id())),
                ..ticket
            })
            .unwrap()
            .into_text()
            .unwrap()
        };
        let first = owner
            .app
            .scoped_rooms()
            .request_group_invite(&owner.device, room, member.account_id(), test_now_ms())
            .unwrap();
        let first = crate::ScopedInviteLink::parse(&text(first, &owner)).unwrap();
        member_runtime
            .redeem_invite(first.into_ticket())
            .await
            .unwrap();
        wait_for(|| {
            owner
                .app
                .scoped_rooms()
                .group_info(room)
                .is_ok_and(|info| info.member_count == 2)
        })
        .await;
        let ticket = if let Some(enabled) = approval {
            owner
                .app
                .scoped_rooms()
                .set_join_policy(
                    &owner.device,
                    room,
                    RoomScopedJoinPolicy::APPROVAL,
                    test_now_ms(),
                )
                .unwrap();
            wait_for(|| {
                member
                    .app
                    .scoped_rooms()
                    .group_info(room)
                    .is_ok_and(|info| info.requires_approval)
            })
            .await;
            let pending = member
                .app
                .scoped_rooms()
                .request_group_invite(&member.device, room, target.account_id(), test_now_ms())
                .unwrap()
                .invite_operation
                .unsigned
                .operation_id;
            wait_for(|| {
                owner
                    .app
                    .scoped_rooms()
                    .group_approval_requests(room, test_now_ms())
                    .is_ok_and(|requests| requests.len() == 1)
            })
            .await;
            if !enabled {
                owner
                    .app
                    .scoped_rooms()
                    .set_join_policy(
                        &owner.device,
                        room,
                        RoomScopedJoinPolicy::INVITE_ONLY,
                        test_now_ms(),
                    )
                    .unwrap();
            }
            owner
                .app
                .scoped_rooms()
                .approve_group_invitation(&owner.device, room, pending, test_now_ms())
                .unwrap()
        } else {
            owner
                .app
                .scoped_rooms()
                .request_group_invite(&owner.device, room, target.account_id(), test_now_ms())
                .unwrap()
        };
        let parsed = crate::ScopedInviteLink::parse(&text(ticket, &owner)).unwrap();
        assert_eq!(parsed.room_id(), room);
        target_runtime
            .redeem_invite(parsed.into_ticket())
            .await
            .unwrap();
        wait_for(|| {
            target
                .app
                .scoped_rooms()
                .group_info(room)
                .is_ok_and(|info| !info.syncing && info.member_count == 3)
        })
        .await;
        owner
            .app
            .scoped_rooms()
            .send_text(
                &owner.device,
                room,
                group.text_channel_id,
                "redeemed direct invite",
                test_now_ms(),
            )
            .unwrap();
        wait_for(|| {
            has_message_text(
                &target,
                room,
                group.text_channel_id,
                "redeemed direct invite",
            )
        })
        .await;
        assert!(
            owner
                .app
                .scoped_rooms()
                .group_approval_requests(room, test_now_ms())
                .unwrap()
                .is_empty()
        );
        owner_runtime.shutdown().await.unwrap();
        member_runtime.shutdown().await.unwrap();
        target_runtime.shutdown().await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn group_member_approved_link_redeems_with_approval_on_and_off() {
    for enabled in [true, false] {
        let owner = TestAccount::create("group-approved-link-owner").await;
        let member = TestAccount::create("group-approved-link-member").await;
        let target = TestAccount::create("group-approved-link-target").await;
        let group = owner
            .app
            .scoped_rooms()
            .create_group(&owner.device, "Friends", test_now_ms())
            .unwrap();
        let room = group.room_id;
        let network = MemoryNetwork::new();
        let owner_runtime = spawn_runtime(&owner, &network);
        let member_runtime = spawn_runtime(&member, &network);
        let target_runtime = spawn_runtime(&target, &network);
        let ticket = owner
            .app
            .scoped_rooms()
            .request_group_invite(&owner.device, room, member.account_id(), test_now_ms())
            .unwrap();
        member_runtime
            .redeem_invite(ScopedInviteTicket {
                issuer_endpoint_hint: Some(loopback_endpoint_hint(owner.endpoint_id())),
                ..ticket
            })
            .await
            .unwrap();
        wait_for(|| {
            owner
                .app
                .scoped_rooms()
                .group_info(room)
                .is_ok_and(|info| info.member_count == 2)
        })
        .await;
        owner
            .app
            .scoped_rooms()
            .set_join_policy(
                &owner.device,
                room,
                RoomScopedJoinPolicy::APPROVAL,
                test_now_ms(),
            )
            .unwrap();
        wait_for(|| {
            member
                .app
                .scoped_rooms()
                .group_info(room)
                .is_ok_and(|info| info.requires_approval)
        })
        .await;
        let pending = member
            .app
            .scoped_rooms()
            .create_join_link(
                &member.device,
                room,
                PLAIN_LINK,
                loopback_endpoint_hint(member.endpoint_id()),
                test_now_ms(),
            )
            .unwrap();
        assert!(
            member
                .app
                .scoped_rooms()
                .group_publication_pending(room, pending.link_operation_id())
                .unwrap()
        );
        // A modified client can still share its pending link text: the real
        // authenticated redemption path must refuse it, with no membership.
        assert!(
            target_runtime
                .redeem_join_link(pending.clone(), None, None)
                .await
                .is_err()
        );
        assert!(
            !governance::state(&target.app, room)
                .is_ok_and(|state| state.is_member(target.account_id()))
        );
        wait_for(|| {
            owner
                .app
                .scoped_rooms()
                .group_approval_requests(room, test_now_ms())
                .is_ok_and(|requests| requests.len() == 1)
        })
        .await;
        if !enabled {
            owner
                .app
                .scoped_rooms()
                .set_join_policy(
                    &owner.device,
                    room,
                    RoomScopedJoinPolicy::INVITE_ONLY,
                    test_now_ms(),
                )
                .unwrap();
        }
        let approved = owner
            .app
            .scoped_rooms()
            .approve_group_link(
                &owner.device,
                room,
                pending.link_operation_id(),
                test_now_ms(),
            )
            .unwrap();
        wait_for(|| {
            governance::state(&member.app, room)
                .is_ok_and(|state| state.join_link(approved).is_some())
        })
        .await;
        let link = member
            .app
            .scoped_rooms()
            .group_approved_link(
                &member.device,
                room,
                pending.link_operation_id(),
                approved,
                loopback_endpoint_hint(member.endpoint_id()),
                test_now_ms(),
            )
            .unwrap();
        let outcome = target_runtime
            .redeem_join_link(link.clone(), None, None)
            .await
            .unwrap();
        if enabled {
            assert_eq!(outcome, ScopedJoinLinkRedemption::RequestPending(room));
            wait_for(|| {
                owner
                    .app
                    .scoped_rooms()
                    .pending_join_requests(room, test_now_ms())
                    .is_ok_and(|requests| {
                        requests
                            .iter()
                            .any(|request| request.requester_account_id == target.account_id())
                    })
            })
            .await;
            owner
                .app
                .scoped_rooms()
                .approve_join_request(&owner.device, room, target.account_id(), test_now_ms())
                .unwrap();
            wait_for(|| {
                governance::state(&member.app, room).is_ok_and(|state| {
                    state
                        .open_invites_to(target.account_id(), test_now_ms())
                        .next()
                        .is_some()
                })
            })
            .await;
            assert_eq!(
                target_runtime
                    .redeem_join_link(link, None, None)
                    .await
                    .unwrap(),
                ScopedJoinLinkRedemption::Joined(room)
            );
        } else {
            assert_eq!(outcome, ScopedJoinLinkRedemption::Joined(room));
        }
        wait_for(|| {
            target
                .app
                .scoped_rooms()
                .group_info(room)
                .is_ok_and(|info| !info.syncing)
        })
        .await;
        owner_runtime.shutdown().await.unwrap();
        member_runtime.shutdown().await.unwrap();
        target_runtime.shutdown().await.unwrap();
    }
}

/// #35 and #36: a stored request waits as a pending Space across a restart
/// of the requester's runtime and joins by itself once approved; a denied
/// one turns declined, however often it is asked about again; a cancelled
/// one is never joined through, even once approved. The approver's count of
/// waiting requests follows each.
#[tokio::test(start_paused = true)]
async fn a_pending_request_joins_by_itself_once_approved() {
    let base = test_now_ms();
    let owner = TestAccount::create("g35-owner").await;
    let joiner = TestAccount::create("g35-joiner").await;
    let refused_one = TestAccount::create("g35-refused").await;
    let cancelling = TestAccount::create("g35-cancelling").await;
    let (room_id, _channel_id, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        base,
    );
    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let waiting_rows = |account: &TestAccount| {
        account
            .app
            .scoped_rooms()
            .pending_joins(test_now_ms())
            .expect("read the pending joins")
    };
    let counts = || {
        owner
            .app
            .scoped_rooms()
            .pending_join_request_counts(test_now_ms())
            .expect("count the waiting requests")
    };

    // The joiner asks, and its runtime stops before anyone decides.
    let joiner_runtime = spawn_runtime(&joiner, &network);
    let asked = joiner_runtime
        .redeem_join_link(link.clone(), Some("Ada".to_owned()), None)
        .await
        .expect("the request is sent");
    assert_eq!(asked, ScopedJoinLinkRedemption::RequestPending(room_id));
    let _ = joiner_runtime.shutdown().await;
    let rows = waiting_rows(&joiner);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].room_id, room_id);
    assert!(!rows[0].declined);
    wait_for(|| has_pending(&owner, room_id)).await;
    assert_eq!(counts(), vec![(room_id, 1)]);

    owner
        .app
        .scoped_rooms()
        .approve_join_request(&owner.device, room_id, joiner.account_id(), base + 1_000)
        .expect("the owner approves");
    assert!(counts().is_empty());
    // A new start asks again by itself and joins.
    let joiner_runtime = spawn_runtime(&joiner, &network);
    wait_for(|| {
        governance::state(&joiner.app, room_id)
            .is_ok_and(|state| state.is_member(joiner.account_id()))
    })
    .await;
    wait_for(|| waiting_rows(&joiner).is_empty()).await;

    // A denied request turns declined and stays so.
    let refused_runtime = spawn_runtime(&refused_one, &network);
    refused_runtime
        .redeem_join_link(link.clone(), None, None)
        .await
        .expect("the request is sent");
    wait_for(|| has_pending(&owner, room_id)).await;
    owner
        .app
        .scoped_rooms()
        .deny_join_request(room_id, refused_one.account_id())
        .expect("the owner denies");
    wait_for(|| {
        waiting_rows(&refused_one)
            .first()
            .is_some_and(|row| row.declined)
    })
    .await;
    assert!(!has_pending(&owner, room_id), "asking again stores nothing");
    assert!(
        refused_one
            .app
            .scoped_rooms()
            .cancel_pending_join(room_id)
            .expect("dismiss the refusal")
    );
    assert!(waiting_rows(&refused_one).is_empty());

    // A cancelled request is not joined through once approved.
    let cancelling_runtime = spawn_runtime(&cancelling, &network);
    cancelling_runtime
        .redeem_join_link(link, None, None)
        .await
        .expect("the request is sent");
    wait_for(|| has_pending(&owner, room_id)).await;
    assert!(
        cancelling
            .app
            .scoped_rooms()
            .cancel_pending_join(room_id)
            .expect("cancel")
    );
    owner
        .app
        .scoped_rooms()
        .approve_join_request(
            &owner.device,
            room_id,
            cancelling.account_id(),
            base + 2_000,
        )
        .expect("the owner approves late");
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert!(
        governance::state(&cancelling.app, room_id)
            .map_or(true, |state| !state.is_member(cancelling.account_id()))
    );

    let _ = cancelling_runtime.shutdown().await;
    let _ = refused_runtime.shutdown().await;
    let _ = joiner_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// A redemption by an account that is already a member -- its first answer
/// lost, or the join finished in the background (#35) -- joins at once:
/// the member needs no answer from the link device, whose second dial of
/// the same pair the double-dial rule could close (swarm 2026-10-18 s5),
/// and which may be offline by then.
#[tokio::test(start_paused = true)]
async fn a_member_redeeming_its_link_again_is_joined() {
    let base = test_now_ms();
    let owner = TestAccount::create("join-again-owner").await;
    let requester = TestAccount::create("join-again-requester").await;
    let (room_id, channel_id, link) =
        owner_creates_space_with_history_and_join_link(&owner, RoomScopedJoinPolicy::OPEN, base);
    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&owner, &network);
    let requester_runtime = spawn_runtime(&requester, &network);

    let first = requester_runtime
        .redeem_join_link(link.clone(), None, None)
        .await
        .expect("the first redemption succeeds");
    assert_eq!(first, ScopedJoinLinkRedemption::Joined(room_id));
    wait_for(|| has_message_text(&requester, room_id, channel_id, "before you joined")).await;

    let _ = owner_runtime.shutdown().await;
    for _ in 0..2 {
        let again = requester_runtime
            .redeem_join_link(link.clone(), None, None)
            .await
            .expect("redeeming again succeeds");
        assert_eq!(again, ScopedJoinLinkRedemption::Joined(room_id));
    }

    let _ = requester_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn p8_expired_relay_entries_do_not_resurrect_or_block_a_fresh_request() {
    use hub_core::room_scoped_session::RoomScopedRelayedJoinRequest;
    let owner = TestAccount::create("p8-relay-owner").await;
    let old = TestAccount::create("p8-relay-old").await;
    let fresh = TestAccount::create("p8-relay-fresh").await;
    let now = super::voice_presence::presence_now_ms().unwrap();
    let (room, _, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::APPROVAL,
        now - hub_store::OUTGOING_JOIN_LIFETIME_MS - 20_000,
    );
    let topic = hub_core::room_scope::derive_room_scope_id(&authoring::space_scope(room)).unwrap();
    let sign = |who: &TestAccount, at| {
        super::join::sign_link_request(
            &who.app,
            &who.device,
            room,
            link.link_operation_id(),
            None,
            None,
            at,
        )
        .unwrap()
    };
    let expired = sign(&old, now - hub_store::OUTGOING_JOIN_LIFETIME_MS - 10_000);
    let request = sign(&fresh, now);
    super::join_request_relay::received(
        &owner.app,
        room,
        owner.account_id(),
        topic,
        vec![
            RoomScopedRelayedJoinRequest {
                request: expired.clone(),
                denied: false,
            },
            RoomScopedRelayedJoinRequest {
                request: request.clone(),
                denied: false,
            },
        ],
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_join_request(room, old.account_id())
            .unwrap()
            .is_none()
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_join_request(room, fresh.account_id())
            .unwrap()
            .is_some()
    );
    // Simulate P6 expiry/eviction without depending on its branch's API.
    owner
        .app
        .store()
        .remove_room_scoped_join_request(room, fresh.account_id())
        .unwrap();
    super::join_request_relay::received(
        &owner.app,
        room,
        owner.account_id(),
        topic,
        vec![RoomScopedRelayedJoinRequest {
            request: expired,
            denied: false,
        }],
    );
    assert!(
        owner
            .app
            .scoped_rooms()
            .pending_join_requests(room, now)
            .unwrap()
            .is_empty()
    );
    super::join_request_relay::received(
        &owner.app,
        room,
        owner.account_id(),
        topic,
        vec![RoomScopedRelayedJoinRequest {
            request,
            denied: false,
        }],
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_join_request(room, fresh.account_id())
            .unwrap()
            .is_some()
    );
}

#[tokio::test(start_paused = true)]
async fn invalid_join_name_and_note_are_rejected_before_dialing() {
    let owner = TestAccount::create("invalid-input-owner").await;
    let requester = TestAccount::create("invalid-input-requester").await;
    let (room_id, _, link) = owner_creates_space_with_history_and_join_link(
        &owner,
        RoomScopedJoinPolicy::OPEN,
        test_now_ms(),
    );
    let network = MemoryNetwork::new();
    // No owner listener: reaching the dial would report a transport error.
    let runtime = spawn_runtime(&requester, &network);
    for (name, note, byte_limit) in [
        (Some("x".repeat(1_000)), None, true),
        (None, Some("x".repeat(10_000)), true),
        (Some("bad\nname".to_owned()), None, false),
        (None, Some("bad\tnote".to_owned()), false),
        (None, Some("x".repeat(281)), false),
    ] {
        let result = runtime.redeem_join_link(link.clone(), name, note).await;
        let expected = if byte_limit {
            matches!(
                result,
                Err(ScopedJoinLinkRedemptionError::JoinRefused(
                    ScopedJoinError::Limit(_)
                ))
            )
        } else {
            matches!(
                result,
                Err(ScopedJoinLinkRedemptionError::JoinRefused(
                    ScopedJoinError::Crypto(hub_crypto::CryptoError::InvalidProtocolBody)
                ))
            )
        };
        assert!(
            expected,
            "invalid input must win over the unreachable endpoint: {result:?}"
        );
    }
    // With the owner listening, the same requester joins through the same link with text that
    // fits: the refusals above came from the text alone.
    let owner_runtime = spawn_runtime(&owner, &network);
    let joined = runtime
        .redeem_join_link(link, Some(" Ada ".to_owned()), Some("Hi\nthere".to_owned()))
        .await
        .expect("text that fits joins");
    assert_eq!(joined, ScopedJoinLinkRedemption::Joined(room_id));
    let _ = owner_runtime.shutdown().await;
    let _ = runtime.shutdown().await;
}
