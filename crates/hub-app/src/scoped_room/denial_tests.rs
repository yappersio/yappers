//! In-process tests for ADR 0055 plan slice S31b: kick, ban, unban and
//! leave on [`super::ScopedRoomUseCases`], their refusals, what the
//! projection shows afterwards, and how sessions treat a removed member.
//!
//! Most tests move data between accounts with
//! [`super::ScopedRoomUseCases::import_operations`], exactly like
//! `tests.rs`, so every admission step is explicit; the session tests run
//! over `hub_net::MemoryNetwork` like `sync_tests.rs` and
//! `session_runtime_tests.rs`. `TestAccount` and the session helpers are
//! trimmed copies of those modules' own, per their doc comments about
//! copying rather than sharing helpers across sibling test modules.
//! Runtime-driven tests author against [`test_now_ms`] -- the issuing
//! runtime's handshake reads the real clock however paused this test's own
//! timers are -- and every other test against small constants.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType, RoomScopedDenialKind,
    },
    room_scoped_session::{ROOM_SCOPED_SESSION_ALPN, RoomScopedCloseCode},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener};
use hub_room::{GovernanceState, ScopedChainCutoffs, ScopedRejectReason};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector};

use super::{
    ScopedAdmissionReport, ScopedJoinRequestError, ScopedMessageContent, ScopedMessagePageRequest,
    ScopedMessageView, ScopedRoomError, ScopedRoomSessionRuntime, ScopedSessionError, authoring,
    establish_and_join_scoped_session, governance, scoped_session_accept, scoped_session_initiate,
    sync,
};

const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`, with an owned `Arc<DeviceKeyBundle>` a session or runtime can
/// hold -- obtained, like `session_runtime_tests.rs`'s own, by binding one
/// throwaway `LocalOnly` endpoint purely to move the device out of its vault
/// session.
/// Webxdc S5's channel mini app tests run on this file's members fixture.
#[path = "app_lane_tests.rs"]
mod app_lane_tests;
/// Webxdc S6's app room tests run on the same fixture.
#[path = "app_room_tests.rs"]
mod app_room_tests;
/// Hunt lane `apps` (2026-11-21): failing proofs, ignored with their ids.
#[path = "hunt_apps_tests.rs"]
mod hunt_apps_tests;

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

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, and requires nothing to be rejected.
fn import_scope(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    scope: RoomScopeIdBody,
) -> ScopedAdmissionReport {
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
    report
}

/// Creates a Space and one channel as `owner`, then admits every account in
/// `members` as a member holding access to that channel -- each importing
/// only what its own join needs -- and, once everyone has joined, imports
/// the owner's whole Space and channel scopes into every member, so each
/// starts from the owner's own view. Every pair registers the other's
/// account authority first: a join imports the Space scope, which already
/// holds the earlier members' acceptances. Consumes
/// `base_ms ..= base_ms + 20 + 40 * members.len()`.
fn room_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    room_with_members_in(owner, members, base_ms, RoomChannelType::TEXT)
}

/// [`room_with_members`] with a channel of `channel_type` (webxdc S6: an app
/// room).
fn room_with_members_in(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
    channel_type: RoomChannelType,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app
                        .scoped_rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
    }
    let channel_id = if channel_type == RoomChannelType::TEXT {
        owner
            .app
            .scoped_rooms()
            .create_channel(&owner.device, room_id, "general", base_ms + 10)
    } else {
        owner.app.scoped_rooms().create_channel_of_type(
            &owner.device,
            room_id,
            "general",
            channel_type,
            None,
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            base_ms + 10,
        )
    }
    .expect("create channel");

    let mut step_ms = base_ms + 20;
    for member in members {
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room_id, member.account_id(), step_ms)
            .expect("invite member");
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        let request = member
            .app
            .scoped_rooms()
            .request_join(&member.device, &ticket, step_ms + 10)
            .expect("build join request");
        let acceptance = member
            .app
            .scoped_rooms()
            .accept_join(&member.device, &ticket, request, step_ms + 20)
            .expect("member accepts the invite");
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                &owner.device,
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: acceptance.unsigned.operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 30,
            )
            .expect("grant channel access");
        step_ms += 40;
    }
    // The channel's keys ride the owner's lane (ADR 0055 plan slice S46a).
    let owner_membership = space_state(owner, room_id)
        .channel_lane_basis(channel_id, owner.account_id())
        .expect("the owner reads the channel");
    let owner_lane =
        authoring::writer_scope(room_id, channel_id, owner.account_id(), owner_membership);
    for member in members {
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        import_scope(
            owner,
            member,
            room_id,
            authoring::channel_scope(room_id, channel_id),
        );
        import_scope(owner, member, room_id, owner_lane);
    }
    (room_id, channel_id)
}

fn space_state(account: &TestAccount, room_id: RoomId) -> Arc<GovernanceState> {
    governance::state(&account.app, room_id).expect("read the Space's governance")
}

/// The membership incarnation `subject` writes under in `channel_id` -- its
/// current writer lane there (ADR 0055 plan slice S34b) -- as `account` sees
/// it.
fn current_lane(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject: AccountId,
) -> RoomOperationId {
    space_state(account, room_id)
        .channel_lane_basis(channel_id, subject)
        .expect("the subject holds channel access")
}

/// `device`'s cutoff in `cutoffs`: its chain in the enclosing scope for a
/// `None` lane, its writer lane under that membership incarnation otherwise.
fn chain_cutoff(
    cutoffs: &ScopedChainCutoffs,
    lane: Option<RoomOperationId>,
    device: &DeviceKeyBundle,
) -> u64 {
    cutoffs.cutoff(lane, device.device_id(), device.generation())
}

/// Every message `account` lists in `channel_id`, oldest first.
fn channel_messages(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<ScopedMessageView> {
    super::test_support::finish_deferred_index(&account.app, room_id);
    let mut page = account
        .app
        .scoped_rooms()
        .messages(
            &account.device,
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .expect("read the channel's messages")
        .messages;
    page.reverse();
    page
}

fn text_of(view: &ScopedMessageView) -> Option<&str> {
    match &view.content {
        ScopedMessageContent::Available { text, .. } => text.as_deref(),
        _ => None,
    }
}

/// Whether `account` currently shows `text` in `channel_id`, written by
/// `author`. Never panics, so a poll can call it before access arrives.
fn shows_text(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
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
    page.messages
        .iter()
        .any(|view| view.author_account_id == author && text_of(view) == Some(text))
}

fn unread_count(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> u32 {
    account
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the Space's channels")
        .into_iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("the channel is listed")
        .unread_count
}

fn member_ids(account: &TestAccount, room_id: RoomId) -> Vec<AccountId> {
    account
        .app
        .scoped_rooms()
        .space_members(room_id)
        .expect("list the Space's members")
        .into_iter()
        .map(|member| member.account_id)
        .collect()
}

/// Polls `condition` every 10 virtual ms until it holds, bounded by
/// [`WAIT_FOR_HARD_BOUND`] of virtual time. Copied from `sync_tests.rs`.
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

/// Polls `runtime`'s live sessions in `room_id` until their peers are
/// exactly `expected` -- one cheap command round trip per poll -- bounded
/// like [`wait_for`].
async fn wait_for_connected_peers(
    runtime: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    expected: &[AccountId],
) {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        if runtime.connected_peers(room_id).await == expected {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "connected peers never became {expected:?} within {WAIT_FOR_HARD_BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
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

/// Drives `listener`'s accept loop by hand, completing the handshake (and,
/// for a joining peer, the join exchange) for every inbound link and
/// counting each in `dial_count`. Copied from `session_runtime_tests.rs`.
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

/// A dialable hint naming `endpoint_id` at one loopback address -- what an
/// issuing device attaches from its own live endpoint before sharing a
/// ticket (ADR 0055 plan slice S17b; `invite` itself attaches none). Copied
/// from `session_runtime_tests.rs`: `MemoryNetwork` routes by endpoint id
/// alone and never reads the address.
fn loopback_endpoint_hint(id: hub_core::ids::IrohEndpointId) -> super::ScopedEndpointHint {
    let loopback = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 4_433));
    let address = hub_net::endpoint_addr_from_id(id)
        .expect("an account's endpoint id is a valid key")
        .with_ip_addr(loopback);
    super::ScopedEndpointHint::from_endpoint_addr(&address).expect("a loopback hint")
}

/// A kick authors the Space denial and, in the same batch, a cutoff record
/// in the one channel where the kicked member holds a lane; a message the
/// member wrote concurrently with the kick, above the record's cutoff, is
/// admitted without effect and never shown, counted or found, while the
/// one at the cutoff stays, with its author. A second member that already
/// showed both admits the same result from the owner's operations: both
/// wait, not yet available, until the channel's record arrives, and then
/// the concurrent one disappears.
#[tokio::test]
async fn kick_keeps_messages_at_the_cutoff_and_drops_a_concurrent_one_above_it() {
    let owner = TestAccount::create("s31b-kick-owner").await;
    let bob = TestAccount::create("s31b-kick-bob").await;
    let carol = TestAccount::create("s31b-kick-carol").await;
    let bob_account = bob.account_id();
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let staff_channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "staff", 1_500)
        .expect("create a channel bob holds no lane in");

    bob.app
        .scoped_rooms()
        .ensure_writer_lane(&bob.device, room_id, channel_id, 2_000)
        .expect("open bob's writer lane");
    let kept = bob
        .app
        .scoped_rooms()
        .send_text(&bob.device, room_id, channel_id, "kept message", 2_010)
        .expect("bob sends a message");
    let bob_membership = current_lane(&bob, room_id, channel_id, bob_account);
    let bob_lane = authoring::writer_scope(room_id, channel_id, bob_account, bob_membership);
    import_scope(&bob, &owner, room_id, bob_lane);
    // Written before bob hears of the kick: carol receives it, the owner
    // does not before kicking.
    let concurrent = bob
        .app
        .scoped_rooms()
        .send_text(
            &bob.device,
            room_id,
            channel_id,
            "concurrent message",
            2_020,
        )
        .expect("bob sends a concurrent message");
    import_scope(&bob, &carol, room_id, bob_lane);
    let shown_before = channel_messages(&carol, room_id, channel_id);
    let texts_before: Vec<Option<&str>> = shown_before.iter().map(text_of).collect();
    assert_eq!(
        texts_before,
        vec![Some("kept message"), Some("concurrent message")]
    );
    assert_eq!(unread_count(&carol, room_id, channel_id), 2);

    let bob_membership = space_state(&owner, room_id)
        .membership(bob_account)
        .expect("bob is a member");
    let kick_id = owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, bob_account, 3_000)
        .expect("owner kicks bob");
    super::test_support::finish_deferred_index(&owner.app, room_id);

    let owner_space = space_state(&owner, room_id);
    assert!(!owner_space.is_member(bob_account));
    let kick = owner_space.denial(kick_id).expect("the kick has effect");
    assert_eq!(kick.kind, RoomScopedDenialKind::GRANT_REVOKED);
    assert!(kick.ended.contains(&bob_membership));
    assert_eq!(
        chain_cutoff(&kick.cutoffs, None, &bob.device),
        1,
        "the kick keeps bob's acceptance, the one Space operation of his the owner admitted"
    );
    let root = owner_space
        .automatic_cut_root(kick_id)
        .expect("the kick signs its frontier");
    let opening = owner
        .app
        .store()
        .room_cut_proof(
            root,
            hub_core::room_cut::CutChain {
                scope: bob_lane,
                account: bob_account,
                device: bob.device.device_id(),
                generation: bob.device.generation(),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        opening.tip.unwrap().seq,
        2,
        "the committed OPENED and kept message"
    );
    assert!(
        owner_space
            .revocation_record(kick_id, channel_id, bob_account)
            .is_none()
    );
    assert!(
        space_state(&owner, room_id)
            .revocation_record(kick_id, staff_channel_id, bob_account)
            .is_none(),
        "no record where bob holds no lane"
    );
    let mut remaining = vec![owner.account_id(), carol.account_id()];
    remaining.sort();
    assert_eq!(member_ids(&owner, room_id), remaining);

    // Bob's concurrent message arrives after the kick: admitted as evidence
    // without effect, never shown, counted or found.
    let report = import_scope(&bob, &owner, room_id, bob_lane);
    assert!(report.admitted.contains(&concurrent.operation_id));
    super::test_support::finish_deferred_index(&owner.app, room_id);
    assert_eq!(
        super::index::current_standing(&owner.app, room_id, kept.operation_id).unwrap(),
        Some(super::index::ContentStanding::Effective)
    );
    assert!(
        authoring::find_scope_operation(owner.app.store(), bob_lane, concurrent.operation_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        super::index::current_standing(&owner.app, room_id, concurrent.operation_id).unwrap(),
        Some(super::index::ContentStanding::NoEffect(
            ScopedRejectReason::AfterDenialCutoff
        ))
    );
    let shown = channel_messages(&owner, room_id, channel_id);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].create_operation_id, kept.operation_id);
    assert_eq!(shown[0].author_account_id, bob_account);
    assert_eq!(text_of(&shown[0]), Some("kept message"));
    assert_eq!(unread_count(&owner, room_id, channel_id), 1);
    let search = |query: &str| {
        owner
            .app
            .scoped_rooms()
            .search_messages(&owner.device, room_id, channel_id, query, None, 10)
            .expect("search the channel")
            .results
            .len()
    };
    assert_eq!(search("kept"), 1);
    assert_eq!(search("concurrent"), 0);

    // Carol learns the kick before its opening: both of bob's messages wait,
    // shown as not yet available and not counted unread.
    import_scope(&owner, &carol, room_id, authoring::space_scope(room_id));
    assert!(!space_state(&carol, room_id).is_member(bob_account));
    let waiting = channel_messages(&carol, room_id, channel_id);
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    assert!(
        waiting
            .iter()
            .all(|view| view.content == ScopedMessageContent::ContentPending),
        "{waiting:?}"
    );
    assert_eq!(unread_count(&carol, room_id, channel_id), 0);

    // Cache the verified opening, then lose the reconstructed actor before
    // it is indexed: startup must recover this durable obligation without a peer.
    carol
        .app
        .store()
        .accept_room_cut_proof(
            hub_core::room_cut::CutChain {
                scope: bob_lane,
                account: bob_account,
                device: bob.device.device_id(),
                generation: bob.device.generation(),
            },
            &opening,
        )
        .unwrap();
    governance::reload(&carol.app, room_id);
    assert!(super::automatic_cuts::reconcile_local_chunk(&carol.app, room_id).unwrap());
    super::test_support::finish_deferred_index(&carol.app, room_id);
    assert!(
        carol
            .app
            .store()
            .pending_room_cut_openings(room_id, 1)
            .unwrap()
            .is_empty()
    );
    let settled = channel_messages(&carol, room_id, channel_id);
    assert_eq!(settled.len(), 1, "{settled:?}");
    assert_eq!(settled[0].create_operation_id, kept.operation_id);
    assert_eq!(text_of(&settled[0]), Some("kept message"));
    assert_eq!(settled[0].author_account_id, bob_account);
    assert_eq!(
        super::index::current_standing(&carol.app, room_id, concurrent.operation_id).unwrap(),
        Some(super::index::ContentStanding::NoEffect(
            ScopedRejectReason::AfterDenialCutoff
        ))
    );
    assert_eq!(unread_count(&carol, room_id, channel_id), 1);
}

/// A ban cuts bob's lane like a kick; an invite is refused while it holds;
/// the unban names it, a second unban finds nothing to lift, and a fresh
/// invite then founds a new membership whose new lane the old cutoff does
/// not touch -- while the old lane stays cut.
/// SEC-1: the first loss after the window rotates in its batch; the next one,
/// inside the window, leaves an owed rotation due 60 s after it, and a later
/// loss of the same raid does not move that due time.
#[tokio::test]
async fn a_loss_inside_the_window_owes_one_rotation_and_keeps_its_first_due_time() {
    let owner = TestAccount::create("sec1-owed-owner").await;
    let bob = TestAccount::create("sec1-owed-bob").await;
    let carol = TestAccount::create("sec1-owed-carol").await;
    let dave = TestAccount::create("sec1-owed-dave").await;
    let room_id = room_with_members(&owner, &[&bob, &carol, &dave], 1_000).0;
    let line = space_state(&owner, room_id).space_line();
    let epoch_before = owner
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, line)
        .expect("read the line's current epoch");

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, bob.account_id(), 700_000)
        .expect("the first kick rotates in its batch");
    let epoch_after_first = owner
        .app
        .scoped_rooms()
        .channel_current_epoch_id(room_id, line)
        .expect("read the line's current epoch");
    assert_ne!(epoch_after_first, epoch_before);
    assert!(
        owner
            .app
            .store()
            .room_scoped_owed_rotations_due(room_id, u64::MAX)
            .expect("read the owed rotations")
            .is_empty(),
        "a batch that rotated owes nothing"
    );

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, carol.account_id(), 760_000)
        .expect("the second kick waits");
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(820_000)
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotations_due(room_id, 819_999)
            .expect("read the owed rotations"),
        Vec::new()
    );

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, dave.account_id(), 770_000)
        .expect("the third kick joins the first debt");
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotation_earliest(room_id)
            .expect("read the owed rotation"),
        Some(820_000),
        "a later loss keeps the earlier due time"
    );
    assert_eq!(
        owner
            .app
            .store()
            .room_scoped_owed_rotations_due(room_id, 820_000)
            .expect("read the owed rotations")
            .into_iter()
            .map(|(line, _)| line)
            .collect::<Vec<_>>(),
        vec![line]
    );
}

#[tokio::test]
async fn unban_and_a_fresh_invite_found_a_new_membership_the_old_cutoffs_leave_alone() {
    let owner = TestAccount::create("s31b-ban-owner").await;
    let bob = TestAccount::create("s31b-ban-bob").await;
    let bob_account = bob.account_id();
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);

    bob.app
        .scoped_rooms()
        .ensure_writer_lane(&bob.device, room_id, channel_id, 2_000)
        .expect("open bob's writer lane");
    bob.app
        .scoped_rooms()
        .send_text(&bob.device, room_id, channel_id, "before the ban", 2_010)
        .expect("bob sends a message");
    let old_membership = current_lane(&bob, room_id, channel_id, bob_account);
    let old_lane = authoring::writer_scope(room_id, channel_id, bob_account, old_membership);
    import_scope(&bob, &owner, room_id, old_lane);
    let lost = bob
        .app
        .scoped_rooms()
        .send_text(&bob.device, room_id, channel_id, "during the ban", 2_020)
        .expect("bob sends a message the ban's author never saw");
    let first_membership = space_state(&owner, room_id)
        .membership(bob_account)
        .expect("bob is a member");

    let ban_id = owner
        .app
        .scoped_rooms()
        .ban_member(&owner.device, room_id, bob_account, None, 3_000)
        .expect("owner bans bob");
    let owner_space = space_state(&owner, room_id);
    assert!(owner_space.is_banned(bob_account));
    assert!(!owner_space.is_member(bob_account));
    assert_eq!(
        owner_space.denial(ban_id).map(|ban| ban.kind),
        Some(RoomScopedDenialKind::ACCOUNT_BANNED)
    );
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room_id, bob_account, 3_010),
        Err(ScopedRoomError::AccountBanned { account_id, .. }) if account_id == bob_account
    ));

    owner
        .app
        .scoped_rooms()
        .unban_member(&owner.device, room_id, bob_account, 3_020)
        .expect("owner unbans bob");
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .unban_member(&owner.device, room_id, bob_account, 3_030),
        Err(ScopedRoomError::NotBanned { account_id, .. }) if account_id == bob_account
    ));
    let owner_space = space_state(&owner, room_id);
    assert!(!owner_space.is_banned(bob_account));
    assert!(
        !owner_space.is_member(bob_account),
        "an unban restores no membership"
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, bob_account, 3_040)
        .expect("owner invites bob again after the unban");
    import_scope(&owner, &bob, room_id, authoring::space_scope(room_id));
    let request = bob
        .app
        .scoped_rooms()
        .request_join(&bob.device, &ticket, 3_050)
        .expect("build bob's join request");
    let rejoin = bob
        .app
        .scoped_rooms()
        .accept_join(&bob.device, &ticket, request, 3_060)
        .expect("bob accepts the fresh invite");
    assert_eq!(
        rejoin.unsigned.id_body.previous_operation_id,
        Some(first_membership),
        "a rejoin continues bob's own Space-scope chain"
    );
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![rejoin.clone()], Vec::new())
        .expect("owner imports the rejoin");
    assert!(report.admitted.contains(&rejoin.unsigned.operation_id));
    assert_eq!(
        space_state(&owner, room_id).membership(bob_account),
        Some(rejoin.unsigned.operation_id)
    );

    let new_membership = rejoin.unsigned.operation_id;
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: bob_account,
                membership_operation_id: new_membership,
            },
            RoomChannelAccessMode::READ_WRITE,
            3_070,
        )
        .expect("owner grants bob's new membership the channel");
    // ADR 0055 plan slice S34b: bob writes in the lane of its new
    // incarnation, a lane of its own beside the old one.
    assert_ne!(new_membership, old_membership);
    assert_eq!(
        current_lane(&owner, room_id, channel_id, bob_account),
        new_membership
    );
    import_scope(
        &owner,
        &bob,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    // The grant's key, and the rotation's before it, ride the owner's lane
    // (ADR 0055 plan slice S46a).
    let owner_membership = current_lane(&owner, room_id, channel_id, owner.account_id());
    import_scope(
        &owner,
        &bob,
        room_id,
        authoring::writer_scope(room_id, channel_id, owner.account_id(), owner_membership),
    );
    bob.app
        .scoped_rooms()
        .ensure_writer_lane(&bob.device, room_id, channel_id, 3_080)
        .expect("open bob's new writer lane");
    let fresh = bob
        .app
        .scoped_rooms()
        .send_text(&bob.device, room_id, channel_id, "after the rejoin", 3_090)
        .expect("bob sends in his new lane");

    import_scope(&bob, &owner, room_id, old_lane);
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::writer_scope(room_id, channel_id, bob_account, new_membership),
    );
    super::test_support::finish_deferred_index(&owner.app, room_id);
    assert_eq!(
        super::index::current_standing(&owner.app, room_id, fresh.operation_id).unwrap(),
        Some(super::index::ContentStanding::Effective)
    );
    assert!(
        authoring::find_scope_operation(owner.app.store(), old_lane, lost.operation_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        super::index::current_standing(&owner.app, room_id, lost.operation_id).unwrap(),
        Some(super::index::ContentStanding::NoEffect(
            ScopedRejectReason::AfterDenialCutoff
        ))
    );
    let shown = channel_messages(&owner, room_id, channel_id);
    let texts: Vec<Option<&str>> = shown.iter().map(text_of).collect();
    assert_eq!(
        texts,
        vec![Some("before the ban"), Some("after the rejoin")]
    );
}

/// A leave ends the leaver's membership and states nothing in channels
/// (P-SPACE-AUTHZ decision D3): its device refuses every further write, the Space leaves its list, the owner
/// admits the leave and still shows what the leaver wrote -- and, a leave
/// being no ban, may invite it again.
#[tokio::test]
async fn leave_ends_the_membership_and_keeps_what_the_leaver_wrote() {
    let owner = TestAccount::create("s31b-leave-owner").await;
    let bob = TestAccount::create("s31b-leave-bob").await;
    let bob_account = bob.account_id();
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);

    bob.app
        .scoped_rooms()
        .ensure_writer_lane(&bob.device, room_id, channel_id, 2_000)
        .expect("open bob's writer lane");
    bob.app
        .scoped_rooms()
        .send_text(&bob.device, room_id, channel_id, "goodbye", 2_010)
        .expect("bob sends a message");
    let bob_membership = current_lane(&bob, room_id, channel_id, bob_account);
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::writer_scope(room_id, channel_id, bob_account, bob_membership),
    );

    let leave_id = bob
        .app
        .scoped_rooms()
        .leave_space(&bob.device, room_id, 3_000)
        .expect("bob leaves");
    assert!(
        space_state(&bob, room_id)
            .automatic_cut_root(leave_id)
            .is_some(),
        "a voluntary leave signs its observed prefix"
    );
    assert!(
        bob.app
            .scoped_rooms()
            .list_spaces()
            .expect("list bob's Spaces")
            .iter()
            .all(|space| space.room_id != room_id),
        "the Space leaves the leaver's own list"
    );
    assert!(matches!(
        bob.app
            .scoped_rooms()
            .send_text(&bob.device, room_id, channel_id, "too late", 3_010),
        Err(ScopedRoomError::NotSpaceMember { account_id, .. }) if account_id == bob_account
    ));
    assert!(matches!(
        bob.app
            .scoped_rooms()
            .leave_space(&bob.device, room_id, 3_020),
        Err(ScopedRoomError::NotSpaceMember { .. })
    ));

    import_scope(&bob, &owner, room_id, authoring::space_scope(room_id));
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let owner_space = space_state(&owner, room_id);
    assert!(!owner_space.is_member(bob_account));
    assert!(!owner_space.is_banned(bob_account));
    assert_eq!(
        owner_space.denial(leave_id).map(|leave| leave.kind),
        Some(RoomScopedDenialKind::MEMBER_LEFT)
    );
    assert!(
        space_state(&owner, room_id)
            .revocation_record(leave_id, channel_id, bob_account)
            .is_none(),
        "a leave states nothing in channels"
    );
    assert_eq!(member_ids(&owner, room_id), vec![owner.account_id()]);
    super::automatic_cuts::relay_for_tests(&bob.app, &owner.app, room_id, true);
    let shown = channel_messages(&owner, room_id, channel_id);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].author_account_id, bob_account);
    assert_eq!(text_of(&shown[0]), Some("goodbye"));
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .kick_member(&owner.device, room_id, bob_account, 3_030),
        Err(ScopedRoomError::NotSpaceMember { account_id, .. }) if account_id == bob_account
    ));
    owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, bob_account, 3_040)
        .expect("a leave is no ban: the owner may invite bob again");
}

/// Every refusal is typed and decided before anything is signed: nothing
/// reaches the Space scope. A removed member's own device then refuses
/// every further write to the Space.
#[tokio::test]
async fn denial_refusals_are_typed_and_author_nothing() {
    let owner = TestAccount::create("s31b-refuse-owner").await;
    let bob = TestAccount::create("s31b-refuse-bob").await;
    let carol = TestAccount::create("s31b-refuse-carol").await;
    let owner_account = owner.account_id();
    let carol_account = carol.account_id();
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let space_operation_count = |account: &TestAccount| {
        authoring::fetch_scope_operations(account.app.store(), authoring::space_scope(room_id))
            .expect("read the Space scope")
            .len()
    };
    let bob_before = space_operation_count(&bob);
    let owner_before = space_operation_count(&owner);
    let use_cases = bob.app.scoped_rooms();
    let rejected = |result: Result<RoomOperationId, ScopedRoomError>,
                    reason: ScopedRejectReason| {
        matches!(result, Err(ScopedRoomError::Rejected(actual)) if actual == reason)
    };

    assert!(rejected(
        use_cases.kick_member(&bob.device, room_id, carol_account, 2_000),
        ScopedRejectReason::KickPermissionDenied
    ));
    assert!(rejected(
        use_cases.ban_member(&bob.device, room_id, carol_account, None, 2_010),
        ScopedRejectReason::BanPermissionDenied
    ));
    assert!(rejected(
        use_cases.unban_member(&bob.device, room_id, carol_account, 2_020),
        ScopedRejectReason::UnbanPermissionDenied
    ));
    assert!(rejected(
        use_cases.kick_member(&bob.device, room_id, owner_account, 2_030),
        ScopedRejectReason::OwnerCannotBeDenied
    ));
    assert!(rejected(
        use_cases.ban_member(&bob.device, room_id, owner_account, None, 2_040),
        ScopedRejectReason::OwnerCannotBeDenied
    ));
    let owner_use_cases = owner.app.scoped_rooms();
    assert!(rejected(
        owner_use_cases.leave_space(&owner.device, room_id, 2_050),
        ScopedRejectReason::OwnerCannotBeDenied
    ));
    assert!(rejected(
        owner_use_cases.kick_member(&owner.device, room_id, owner_account, 2_060),
        ScopedRejectReason::InvalidDenialContext
    ));
    assert!(matches!(
        owner_use_cases.unban_member(&owner.device, room_id, carol_account, 2_070),
        Err(ScopedRoomError::NotBanned { account_id, .. }) if account_id == carol_account
    ));
    let stranger = AccountId::from_bytes([0x5a; 32]);
    assert!(matches!(
        owner_use_cases.kick_member(&owner.device, room_id, stranger, 2_080),
        Err(ScopedRoomError::NotSpaceMember { account_id, .. }) if account_id == stranger
    ));
    assert_eq!(space_operation_count(&bob), bob_before);
    assert_eq!(space_operation_count(&owner), owner_before);

    owner_use_cases
        .ban_member(&owner.device, room_id, carol_account, None, 2_090)
        .expect("owner bans carol");
    let after_ban = space_operation_count(&owner);
    assert_eq!(
        after_ban,
        owner_before + 1,
        "the accepted denial alone: its rotation waits for the sweep or a send"
    );
    assert!(matches!(
        owner_use_cases.ban_member(&owner.device, room_id, carol_account, None, 2_100),
        Err(ScopedRoomError::AccountBanned { account_id, .. }) if account_id == carol_account
    ));
    assert_eq!(
        space_operation_count(&owner),
        after_ban,
        "the refused repeat authors nothing"
    );

    // Carol's own device learns of the ban: it writes nothing more there.
    import_scope(&owner, &carol, room_id, authoring::space_scope(room_id));
    let carol_use_cases = carol.app.scoped_rooms();
    let not_member = |result: Result<(), ScopedRoomError>| {
        matches!(
            result,
            Err(ScopedRoomError::NotSpaceMember { account_id, .. }) if account_id == carol_account
        )
    };
    assert!(not_member(
        carol_use_cases
            .send_text(&carol.device, room_id, channel_id, "still here?", 3_000)
            .map(|_| ())
    ));
    assert!(not_member(
        carol_use_cases
            .invite(&carol.device, room_id, stranger, 3_010)
            .map(|_| ())
    ));
    assert!(not_member(
        carol_use_cases
            .create_category(&carol.device, room_id, "mine", 3_020)
            .map(|_| ())
    ));
    assert!(not_member(
        carol_use_cases
            .leave_space(&carol.device, room_id, 3_030)
            .map(|_| ())
    ));
}

/// An account under an effective ban is refused an invite, a stored join
/// request and its own acceptance of an invite it held from before the
/// ban.
#[tokio::test]
async fn banned_account_is_refused_an_invite_a_join_request_and_an_acceptance() {
    let owner = TestAccount::create("s31b-banned-owner").await;
    let dave = TestAccount::create("s31b-banned-dave").await;
    let dave_account = dave.account_id();
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    dave.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .expect("owner local authority"),
    );
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, dave_account, 1_010)
        .expect("owner invites dave");
    owner
        .app
        .scoped_rooms()
        .ban_member(&owner.device, room_id, dave_account, None, 1_020)
        .expect("owner bans dave before he joins");

    let banned = |result: Result<(), ScopedRoomError>| {
        matches!(
            result,
            Err(ScopedRoomError::AccountBanned { account_id, .. }) if account_id == dave_account
        )
    };
    assert!(banned(
        owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room_id, dave_account, 1_030)
            .map(|_| ())
    ));
    assert!(matches!(
        owner
            .app
            .scoped_rooms()
            .record_join_request(room_id, dave_account, None, None, &super::join_request::test_link(), 1_040),
        Err(ScopedJoinRequestError::Room(ScopedRoomError::AccountBanned { account_id, .. }))
            if account_id == dave_account
    ));

    import_scope(&owner, &dave, room_id, authoring::space_scope(room_id));
    let request = dave
        .app
        .scoped_rooms()
        .request_join(&dave.device, &ticket, 1_050)
        .expect("build dave's join request");
    assert!(banned(
        dave.app
            .scoped_rooms()
            .accept_join(&dave.device, &ticket, request, 1_060)
            .map(|_| ())
    ));
}

/// The handshake refuses a banned account outright, even one holding a
/// still-open invite: it gets no Space data, not even the join exchange.
#[tokio::test(start_paused = true)]
async fn banned_invitee_is_refused_at_the_handshake() {
    let owner = TestAccount::create("s31b-handshake-owner").await;
    let dave = TestAccount::create("s31b-handshake-dave").await;
    let dave_account = dave.account_id();
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, dave_account, 1_010)
        .expect("owner invites dave");
    owner
        .app
        .scoped_rooms()
        .ban_member(&owner.device, room_id, dave_account, None, 1_020)
        .expect("owner bans dave");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, dave.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(&dave.app, dialer_link, room_id, &dave.device, 2_000),
        scoped_session_accept(&owner.app, acceptor_link, &owner.device, 2_000),
    );
    let owner_error = acc.expect_err("owner refuses a banned account");
    assert!(
        matches!(owner_error, ScopedSessionError::Unauthorized),
        "expected Unauthorized, got {owner_error:?}"
    );
    let dave_error = init.expect_err("dave observes the refusal");
    assert!(
        matches!(
            dave_error,
            ScopedSessionError::ClosedByPeer { code, .. }
                if code == RoomScopedCloseCode::UNAUTHORIZED.code()
        ),
        "expected ClosedByPeer(UNAUTHORIZED), got {dave_error:?}"
    );
}

/// A member that has not caught up with a kicked member's messages still
/// receives the ones the kick's record keeps, over an ordinary session with
/// a member that holds them: a removed member's lane stays part of the
/// channel's visible history.
#[tokio::test(start_paused = true)]
async fn member_catching_up_after_a_kick_receives_the_kept_messages_over_a_session() {
    let owner = TestAccount::create("s31b-catchup-owner").await;
    let bob = TestAccount::create("s31b-catchup-bob").await;
    let carol = TestAccount::create("s31b-catchup-carol").await;
    let bob_account = bob.account_id();
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    bob.app
        .scoped_rooms()
        .ensure_writer_lane(&bob.device, room_id, channel_id, 2_000)
        .expect("open bob's writer lane");
    bob.app
        .scoped_rooms()
        .send_text(&bob.device, room_id, channel_id, "kept for carol", 2_010)
        .expect("bob sends a message");
    let bob_membership = current_lane(&bob, room_id, channel_id, bob_account);
    import_scope(
        &bob,
        &owner,
        room_id,
        authoring::writer_scope(room_id, channel_id, bob_account, bob_membership),
    );
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, bob_account, 3_000)
        .expect("owner kicks bob");

    let network = MemoryNetwork::new();
    let (dialer_link, acceptor_link) =
        dial_between(&network, carol.endpoint_id(), owner.endpoint_id()).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &carol.app,
            Arc::clone(&dialer_link),
            room_id,
            &carol.device,
            4_000
        ),
        scoped_session_accept(&owner.app, Arc::clone(&acceptor_link), &owner.device, 4_000),
    );
    let carol_handle = sync::spawn_scoped_sync(
        Arc::clone(&carol.app),
        dialer_link,
        init.expect("carol initiates"),
        Arc::clone(&carol.device),
    );
    let owner_handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        Arc::clone(&owner.device),
    );

    // Settled once carol holds the kick and still shows the message: in
    // between, it may show before the kick arrives or wait on the record.
    tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| {
            !space_state(&carol, room_id).is_member(bob_account)
                && shows_text(&carol, room_id, channel_id, bob_account, "kept for carol")
        }),
    )
    .await
    .expect("carol admits the kick and shows bob's kept message within 30 virtual seconds");

    let _ = carol_handle.stop().await;
    let _ = owner_handle.stop().await;
}

/// The runtime ends a live session within one reconcile pass of this
/// device admitting a kick of its peer, and never dials the kicked member
/// again.
#[tokio::test(start_paused = true)]
async fn kicked_members_session_ends_and_is_never_redialed() {
    let base = test_now_ms();
    let owner = TestAccount::create("s31b-teardown-owner").await;
    let bob = TestAccount::create("s31b-teardown-bob").await;
    let bob_account = bob.account_id();
    let (room_id, _channel_id) = room_with_members(&owner, &[&bob], base);

    let network = MemoryNetwork::new();
    let dial_count = Arc::new(AtomicUsize::new(0));
    let _acceptor = spawn_manual_acceptor(
        Arc::clone(&bob.app),
        Arc::clone(&bob.device),
        network.listen(bob.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
        Arc::clone(&dial_count),
    );
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for_connected_peers(&owner_runtime, room_id, &[bob_account]).await;
    assert_eq!(dial_count.load(Ordering::SeqCst), 1);

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, bob_account, test_now_ms())
        .expect("owner kicks bob");
    wait_for_connected_peers(&owner_runtime, room_id, &[]).await;

    // Ten reconcile passes later, still no dial.
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(
        dial_count.load(Ordering::SeqCst),
        1,
        "a kicked member must never be dialed again"
    );
    assert!(owner_runtime.connected_peers(room_id).await.is_empty());

    let _ = owner_runtime.shutdown().await;
}

/// How long a removed device may take to learn of its removal over its live
/// session: well under the redial wait after a clean close
/// (`session_runtime`'s `PEER_DONE_RETRY`, 30 s), so the removal notice a
/// redial is served is not what tells it.
const OWN_REMOVAL_BOUND: Duration = Duration::from_secs(10);

/// A device whose account is kicked, or banned, learns of it over the live
/// session the denying member ends for it -- the denial is the last thing
/// that session serves it -- so its own state leaves the Space and its own
/// runtime ends its sessions there, with no import by hand and no redial.
async fn a_removed_device_learns_its_removal_over_its_session(ban: bool) {
    let base = test_now_ms();
    let owner = TestAccount::create("own-removal-owner").await;
    let bob = TestAccount::create("own-removal-bob").await;
    let bob_account = bob.account_id();
    let (room_id, _channel_id) = room_with_members(&owner, &[&bob], base);

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let bob_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&bob.app),
        bob.identity,
        Arc::clone(&bob.device),
        network.dialer(bob.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(bob.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    wait_for_connected_peers(&owner_runtime, room_id, &[bob_account]).await;
    wait_for_connected_peers(&bob_runtime, room_id, &[owner.account_id()]).await;

    let rooms = owner.app.scoped_rooms();
    if ban {
        rooms
            .ban_member(&owner.device, room_id, bob_account, None, test_now_ms())
            .expect("owner bans bob");
    } else {
        rooms
            .kick_member(&owner.device, room_id, bob_account, test_now_ms())
            .expect("owner kicks bob");
    }

    tokio::time::timeout(
        OWN_REMOVAL_BOUND,
        wait_for(|| !space_state(&bob, room_id).is_member(bob_account)),
    )
    .await
    .expect("bob's own device learns of its removal over its live session");
    wait_for_connected_peers(&bob_runtime, room_id, &[]).await;
    wait_for_connected_peers(&owner_runtime, room_id, &[]).await;

    let _ = bob_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_kicked_device_learns_its_kick_over_its_session() {
    a_removed_device_learns_its_removal_over_its_session(false).await;
}

#[tokio::test(start_paused = true)]
async fn a_banned_device_learns_its_ban_over_its_session() {
    a_removed_device_learns_its_removal_over_its_session(true).await;
}

/// A kicked device that never learned of its kick -- no member serves a
/// removed account anything -- still reads itself a member, yet redeeming a
/// fresh invite runs the join exchange: its acceptance continues its own
/// Space-scope chain, the issuer admits it as a new membership, and the
/// device then catches up on its own kick and its new membership.
#[tokio::test(start_paused = true)]
async fn kicked_device_rejoins_through_a_fresh_invite_over_the_runtimes() {
    let base = test_now_ms();
    let owner = TestAccount::create("s31b-rejoin-owner").await;
    let bob = TestAccount::create("s31b-rejoin-bob").await;
    let bob_account = bob.account_id();
    let (room_id, _channel_id) = room_with_members(&owner, &[&bob], base);
    let first_membership = space_state(&owner, room_id)
        .membership(bob_account)
        .expect("bob is a member");
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, bob_account, base + 1_000)
        .expect("owner kicks bob");
    let mut ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, bob_account, base + 1_010)
        .expect("owner invites bob again");
    ticket.issuer_endpoint_hint = Some(loopback_endpoint_hint(owner.endpoint_id()));
    assert_eq!(
        space_state(&bob, room_id).membership(bob_account),
        Some(first_membership),
        "bob's own device has not heard of its kick"
    );

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );
    let bob_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&bob.app),
        bob.identity,
        Arc::clone(&bob.device),
        network.dialer(bob.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(bob.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    let joined = tokio::time::timeout(Duration::from_secs(60), bob_runtime.redeem_invite(ticket))
        .await
        .expect("the redemption finishes within 60 virtual seconds")
        .expect("bob rejoins through the fresh invite");
    assert_eq!(joined, room_id);

    let rejoined = |account: &TestAccount| {
        space_state(account, room_id)
            .membership(bob_account)
            .is_some_and(|membership| membership != first_membership)
    };
    wait_for(|| rejoined(&owner)).await;
    wait_for(|| rejoined(&bob)).await;

    let _ = bob_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
}

/// P-SPACE-AUTHZ decision D6: a record of an account with more than
/// `ROOM_SCOPED_CHAIN_CUTOFFS` lane chains keeps those with the highest tips,
/// ascending by chain, and leaves the oldest out, cutting them at 0, rather
/// than failing.
#[test]
fn lane_list_over_sixty_four_cuts_the_oldest_at_zero() {
    let membership = RoomOperationId::from_bytes([1; 32]);
    let heads: super::denial::ChainHeads = (1..=70_u8)
        .map(|index| {
            let chain = (Some(membership), DeviceId::from_bytes([index; 32]), 1);
            (
                chain,
                (u64::from(index), RoomOperationId::from_bytes([index; 32])),
            )
        })
        .collect();
    let cutoffs = super::denial::lane_cutoffs(heads);
    let kept: Vec<u64> = cutoffs
        .as_slice()
        .iter()
        .map(|cutoff| cutoff.author_seq)
        .collect();
    assert_eq!(kept, (7..=70).collect::<Vec<u64>>());
    assert!(
        cutoffs
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].chain() < pair[1].chain())
    );
}

/// ADR 0066 privacy: an opening names only a blinded chain key. A non-reader
/// learns neither that the private channel exists nor which chain it names,
/// while the owner may fetch an opaque opening.
#[tokio::test]
async fn an_opening_never_reveals_a_private_channel_to_a_non_reader() {
    use hub_core::codec::encode_canonical_body;
    let owner = TestAccount::create("66-privacy-owner").await;
    let bob = TestAccount::create("66-privacy-bob").await;
    let outsider = TestAccount::create("66-privacy-outsider").await;
    let bob_account = bob.account_id();
    let (room, _) = room_with_members(&owner, &[&bob, &outsider], 1_000);
    let private = owner
        .app
        .scoped_rooms()
        .create_channel_of_type(
            &owner.device,
            room,
            "staff",
            RoomChannelType::TEXT,
            None,
            &[],
            1_100,
        )
        .unwrap();
    let membership = space_state(&owner, room).membership(bob_account).unwrap();
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room,
            private,
            RoomChannelAccessGrantee::Member {
                account_id: bob_account,
                membership_operation_id: membership,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_150,
        )
        .unwrap();
    import_scope(&owner, &bob, room, authoring::channel_scope(room, private));
    let owner_membership = current_lane(&owner, room, private, owner.account_id());
    import_scope(
        &owner,
        &bob,
        room,
        authoring::writer_scope(room, private, owner.account_id(), owner_membership),
    );
    let message = bob
        .app
        .scoped_rooms()
        .send_text(&bob.device, room, private, "staff note", 1_200)
        .unwrap();
    let lane = authoring::writer_scope(room, private, bob_account, membership);
    import_scope(&bob, &owner, room, lane);
    let loss = owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room, bob_account, 2_000)
        .unwrap();
    assert!(space_state(&owner, room).automatic_cut_root(loss).is_some());
    let chain = hub_core::room_cut::CutChain {
        scope: lane,
        account: bob_account,
        device: bob.device.device_id(),
        generation: bob.device.generation(),
    };
    let selector: [u8; 32] = chain.key().unwrap().into();
    let with_chain = hub_core::room_cut::CutRequest {
        loss,
        key: selector,
        chain: Some(chain),
    };
    assert!(
        super::automatic_cuts::answer(&owner.app, room, outsider.account_id(), with_chain)
            .unwrap()
            .is_none(),
        "a non-reader cannot name a private scope"
    );
    let opaque = hub_core::room_cut::CutRequest {
        loss,
        key: selector,
        chain: None,
    };
    assert!(
        super::automatic_cuts::answer(&owner.app, room, outsider.account_id(), opaque.clone())
            .unwrap()
            .is_none(),
        "only the owner may ask opaquely"
    );
    let frame = super::automatic_cuts::answer(&owner.app, room, owner.account_id(), opaque)
        .unwrap()
        .expect("the owner fetches its own opaque opening");
    let hub_core::room_scoped_session::RoomScopedFrameKind::OpsPush { ext, .. } = frame.kind else {
        panic!("cut opening carrier");
    };
    let proof = ext.cut_answer.unwrap().proof;
    proof.verify().unwrap();
    assert_eq!(proof.tip.unwrap().operation, message.operation_id);
    let bytes = encode_canonical_body(&proof).unwrap();
    assert!(
        !bytes
            .windows(32)
            .any(|window| window == private.as_bytes().as_slice()),
        "an opening carries no channel identifier"
    );
}
