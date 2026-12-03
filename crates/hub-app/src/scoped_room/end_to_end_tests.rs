//! In-process end-to-end tests for ADR 0055 plan slice S13: "In-memory
//! two-account end-to-end test, including partition, heal, restart and
//! delivery permutations." These tests run multiple full
//! [`ScopedRoomSessionRuntime`]s over `hub_net::scoped_link::MemoryNetwork`
//! with a paused clock: interleaved multi-author convergence, a
//! cold join, partition/heal, a mid-test runtime restart, and a
//! visibility-gated delivery permutation. No test drives a session by hand
//! (calling `scoped_session_initiate`/`scoped_session_accept`/
//! `spawn_scoped_sync`/`establish_and_join_scoped_session` directly from the
//! test body) anywhere in this file, including
//! [`invitee_joins_over_the_runtimes_and_receives_history`]: ADR 0055 plan
//! slice S15 gave that test's own cold join a genuine runtime-driven path
//! ([`super::ScopedRoomSessionRuntime::redeem_invite`]), so member now
//! dials, handshakes and joins exactly the same way every other test here
//! does, over member's own full runtime -- see that test's own doc comment
//! for what it used to have to do instead, and `session_runtime.rs`'s
//! module doc's "Invite redemption" for `redeem_invite` itself.
//!
//! `TestAccount`/`join_space`/`has_message_text`/`wait_for`/`settle` are
//! trimmed, adapted copies of `session_runtime_tests.rs`'s own helpers of
//! the same name, per that module's (and `sync_tests.rs`'s) own doc comment
//! about copying rather than sharing helpers across sibling test modules;
//! only the helpers this file actually uses are kept. [`message_summaries`]
//! and [`wait_until_ok`] are new to this file.
//!
//! One test does not fully prove the plan's own exact scenario, and says so
//! in its own doc comment rather than silently working around it:
//! [`a_message_that_arrives_before_its_channel_access_is_delivered_after`]
//! (this codebase's current single-epoch design makes a channel access
//! grant and its epoch key grant land atomically whenever a full-runtime
//! peer pair can grant access at all, so the exact "admission blocked on a
//! not-yet-delivered dependency" ordering the plan asked for cannot be
//! produced through the public API without a hand-fed frame). ADR 0055
//! plan slice S16 closed the one gap that scenario's own "closest honest"
//! substitute used to have to work around by hand: the substitute message
//! now converges through ordinary runtime behaviour alone, with no manual
//! clock push, exactly like every other test in this file.
//!
//! Plan slice S44g adds online presence and typing end to end: three full
//! runtimes in a line A-B-C, the network partitioning A from C so B is the
//! only way between them. A shows online at C through B, only B shows A's
//! link, a clean exit shows A offline at C at once and a crash once A's
//! state expires, C's last seen of A survives C's restart, and a typing
//! signal in a private channel never goes to the member outside it.

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    ids::{AccountId, IrohEndpointId, RoomChannelId, RoomId, RoomOperationId},
    limits::PRESENCE_RENEWAL_MIN_MS,
    room_scope::derive_room_scope_id,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, HubTransportPath, MemoryNetwork, ScopedDialer, ScopedLinkTransport,
    ScopedListener, endpoint_addr_from_id,
};
use hub_store::LocalIdentity;
use tokio::sync::broadcast::error::TryRecvError;

use crate::{HubApp, InitialVaultProtector};

use super::{
    SCOPED_SYNC_ANTI_ENTROPY_INTERVAL, ScopedEndpointHint, ScopedMemberPresence,
    ScopedMessageContent, ScopedMessagePageRequest, ScopedPeerLink, ScopedRoomSessionRuntime,
    authoring, governance,
};

/// Wall-clock milliseconds, for the one test whose authored state is judged
/// against the *runtime's* own clock rather than the test's paused timers
/// (see [`invitee_joins_over_the_runtimes_and_receives_history`]). Copied
/// from `session_runtime_tests.rs`'s own helper of the same name.
fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// A dialable hint naming `endpoint_id` at one loopback address -- what an
/// issuing device attaches from its own live endpoint before sharing a
/// ticket (ADR 0055 plan slice S17b; `invite` itself attaches none).
/// Copied from `session_runtime_tests.rs`'s own helper of the same name:
/// `MemoryNetwork` routes a dial by endpoint id alone, so the address is
/// carried and turned into the dialed `IrohEndpointAddr` but never read.
fn loopback_endpoint_hint(endpoint_id: IrohEndpointId) -> ScopedEndpointHint {
    let address = endpoint_addr_from_id(endpoint_id)
        .expect("an account's endpoint id is a valid key")
        .with_ip_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 4_433)));
    ScopedEndpointHint::from_endpoint_addr(&address).expect("a loopback hint")
}

/// Hard ceiling embedded in [`wait_for`]/[`wait_until_ok`] themselves
/// (virtual time). Mirrors `session_runtime_tests.rs`'s/`sync_tests.rs`'s
/// own constant of the same name and purpose.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

/// How long a presence state of the small Spaces here lives: two and a half
/// of the shortest renewal.
const PRESENCE_EXPIRY_MS: u64 = PRESENCE_RENEWAL_MIN_MS * 5 / 2;

/// Installs a `tracing` subscriber the first time any test in this file
/// calls it, so `session_runtime.rs`'s own `tracing::debug!`/`tracing::warn!`
/// diagnostics (otherwise invisible: nothing else in this crate's test
/// harness installs a subscriber) become visible when a test is run with
/// `RUST_LOG` set, and stay silent otherwise. `Once` makes repeated calls
/// (every test in this file calls this first) harmless; `try_init` rather
/// than `init` because a second process-wide install must not panic.
fn init_test_logging() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_test_writer()
            .try_init();
    });
}

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Copied from `session_runtime_tests.rs`'s own `TestAccount`: it
/// keeps an owned `Arc<DeviceKeyBundle>` (never just a borrow), since
/// `ScopedRoomSessionRuntime::spawn` must hold the device for its own
/// long-running task. `_dir` is never read again after `create`, but its
/// `TempDir` must outlive every store operation in a test -- including, for
/// [`a_restarted_runtime_catches_up_and_resumes`], a runtime that is
/// stopped and respawned *without* recreating the account, exactly to prove
/// the on-disk store (not just the in-memory process) survives a restart.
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

/// Creates a Space as `owner`, invites `member`, and admits exactly the
/// S6/S10 bootstrapping needed for `member` to exist as a Space member from
/// `owner`'s own point of view -- copied from `session_runtime_tests.rs`'s
/// own `join_space` of the same shape. Every test in this file except
/// [`invitee_joins_over_the_runtimes_and_receives_history`] uses this to
/// bootstrap Space membership *before* spawning either runtime: the two
/// runtimes' own reconciliation loops only ever dial a peer they already
/// locally consider a fellow Space member
/// (`session_runtime.rs::reconcile_targets`), so membership itself is never
/// something a bare runtime can establish on its own -- only the *ongoing*
/// sync this file actually tests is. Returns the room id and the member's
/// own `TARGET_INVITE_ACCEPTED` operation id (the exact membership
/// incarnation a channel-access grant must name).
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
        .import_operations(room_id, space_ops, Vec::new())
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
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    (room_id, accept_op.unsigned.operation_id)
}

/// Whether `account`'s own projection lists a message with exactly `text`.
/// Copied from `session_runtime_tests.rs`'s own helper of the same name.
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

/// `account`'s complete, newest-first message list for `channel_id` as
/// `(created_at_ms, create_operation_id, text)` triples, for the
/// side-by-side and ordering comparisons
/// [`both_accounts_exchange_messages_and_converge`]/
/// [`partitioned_authors_converge_after_heal`] make. Panics if any message
/// is not readable text: every test that calls this has already arranged
/// for both accounts to hold the channel's epoch key, so a `KeyPending`
/// entry here would itself be the bug under test, not a fixture gap to
/// tolerate quietly.
fn message_summaries(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<(u64, RoomOperationId, String)> {
    let page = account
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
        .expect("read messages");
    page.messages
        .into_iter()
        .map(|message| {
            let ScopedMessageContent::Available {
                text: Some(text), ..
            } = message.content
            else {
                panic!(
                    "expected readable text for operation {:?}, got {:?}",
                    message.create_operation_id, message.content
                );
            };
            (message.created_at_ms, message.create_operation_id, text)
        })
        .collect()
}

/// Polls `condition` every 10 virtual ms (auto-advancing the paused clock as
/// needed) until it becomes true, bounded by [`WAIT_FOR_HARD_BOUND`] of
/// virtual time. Copied from `session_runtime_tests.rs`'s own helper of the
/// same name.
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

/// Repeats `attempt` until it returns `Ok`, sleeping 10 virtual ms between
/// tries and bounded by [`WAIT_FOR_HARD_BOUND`] like [`wait_for`] -- for the
/// one moment in each multi-author test here where a call on `member`'s own
/// side needs state (a channel access grant, its epoch key) that the
/// *other* side's own sync session, not this call itself, is still
/// delivering. Every use in this file is a call that performs no partial
/// mutation before its first fallible check (`ensure_writer_lane`/
/// `send_text` both validate and sign before ever committing), so retrying
/// a failed attempt is safe: nothing is admitted until an attempt actually
/// succeeds, and this returns the instant one does.
async fn wait_until_ok<T, E: std::fmt::Debug>(mut attempt: impl FnMut() -> Result<T, E>) -> T {
    let deadline = tokio::time::Instant::now() + WAIT_FOR_HARD_BOUND;
    loop {
        match attempt() {
            Ok(value) => return value,
            Err(error) => {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "operation never succeeded within {WAIT_FOR_HARD_BOUND:?}: {error:?}"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}

/// Cooperatively yields long enough for any already-queued, non-timer work
/// to settle, without advancing the clock. Copied from
/// `session_runtime_tests.rs`'s own helper of the same name.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

async fn wait_without_peers(
    runtime: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    excluded: &[AccountId],
) {
    tokio::time::timeout(WAIT_FOR_HARD_BOUND, async {
        loop {
            let connected = runtime.connected_peers(room_id).await;
            if excluded.iter().all(|peer| !connected.contains(peer)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("removed or partitioned peers stop having accepted sessions");
}

/// Five live clients: two Admins and three ordinary members. The
/// bootstrap Owner is a distinct sixth identity/store and runs no transport.
/// After bootstrap all message, kick, return and catch-up delivery uses the
/// five production session runtimes, never a hand-fed sync stream.
#[tokio::test(start_paused = true)]
async fn five_runtimes_converge_after_offline_admins_a_kick_and_a_fresh_rejoin() {
    init_test_logging();
    let owner = TestAccount::create("g1-bootstrap-owner").await;
    let admin_one = TestAccount::create("g1-admin-one").await;
    let admin_two = TestAccount::create("g1-admin-two").await;
    let member_one = TestAccount::create("g1-member-one").await;
    let member_two = TestAccount::create("g1-member-two").await;
    let member_three = TestAccount::create("g1-member-three").await;
    let clients = [
        &admin_one,
        &admin_two,
        &member_one,
        &member_two,
        &member_three,
    ];
    let base = test_now_ms().saturating_sub(10_000);
    let (room_id, incarnations) = space_with_members(&owner, &clients, base);
    let old_incarnation = incarnations[4];
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", base + 600)
        .expect("bootstrap an open channel for all five clients");
    for (index, admin) in [&admin_one, &admin_two].into_iter().enumerate() {
        owner
            .app
            .scoped_rooms()
            .appoint_admin(
                &owner.device,
                room_id,
                admin.account_id(),
                base + 700 + index as u64,
            )
            .expect("the separate Owner appoints exactly two Admins");
    }
    // Supply the complete bootstrap governance and initial key grants before
    // taking the Owner offline. No owner-authored chat is injected.
    let mut scopes = vec![
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
    ];
    scopes.extend(authoring::channel_writer_scopes(&owner.app, room_id, channel_id).unwrap());
    for client in clients {
        for scope in &scopes {
            let operations = authoring::fetch_scope_operations(owner.app.store(), *scope).unwrap();
            let report = client
                .app
                .scoped_rooms()
                .import_operations(room_id, operations, Vec::new())
                .unwrap();
            assert!(
                report.rejected.is_empty(),
                "valid bootstrap was rejected: {report:?}"
            );
        }
        let state = governance::state(&client.app, room_id).unwrap();
        assert_eq!(
            state.members().count(),
            6,
            "six identities, not five including the Owner"
        );
        assert!(state.is_admin(admin_one.account_id()));
        assert!(state.is_admin(admin_two.account_id()));
        assert!(!state.is_admin(owner.account_id()));
        for member in [&member_one, &member_two, &member_three] {
            assert!(
                !state.is_admin(member.account_id()),
                "ordinary member is not an Admin"
            );
        }
    }
    let network = MemoryNetwork::new();
    let runtimes: Vec<_> = clients
        .into_iter()
        .map(|client| spawn_runtime(&network, client))
        .collect();
    assert_eq!(runtimes.len(), 5);
    wait_until_ok(|| {
        member_one.app.scoped_rooms().ensure_writer_lane(
            &member_one.device,
            room_id,
            channel_id,
            test_now_ms(),
        )
    })
    .await;
    member_one
        .app
        .scoped_rooms()
        .send_text(
            &member_one.device,
            room_id,
            channel_id,
            "g1-before-offline",
            test_now_ms(),
        )
        .unwrap();
    wait_for(|| {
        clients
            .iter()
            .all(|client| has_message_text(client, room_id, channel_id, "g1-before-offline"))
    })
    .await;

    let admins = [admin_one.endpoint_id(), admin_two.endpoint_id()];
    let members = [
        member_one.endpoint_id(),
        member_two.endpoint_id(),
        member_three.endpoint_id(),
    ];
    network.partition_between(&admins, &members);
    network.partition(admins[0], admins[1]);
    let all_accounts: Vec<_> = clients.iter().map(|client| client.account_id()).collect();
    for runtime in &runtimes[..2] {
        wait_without_peers(runtime, room_id, &all_accounts).await;
        assert!(runtime.connected_peers(room_id).await.is_empty());
    }
    let admin_accounts = [admin_one.account_id(), admin_two.account_id()];
    for runtime in &runtimes[2..] {
        wait_without_peers(runtime, room_id, &admin_accounts).await;
    }
    let offline_texts = [
        "g1-offline-member-one",
        "g1-offline-member-two",
        "g1-offline-member-three",
    ];
    for (member, text) in [&member_one, &member_two, &member_three]
        .into_iter()
        .zip(offline_texts)
    {
        wait_until_ok(|| {
            member.app.scoped_rooms().ensure_writer_lane(
                &member.device,
                room_id,
                channel_id,
                test_now_ms(),
            )
        })
        .await;
        member
            .app
            .scoped_rooms()
            .send_text(&member.device, room_id, channel_id, text, test_now_ms())
            .expect("an ordinary member can talk without either Admin");
    }
    wait_for(|| {
        [&member_one, &member_two, &member_three]
            .iter()
            .all(|member| {
                offline_texts
                    .iter()
                    .all(|text| has_message_text(member, room_id, channel_id, text))
            })
    })
    .await;
    for admin in [&admin_one, &admin_two] {
        assert!(
            offline_texts
                .iter()
                .all(|text| !has_message_text(admin, room_id, channel_id, text)),
            "a genuinely partitioned Admin has not received the offline conversation"
        );
    }

    // Only the first Admin returns. It observes all pre-kick messages before
    // authoring a real kick; the second Admin remains completely isolated.
    network.heal_between(&[admins[0]], &members);
    wait_for(|| {
        offline_texts
            .iter()
            .all(|text| has_message_text(&admin_one, room_id, channel_id, text))
    })
    .await;
    assert!(runtimes[1].connected_peers(room_id).await.is_empty());
    let kicked_account = member_three.account_id();
    let kick_at = test_now_ms();
    admin_one
        .app
        .scoped_rooms()
        .kick_member(&admin_one.device, room_id, kicked_account, kick_at)
        .expect("the returning Admin can kick an ordinary member without the Owner online");
    wait_for(|| {
        [&admin_one, &member_one, &member_two].iter().all(|client| {
            governance::state(&client.app, room_id)
                .is_ok_and(|state| !state.is_member(kicked_account))
        })
    })
    .await;
    for index in [0, 2, 3] {
        wait_without_peers(&runtimes[index], room_id, &[kicked_account]).await;
    }
    tokio::time::sleep(Duration::from_secs(10)).await;
    for index in [0, 2, 3] {
        assert!(
            !runtimes[index]
                .connected_peers(room_id)
                .await
                .contains(&kicked_account),
            "no accepted session with the kicked incarnation returns across reconcile passes"
        );
    }
    assert!(runtimes[1].connected_peers(room_id).await.is_empty());
    assert_eq!(
        governance::state(&admin_two.app, room_id)
            .unwrap()
            .membership(kicked_account),
        Some(old_incarnation),
        "the still-offline Admin has not silently received the kick"
    );

    let mut ticket = admin_one
        .app
        .scoped_rooms()
        .invite(
            &admin_one.device,
            room_id,
            kicked_account,
            test_now_ms().max(kick_at),
        )
        .expect("a fresh invite is required for the kicked member");
    ticket.issuer_endpoint_hint = Some(loopback_endpoint_hint(admin_one.endpoint_id()));
    let joined = tokio::time::timeout(Duration::from_secs(60), runtimes[4].redeem_invite(ticket))
        .await
        .expect("the fresh redemption finishes")
        .expect("the kicked client rejoins through the runtime");
    assert_eq!(joined, room_id);
    wait_for(|| {
        [&admin_one, &member_one, &member_two, &member_three]
            .iter()
            .all(|client| {
                governance::state(&client.app, room_id).is_ok_and(|state| {
                    state
                        .membership(kicked_account)
                        .is_some_and(|id| id != old_incarnation)
                })
            })
    })
    .await;
    let new_incarnation = governance::state(&member_three.app, room_id)
        .unwrap()
        .membership(kicked_account)
        .unwrap();
    assert_ne!(new_incarnation, old_incarnation);
    wait_until_ok(|| {
        member_three.app.scoped_rooms().ensure_writer_lane(
            &member_three.device,
            room_id,
            channel_id,
            test_now_ms(),
        )
    })
    .await;
    let returned_message = wait_until_ok(|| {
        member_three.app.scoped_rooms().send_text(
            &member_three.device,
            room_id,
            channel_id,
            "g1-after-return",
            test_now_ms(),
        )
    })
    .await;
    let new_lane = authoring::writer_scope(room_id, channel_id, kicked_account, new_incarnation);
    let operation = authoring::find_scope_operation(
        member_three.app.store(),
        new_lane,
        returned_message.operation_id,
    )
    .unwrap()
    .expect("the returned message is stored in the new incarnation's writer lane");
    assert_eq!(
        operation.unsigned.id_body.scope.authority_grant_id,
        Some(new_incarnation)
    );

    network.heal_between(&[admins[1]], &members);
    network.heal(admins[0], admins[1]);
    wait_for(|| {
        clients.iter().all(|client| {
            has_message_text(client, room_id, channel_id, "g1-after-return")
                && offline_texts
                    .iter()
                    .all(|text| has_message_text(client, room_id, channel_id, text))
                && governance::state(&client.app, room_id)
                    .is_ok_and(|state| state.membership(kicked_account) == Some(new_incarnation))
        })
    })
    .await;
    let expected = message_summaries(&member_one, room_id, channel_id);
    assert_eq!(
        expected.len(),
        5,
        "baseline, three offline messages and the returned member's message"
    );
    for client in clients {
        assert_eq!(
            message_summaries(client, room_id, channel_id),
            expected,
            "all five clients converge on the same retained history and ordering"
        );
        let state = governance::state(&client.app, room_id).unwrap();
        assert_eq!(state.members().count(), 6);
        assert!(state.is_admin(admin_one.account_id()) && state.is_admin(admin_two.account_id()));
        assert!(!state.is_admin(kicked_account));
    }
    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// ADR 0055 plan slice S13: both accounts, not just the owner, author
/// several messages each while both runtimes are live, and both sides'
/// projections must converge on the exact same messages in the exact same
/// order with the exact same decrypted text -- not merely "the last message
/// arrived". `owner-2`/`member-2` share a timestamp on purpose, so the
/// ordering check below exercises G9's tie-break (`operation_id`) as well
/// as its primary key (`created_at_ms`), on both sides.
#[tokio::test(start_paused = true)]
async fn both_accounts_exchange_messages_and_converge() {
    init_test_logging();
    let owner = TestAccount::create("s13-owner-1").await;
    let member = TestAccount::create("s13-member-1").await;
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
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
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

    // No manual session call anywhere: both sides' own runtimes discover
    // each other, dial, handshake and sync entirely on their own.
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

    // Member's own writer lane cannot be opened locally until member's own
    // store has caught up on the channel access grant the owner authored
    // entirely before either runtime existed -- see `wait_until_ok`'s doc.
    wait_until_ok(|| {
        member
            .app
            .scoped_rooms()
            .ensure_writer_lane(&member.device, room_id, channel_id, 1_090)
    })
    .await;

    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "owner-1", 2_000)
        .expect("owner sends its first message");
    wait_until_ok(|| {
        member
            .app
            .scoped_rooms()
            .send_text(&member.device, room_id, channel_id, "member-1", 2_010)
    })
    .await;
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "owner-2", 2_020)
        .expect("owner sends its second message");
    member
        .app
        .scoped_rooms()
        .send_text(&member.device, room_id, channel_id, "member-2", 2_020)
        .expect("member sends its second message, tied with owner's own second");
    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "owner-3", 2_040)
        .expect("owner sends its third message");
    member
        .app
        .scoped_rooms()
        .send_text(&member.device, room_id, channel_id, "member-3", 2_050)
        .expect("member sends its third message");

    // Each author's own writer lane admits strictly in causal order (every
    // message names its lane's own predecessor), so converging on each
    // side's *last* message already implies every earlier one in that same
    // lane converged too.
    wait_for(|| has_message_text(&member, room_id, channel_id, "owner-3")).await;
    wait_for(|| has_message_text(&owner, room_id, channel_id, "member-3")).await;
    settle().await;

    let owner_summaries = message_summaries(&owner, room_id, channel_id);
    let member_summaries = message_summaries(&member, room_id, channel_id);
    assert_eq!(
        owner_summaries.len(),
        6,
        "all six messages must be present: {owner_summaries:?}"
    );
    assert_eq!(
        owner_summaries, member_summaries,
        "both sides must list identical messages in identical order"
    );
    for pair in owner_summaries.windows(2) {
        let a = (pair[0].0, pair[0].1);
        let b = (pair[1].0, pair[1].1);
        assert!(a > b, "page must be strictly newest-first: {a:?} vs {b:?}");
    }

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// ADR 0055 plan slice S13, the cold-join permutation: the owner authors an
/// entire Space, a channel and history before the member knows anything at
/// all, then the member joins entirely through the S11b2 join exchange --
/// never a direct `import_operations` of the owner's history in this test
/// body, so the assertion below is unambiguously about the join exchange
/// itself carrying it (`join.rs`'s own `run_issuer_join` step 4 admits the
/// acceptance and auto-grants the new member access, epoch key included, to
/// every existing channel; the fall-through to the ordinary S11b1 sync loop
/// is what actually moves the Space/channel/grant/message operations and
/// the message's own channel object across).
///
/// Both accounts run their own full [`ScopedRoomSessionRuntime`] for this
/// test's entire duration, with no manual session call anywhere -- this
/// test used to be the one exception to that (see git history / ADR 0055
/// plan slice S15's own report for what it had to do instead), until S15
/// gave member's own cold join a genuine runtime-driven path:
/// [`ScopedRoomSessionRuntime::redeem_invite`] resolves the ticket's own
/// issuer endpoint hint, dials, runs the S11a handshake and the S11b2 join
/// exchange, and installs the resulting session into member's own runtime
/// loop exactly like any other outbound attempt -- see that method's own
/// doc comment, and `session_runtime.rs`'s module doc's "Invite redemption",
/// for exactly how. Owner's whole half of the exchange is, as it always
/// was, genuinely runtime-driven with no test code involved at all: that
/// runtime's inbound accept path (`session_runtime.rs::run_inbound_accept`)
/// classifies an unrecognised dialer and runs the *issuer* side
/// generically, exactly as it would for a real incoming invitee dial in
/// production (see `account_network_runtime.rs`'s own
/// `ScopedRoomSessionRuntime::spawn` wiring, which registers this same
/// accept path against the shared production router).
#[tokio::test(start_paused = true)]
async fn invitee_joins_over_the_runtimes_and_receives_history() {
    init_test_logging();
    // Every timestamp below is offset from the real system clock, not the
    // small virtual values the other tests in this file use: the invite the
    // join exchange redeems is the one piece of local state whose validity
    // is judged against `session_runtime.rs`'s own clock, and the runtime's
    // inbound accept path stamps `classify_visibility`/`has_active_invite`
    // with `current_time_ms()` -- real wall time -- however paused the test's
    // own timers are. An invite authored at `1_040` is therefore many years
    // expired by the time owner's runtime classifies the dial, and the
    // handshake closes `UNAUTHORIZED` before the join exchange ever starts.
    let base = test_now_ms();
    let owner = TestAccount::create("s13-owner-2").await;
    let member = TestAccount::create("s13-member-2").await;
    let member_account = member.account_id();

    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base)
        .expect("create space");
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(&owner.device, room_id, "general", base + 10)
        .expect("create channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, base + 20)
        .expect("open owner's writer lane");
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "before you joined",
            base + 30,
        )
        .expect("owner sends text before the invite");
    let mut ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member_account, base + 40)
        .expect("invite member");
    ticket.issuer_endpoint_hint = Some(loopback_endpoint_hint(owner.endpoint_id()));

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

    // The join exchange itself, run entirely inside member's own runtime
    // loop -- see the doc comment above. `redeem_invite` returns once the
    // join finishes; the ordinary sync loop that then carries the history
    // across keeps running in the background on member's own runtime.
    let redeemed_room_id = member_runtime
        .redeem_invite(ticket)
        .await
        .expect("member redeems the ticket; the join exchange itself carries the history");
    assert_eq!(redeemed_room_id, room_id);

    tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| has_message_text(&member, room_id, channel_id, "before you joined")),
    )
    .await
    .expect("member converged on the owner's pre-existing history within 30 virtual seconds");

    let member_state =
        governance::state(&member.app, room_id).expect("member reads its own Space's governance");
    assert!(
        member_state.is_member(member_account),
        "member's own store must consider it a Space member after joining"
    );

    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "after you joined, from owner",
            base + 2_000,
        )
        .expect("owner sends a live message");
    wait_for(|| has_message_text(&member, room_id, channel_id, "after you joined, from owner"))
        .await;

    wait_until_ok(|| {
        member.app.scoped_rooms().ensure_writer_lane(
            &member.device,
            room_id,
            channel_id,
            base + 2_050,
        )
    })
    .await;
    wait_until_ok(|| {
        member.app.scoped_rooms().send_text(
            &member.device,
            room_id,
            channel_id,
            "after you joined, from member",
            base + 2_100,
        )
    })
    .await;
    wait_for(|| has_message_text(&owner, room_id, channel_id, "after you joined, from member"))
        .await;

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// ADR 0055 plan slice S13, the partition/heal permutation: both accounts
/// author messages while genuinely unable to reach each other
/// (`MemoryNetwork::partition`, which force-closes the already-open link --
/// see that method's own doc), and once healed the two runtimes' own
/// reconnect logic (already proven by `session_runtime_tests.rs`'s own
/// `runtime_reconnects_after_a_session_ends`) must converge both sides on
/// the union, in the same order, readable on both.
#[tokio::test(start_paused = true)]
async fn partitioned_authors_converge_after_heal() {
    init_test_logging();
    let owner = TestAccount::create("s13-owner-3").await;
    let member = TestAccount::create("s13-member-3").await;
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
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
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

    wait_until_ok(|| {
        member
            .app
            .scoped_rooms()
            .ensure_writer_lane(&member.device, room_id, channel_id, 1_090)
    })
    .await;

    // Prove ordinary convergence still works before ever partitioning
    // anything, so the "during partition" assertions below are unambiguous.
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "owner-before-partition",
            2_000,
        )
        .expect("owner sends before partition");
    wait_until_ok(|| {
        member.app.scoped_rooms().send_text(
            &member.device,
            room_id,
            channel_id,
            "member-before-partition",
            2_010,
        )
    })
    .await;
    wait_for(|| has_message_text(&member, room_id, channel_id, "owner-before-partition")).await;
    wait_for(|| has_message_text(&owner, room_id, channel_id, "member-before-partition")).await;
    settle().await;

    // `MemoryNetwork::partition` force-closes the already-open link, ending
    // each runtime's established session out from underneath it; `heal`
    // only re-enables a *new* dial, it never resurrects the old one.
    network.partition(owner.endpoint_id(), member.endpoint_id());
    settle().await;

    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "owner-during-partition-1",
            3_000,
        )
        .expect("owner sends during partition");
    member
        .app
        .scoped_rooms()
        .send_text(
            &member.device,
            room_id,
            channel_id,
            "member-during-partition-1",
            3_010,
        )
        .expect("member sends during partition");
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "owner-during-partition-2",
            3_020,
        )
        .expect("owner sends again during partition");
    member
        .app
        .scoped_rooms()
        .send_text(
            &member.device,
            room_id,
            channel_id,
            "member-during-partition-2",
            3_030,
        )
        .expect("member sends again during partition");
    settle().await;
    assert!(
        !has_message_text(&member, room_id, channel_id, "owner-during-partition-2"),
        "must not have reached member while partitioned"
    );
    assert!(
        !has_message_text(&owner, room_id, channel_id, "member-during-partition-2"),
        "must not have reached owner while partitioned"
    );

    network.heal(owner.endpoint_id(), member.endpoint_id());

    // No manual re-dial anywhere: each runtime's own reconciliation loop
    // notices its session ended and reconnects on its own retry schedule,
    // exactly as `runtime_reconnects_after_a_session_ends` already proves.
    wait_for(|| has_message_text(&member, room_id, channel_id, "owner-during-partition-2")).await;
    wait_for(|| has_message_text(&owner, room_id, channel_id, "member-during-partition-2")).await;
    settle().await;

    let owner_summaries = message_summaries(&owner, room_id, channel_id);
    let member_summaries = message_summaries(&member, room_id, channel_id);
    assert_eq!(
        owner_summaries.len(),
        6,
        "the union of both sides must be six messages: {owner_summaries:?}"
    );
    assert_eq!(
        owner_summaries, member_summaries,
        "both sides must converge on the identical union, in the identical order"
    );
    for pair in owner_summaries.windows(2) {
        let a = (pair[0].0, pair[0].1);
        let b = (pair[1].0, pair[1].1);
        assert!(a > b, "page must be strictly newest-first: {a:?} vs {b:?}");
    }

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// ADR 0055 plan slice S13, the restart permutation: member's own runtime
/// is stopped (simulating its process going down) while owner keeps
/// authoring, and a *fresh* [`ScopedRoomSessionRuntime`] spawned over the
/// exact same `HubApp`/store/identity/device -- never a freshly created
/// account; `TestAccount` keeps its own `TempDir` alive for this whole
/// test, so the on-disk store genuinely survives underneath -- must catch
/// up everything authored while it was down and keep working live, in both
/// directions, afterward.
#[tokio::test(start_paused = true)]
async fn a_restarted_runtime_catches_up_and_resumes() {
    init_test_logging();
    let owner = TestAccount::create("s13-owner-4").await;
    let member = TestAccount::create("s13-member-4").await;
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
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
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

    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "before restart", 2_000)
        .expect("owner sends text before member's runtime restarts");
    wait_for(|| has_message_text(&member, room_id, channel_id, "before restart")).await;

    // Take member's own runtime down -- simulating its process restarting --
    // and prove owner keeps authoring normally with member entirely
    // offline; the listener this runtime alone registered is now gone from
    // `network` too (`MemoryNetwork::listen`'s own doc: re-registering
    // replaces it), so owner's own future dial attempts simply fail and
    // retry harmlessly until member's fresh runtime below re-registers one.
    member_runtime
        .shutdown()
        .await
        .expect("member runtime shuts down cleanly");

    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "sent while member was down",
            3_000,
        )
        .expect("owner sends text while member is offline");
    settle().await;
    assert!(
        !has_message_text(&member, room_id, channel_id, "sent while member was down"),
        "member's own durable store cannot have this message: its runtime never ran to receive it"
    );

    // A fresh runtime over the exact same `HubApp`/store/identity/device --
    // this is genuinely "the process starts back up", never a freshly
    // created account (see `TestAccount`'s own doc comment).
    let member_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member.app),
        member.identity,
        Arc::clone(&member.device),
        network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    wait_for(|| has_message_text(&member, room_id, channel_id, "sent while member was down")).await;

    // Live delivery keeps working normally, in both directions, after the
    // restart -- the catch-up did not leave the channel in some special or
    // degraded state.
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "after restart, from owner",
            4_000,
        )
        .expect("owner sends text after restart");
    wait_for(|| has_message_text(&member, room_id, channel_id, "after restart, from owner")).await;

    member
        .app
        .scoped_rooms()
        .send_text(
            &member.device,
            room_id,
            channel_id,
            "after restart, from member",
            4_100,
        )
        .expect("member sends text after its own restart");
    wait_for(|| has_message_text(&owner, room_id, channel_id, "after restart, from member")).await;

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// ADR 0055 plan slice S13, the delivery-permutation test the plan asked
/// for: a message the owner authors while the member holds *no* channel
/// access at all must not be dropped -- it is delivered, and becomes
/// readable, once the member's access dependency lands, through the two
/// runtimes' own ordinary mechanics alone. ADR 0055 plan slice S16
/// sharpens what "delivered" means here: promptly, on the strength of the
/// very same grant that unblocks it, never waiting on the anti-entropy tick
/// this test used to have to force by hand (see the assertion below).
///
/// What this does *not* prove, and why: the plan asked for a message whose
/// *admission* is blocked on a not-yet-delivered dependency (the channel
/// access grant, or the epoch key grant specifically) that arrives in a
/// later, separate delivery. Driving that exact ordering deterministically
/// through two bare production runtimes is not possible in this codebase
/// today, for two structural reasons this test's own setup relies on
/// instead of fighting:
///
/// 1. `sync.rs`'s own `visible_scopes_for_peer` (G12) gates a channel's
///    *entire* scope -- not just message content -- on the recipient's own
///    channel access grant: a writer lane's heads are simply never
///    advertised to a peer with no grant. There is no wire step at which a
///    message "arrives before" the grant; it is not offered at all.
/// 2. [`super::ScopedRoomUseCases::grant_channel_access`] itself resolves
///    the recipient's authority and seals nothing if that authority is not
///    already known, so whenever it is known it *always* seals the
///    channel's current (in this slice, only) epoch key to the recipient in
///    the very same atomic commit as the access grant. Two full runtimes
///    always complete an S11a handshake (which durably persists each
///    side's authority) before either can grant anything, so the epoch
///    grant can never be observed arriving separately, later, in this
///    single-epoch slice.
///
/// So the closest honest scenario: the owner authors a message in a private
/// channel (ADR 0055 plan slice S34d) the member cannot see *at all* yet
/// (proven with a settled negative assertion -- a structural guarantee from
/// (1) above, not a timing race, since no amount of settling changes what
/// is visible), then grants
/// access. That one grant is simultaneously the message's admission
/// dependency and its read dependency landing; the message itself is not
/// pushed at grant time (only the grant operation is, over live fan-out --
/// see `gossip.rs`), but that same grant's own admission is exactly what
/// ADR 0055 plan slice S16 makes the owner's gossip driver notice as its own
/// local judgment of what member may see growing, firing an immediate heads
/// round for the channel's writer lane -- so member's own catch-up chase
/// starts at once, never waiting on the owner session's next anti-entropy
/// round.
/// This test used to advance the clock past that interval deterministically
/// to observe delivery at all; it no longer does, and instead asserts the
/// elapsed *virtual* time stayed under it, so a regression back to
/// anti-entropy-only delivery fails this test rather than merely running
/// slower.
#[tokio::test(start_paused = true)]
async fn a_message_that_arrives_before_its_channel_access_is_delivered_after() {
    init_test_logging();
    let owner = TestAccount::create("s13-owner-5").await;
    let member = TestAccount::create("s13-member-5").await;
    let owner_account = owner.account_id();
    let member_account = member.account_id();
    let (room_id, accept_operation_id) = join_space(&owner, &member, 1_000);

    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(&owner.device, room_id, "general", &[], 1_040)
        .expect("create a private channel");
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(&owner.device, room_id, channel_id, 1_050)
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

    owner
        .app
        .scoped_rooms()
        .send_text(&owner.device, room_id, channel_id, "no access yet", 2_000)
        .expect("owner sends text before granting member any channel access");

    // Give the already-connected, already-synced session every opportunity
    // to (wrongly) deliver this anyway.
    settle().await;
    assert!(
        !has_message_text(&member, room_id, channel_id, "no access yet"),
        "a channel scope must stay entirely invisible to a peer with no access grant"
    );

    let before_grant = tokio::time::Instant::now();
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member_account,
                membership_operation_id: accept_operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            2_100,
        )
        .expect("grant member channel access, sealing the channel's current epoch key to it too");

    // ADR 0055 plan slice S16: the grant itself reaches member over live
    // fan-out almost at once, and that same admission also grows what
    // owner judges member may see -- triggering an immediate heads round
    // for the channel's writer lane (`gossip.rs`'s driver) instead of
    // waiting for the owner session's next anti-entropy round. No
    // `tokio::time::advance` anywhere in this test, past the anti-entropy
    // interval or otherwise -- that is the whole point.
    wait_for(|| has_message_text(&member, room_id, channel_id, "no access yet")).await;
    assert!(
        tokio::time::Instant::now() - before_grant < SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
        "the pre-existing message must arrive well inside one anti-entropy interval, proving \
         delivery came from the S16 immediate round rather than the anti-entropy tick"
    );

    // Live delivery keeps working normally in both directions from here.
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "after access, from owner",
            2_200,
        )
        .expect("owner sends text after granting access");
    wait_for(|| has_message_text(&member, room_id, channel_id, "after access, from owner")).await;

    wait_until_ok(|| {
        member
            .app
            .scoped_rooms()
            .ensure_writer_lane(&member.device, room_id, channel_id, 2_250)
    })
    .await;
    wait_until_ok(|| {
        member.app.scoped_rooms().send_text(
            &member.device,
            room_id,
            channel_id,
            "after access, from member",
            2_300,
        )
    })
    .await;
    wait_for(|| has_message_text(&owner, room_id, channel_id, "after access, from member")).await;

    let _ = owner_runtime.shutdown().await;
    let _ = member_runtime.shutdown().await;
}

/// Plan slice S44g: a Space `owner` creates with every account of `members`
/// joined, each pair holding the other's authority before any runtime
/// starts; the runtimes carry every acceptance to every member. Returns the
/// room and each member's acceptance, in `members`' order.
fn space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, Vec<RoomOperationId>) {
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
    let mut memberships = Vec::with_capacity(members.len());
    for (step, member) in (1_u64..).zip(members) {
        let at_ms = base_ms + 100 * step;
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(&owner.device, room_id, member.account_id(), at_ms)
            .expect("invite member");
        let space_ops =
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
                .expect("read owner's space scope operations");
        member
            .app
            .scoped_rooms()
            .import_operations(room_id, space_ops, Vec::new())
            .expect("member imports space ops");
        let request = member
            .app
            .scoped_rooms()
            .request_join(&member.device, &ticket, at_ms + 10)
            .expect("build join request");
        let accept_op = member
            .app
            .scoped_rooms()
            .accept_join(&member.device, &ticket, request, at_ms + 20)
            .expect("member accepts invite");
        owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![accept_op.clone()], Vec::new())
            .expect("owner imports acceptance");
        memberships.push(accept_op.unsigned.operation_id);
    }
    (room_id, memberships)
}

/// `account`'s full runtime over `network`.
fn spawn_runtime(network: &MemoryNetwork, account: &TestAccount) -> ScopedRoomSessionRuntime {
    ScopedRoomSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        network.dialer(account.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(account.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    )
}

/// What `account` shows of `member`'s presence in `room_id` now, once it
/// lists the member at all.
fn presence_at(
    account: &TestAccount,
    room_id: RoomId,
    member: AccountId,
) -> Option<ScopedMemberPresence> {
    account
        .app
        .scoped_rooms()
        .space_presence(room_id)
        .ok()?
        .into_iter()
        .find(|presence| presence.account_id == member)
}

fn online_at(account: &TestAccount, room_id: RoomId, member: AccountId) -> bool {
    presence_at(account, room_id, member).is_some_and(|presence| presence.online)
}

/// Plan slice S44g: in a line A-B-C, A shows online at C through B alone;
/// only B, which holds a session with A, shows A's link; and A leaving
/// cleanly shows it offline at C long before its state could expire.
#[tokio::test(start_paused = true)]
async fn presence_crosses_a_line_and_a_clean_exit_shows_offline_at_once() {
    init_test_logging();
    let a = TestAccount::create("s44g-line-a").await;
    let b = TestAccount::create("s44g-line-b").await;
    let c = TestAccount::create("s44g-line-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let a_id = a.account_id();

    let network = MemoryNetwork::new();
    network.partition(a.endpoint_id(), c.endpoint_id());
    let direct = ScopedLinkTransport {
        path: HubTransportPath::Direct,
        rtt_ms: Some(24),
    };
    network.set_transport(a.endpoint_id(), b.endpoint_id(), direct);
    let runtimes: Vec<ScopedRoomSessionRuntime> = [&a, &b, &c]
        .into_iter()
        .map(|account| spawn_runtime(&network, account))
        .collect();

    wait_for(|| online_at(&c, room_id, a_id)).await;
    let at_b = presence_at(&b, room_id, a_id).expect("B lists A");
    assert!(at_b.online);
    assert_eq!(
        at_b.link,
        Some(ScopedPeerLink {
            path: HubTransportPath::Direct,
            rtt_ms: Some(24),
        })
    );
    let at_c = presence_at(&c, room_id, a_id).expect("C lists A");
    assert_eq!(at_c.link, None, "C holds no session with A");

    a.app.scoped_rooms().go_offline();
    let left = tokio::time::Instant::now();
    wait_for(|| {
        presence_at(&c, room_id, a_id)
            .is_some_and(|presence| !presence.online && presence.last_seen_ms.is_some())
    })
    .await;
    assert!(
        left.elapsed() < Duration::from_millis(PRESENCE_EXPIRY_MS),
        "offline by the clean exit, not by the expiry"
    );

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// Plan slice S44g: a member that crashes -- its runtime gone without going
/// offline -- stays online at C until its last state expires, then shows its
/// last seen, which C still shows after its own restart.
#[tokio::test(start_paused = true)]
async fn a_crashed_member_expires_and_its_last_seen_survives_a_restart() {
    init_test_logging();
    let a = TestAccount::create("s44g-crash-a").await;
    let b = TestAccount::create("s44g-crash-b").await;
    let c = TestAccount::create("s44g-crash-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let a_id = a.account_id();

    let network = MemoryNetwork::new();
    network.partition(a.endpoint_id(), c.endpoint_id());
    let a_runtime = spawn_runtime(&network, &a);
    let b_runtime = spawn_runtime(&network, &b);
    let c_runtime = spawn_runtime(&network, &c);
    wait_for(|| online_at(&c, room_id, a_id)).await;

    let _ = a_runtime.shutdown().await;
    settle().await;
    assert!(
        online_at(&c, room_id, a_id),
        "a crash shows nothing at once"
    );
    tokio::time::sleep(Duration::from_millis(PRESENCE_EXPIRY_MS)).await;
    wait_for(|| !online_at(&c, room_id, a_id)).await;
    let seen = presence_at(&c, room_id, a_id)
        .and_then(|presence| presence.last_seen_ms)
        .expect("C shows A's last seen");

    // C restarts: its runtime's stop takes its presence books; its store
    // keeps the last seen.
    let _ = b_runtime.shutdown().await;
    let _ = c_runtime.shutdown().await;
    let after = presence_at(&c, room_id, a_id).expect("C lists A after its restart");
    assert!(!after.online);
    assert_eq!(after.last_seen_ms, Some(seen));
}

/// Plan slice S44g: a typing signal in a private channel reaches its reader
/// B, which views the channel (P-PRESENCE-SCALE D2), and is forwarded to
/// nobody else: C, outside the channel, is never among the channel's
/// readers at B, and nothing of it shows at C.
#[tokio::test(start_paused = true)]
async fn typing_never_reaches_a_member_outside_a_private_channel() {
    init_test_logging();
    let a = TestAccount::create("s44g-typing-a").await;
    let b = TestAccount::create("s44g-typing-b").await;
    let c = TestAccount::create("s44g-typing-c").await;
    let (room_id, memberships) = space_with_members(&b, &[&a, &c], 1_000);
    let a_id = a.account_id();
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: a_id,
        membership_operation_id: memberships[0],
    };
    let channel_id = b
        .app
        .scoped_rooms()
        .create_channel_with_access(
            &b.device,
            room_id,
            "private",
            &[(grantee, RoomChannelAccessMode::READ_WRITE)],
            1_500,
        )
        .expect("create the private channel");
    let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id))
        .expect("derive the channel's topic");

    let network = MemoryNetwork::new();
    network.partition(a.endpoint_id(), c.endpoint_id());
    let runtimes: Vec<ScopedRoomSessionRuntime> = [&a, &b, &c]
        .into_iter()
        .map(|account| spawn_runtime(&network, account))
        .collect();
    wait_for(|| online_at(&c, room_id, a_id)).await;
    wait_for(|| {
        governance::state(&a.app, room_id)
            .is_ok_and(|state| state.typing_standing(a_id, channel_id))
    })
    .await;
    let readers: Vec<AccountId> = b
        .app
        .scoped_room_runtime
        .voice_presence()
        .session_queues(room_id, &topic, None, None)
        .into_iter()
        .map(|(peer, _)| peer)
        .collect();
    assert_eq!(
        readers,
        vec![a_id],
        "B sends the channel's signals to A alone"
    );

    b.app
        .scoped_rooms()
        .set_on_screen(Some(room_id), Some(channel_id))
        .expect("B views the channel");
    wait_for(|| {
        !a.app
            .scoped_room_runtime
            .viewing()
            .viewer_queues(room_id, channel_id, &topic, None)
            .is_empty()
    })
    .await;

    let mut at_c = c.app.scoped_rooms().subscribe_typing();
    a.app
        .scoped_rooms()
        .set_typing(room_id, channel_id, true)
        .expect("A types");
    wait_for(|| {
        b.app
            .scoped_rooms()
            .channel_typers(room_id, channel_id)
            .is_ok_and(|typers| typers == [a_id])
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    settle().await;
    assert!(matches!(at_c.try_recv(), Err(TryRecvError::Empty)));
    let shown_at_c = c
        .app
        .scoped_rooms()
        .typing_snapshot()
        .expect("read C's typers");
    assert!(shown_at_c.is_empty(), "nothing of the typing shows at C");

    for runtime in runtimes {
        let _ = runtime.shutdown().await;
    }
}

/// Swarm rank 59 (app-mirror): the owner and a member that mirrors the Space
/// hold a text channel with a channel Yapp's message and a plain message. The
/// owner makes an invite for a fresh account and goes offline; the fresh
/// account, choosing the last 7 days, redeems the invite at the mirror alone
/// and reads both messages, the Yapp's among them, from the mirror alone.
#[tokio::test(start_paused = true)]
async fn a_fresh_joiner_reads_a_channel_yapp_from_the_mirror_alone() {
    init_test_logging();
    let owner = TestAccount::create("r59-owner").await;
    let mirror = TestAccount::create("r59-mirror").await;
    let joiner = TestAccount::create("r59-joiner").await;
    let writer = TestAccount::create("r59-writer").await;
    let base = test_now_ms().saturating_sub(10_000);
    let (room_id, _) = space_with_members(&owner, &[&mirror, &writer], base);
    let rooms = owner.app.scoped_rooms();
    let channel_id = rooms
        .create_channel(&owner.device, room_id, "general", base + 600)
        .expect("create the text channel");
    let role = rooms
        .define_role(
            &owner.device,
            room_id,
            "Keepers",
            hub_core::room_permissions::RoomPermissions::MIRROR_SPACE,
            super::ScopedRoleLook::default(),
            base + 700,
        )
        .expect("define the mirror role");
    rooms
        .assign_role(
            &owner.device,
            room_id,
            role,
            mirror.account_id(),
            base + 710,
        )
        .expect("give the mirror its role");
    let mut scopes = vec![
        authoring::space_scope(room_id),
        authoring::channel_scope(room_id, channel_id),
    ];
    scopes.extend(authoring::channel_writer_scopes(&owner.app, room_id, channel_id).unwrap());
    for member in [&mirror, &writer] {
        for scope in &scopes {
            let operations = authoring::fetch_scope_operations(owner.app.store(), *scope).unwrap();
            member
                .app
                .scoped_rooms()
                .import_operations(room_id, operations, Vec::new())
                .unwrap();
        }
    }
    mirror
        .app
        .scoped_rooms()
        .set_mirrored_spaces(std::collections::BTreeSet::from([room_id]));
    assert!(mirror.app.scoped_rooms().is_mirrored(room_id));

    let network = MemoryNetwork::new();
    let owner_runtime = spawn_runtime(&network, &owner);
    let mirror_runtime = spawn_runtime(&network, &mirror);
    let writer_runtime = spawn_runtime(&network, &writer);

    // The channel Yapp's message, then a plain one.
    let dir = tempfile::tempdir().unwrap();
    let blobs = hub_net::FilesystemBlobStore::load(dir.path().join("blobs"))
        .await
        .unwrap();
    let source = dir.path().join("probe.xdc");
    std::fs::write(&source, b"PK probe bundle").unwrap();
    wait_until_ok(|| {
        owner.app.scoped_rooms().ensure_writer_lane(
            &owner.device,
            room_id,
            channel_id,
            test_now_ms(),
        )
    })
    .await;
    let mut staged = owner
        .app
        .scoped_rooms()
        .stage_attachments(
            &owner.device,
            &blobs,
            room_id,
            channel_id,
            vec![super::ScopedOutgoingAttachment {
                source_path: source,
                file_name: hub_core::content::ContentFileName::new("probe.xdc".to_owned()).unwrap(),
                media_type: hub_core::wire::ContentType::new("application/zip".to_owned()).unwrap(),
            }],
            test_now_ms(),
            None,
        )
        .await
        .unwrap();
    staged.start_app("Probe", None, [0x31; 32]).unwrap();
    let create = owner
        .app
        .scoped_rooms()
        .commit_staged_attachments(&owner.device, &mut staged, "", &[], None, test_now_ms())
        .unwrap()
        .operation_id;
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "r59-hello",
            test_now_ms(),
        )
        .unwrap();
    let app_of = |account: &TestAccount| {
        account
            .app
            .scoped_rooms()
            .channel_app_instance(&account.device, room_id, channel_id, create)
            .ok()
            .flatten()
    };
    wait_for(|| has_message_text(&mirror, room_id, channel_id, "r59-hello")).await;
    wait_for(|| app_of(&mirror).is_some()).await;
    // Both the owner and the member write into the Yapp.
    let held = |account: &TestAccount| -> Vec<String> {
        let Some(record) = app_of(account) else {
            return Vec::new();
        };
        let _ = account
            .app
            .scoped_rooms()
            .sync_channel_app(&account.device, &record);
        let key = hub_crypto::WebxdcStorageKey::for_device(&account.device);
        let mut held: Vec<String> = account
            .app
            .store()
            .webxdc_state()
            .updates(&key, record.account, &record.instance, 0, 1_000)
            .unwrap()
            .into_iter()
            .map(|update| String::from_utf8(update.payload).unwrap())
            .collect();
        held.sort();
        held
    };
    wait_for(|| app_of(&writer).is_some()).await;
    let mut wanted = Vec::new();
    for (account, name) in [(&owner, "owner"), (&writer, "member")] {
        let record = app_of(account).unwrap();
        for n in 0..3 {
            let payload = format!(r#"{{"from":"{name}","n":{n}}}"#);
            wait_until_ok(|| {
                account.app.scoped_rooms().send_channel_app_update(
                    &account.device,
                    &record,
                    &payload,
                    "",
                    test_now_ms(),
                )
            })
            .await;
            wanted.push(payload);
        }
    }
    wanted.sort();
    wait_for(|| held(&mirror) == wanted).await;

    // The invite is made while the owner is up; then only the mirror stays.
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, joiner.account_id(), test_now_ms())
        .expect("invite the joiner");
    let invite_id = ticket.invite_operation.unsigned.operation_id;
    wait_for(|| {
        governance::state(&mirror.app, room_id).is_ok_and(|state| state.invite(invite_id).is_some())
    })
    .await;
    let _ = owner_runtime.shutdown().await;
    let _ = writer_runtime.shutdown().await;

    // The joiner, choosing the last 7 days, joins at the mirror: the mirror
    // admits its acceptance and pays the join's seals, as its join exchange
    // does for an invite it holds (`join::finish_ticket_join`).
    joiner
        .app
        .scoped_rooms()
        .choose_join_history_window(
            room_id,
            hub_store::RoomScopedHistoryChoice::Last7Days,
            test_now_ms(),
        )
        .unwrap();
    joiner.app.scoped_rooms().register_account_authority(
        mirror
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    mirror.app.scoped_rooms().register_account_authority(
        joiner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    // The mirror relays the owner's authority, as a session's authority pages do.
    joiner.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    joiner.app.scoped_rooms().register_account_authority(
        writer
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    let mut space_ops =
        authoring::fetch_scope_operations(mirror.app.store(), authoring::space_scope(room_id))
            .unwrap();
    space_ops.push(ticket.invite_operation.clone());
    joiner
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .unwrap();
    let request = joiner
        .app
        .scoped_rooms()
        .request_join(&joiner.device, &ticket, test_now_ms())
        .unwrap();
    let accept = joiner
        .app
        .scoped_rooms()
        .accept_join(&joiner.device, &ticket, request, test_now_ms())
        .unwrap();
    let report = mirror
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept.clone()], Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept.unsigned.operation_id));
    mirror
        .app
        .scoped_rooms()
        .seal_join(&mirror.device, room_id, joiner.account_id(), test_now_ms())
        .expect("the mirror seals the join");
    let joiner_runtime = spawn_runtime(&network, &joiner);
    tokio::time::timeout(
        Duration::from_secs(60),
        wait_for(|| has_message_text(&joiner, room_id, channel_id, "r59-hello")),
    )
    .await
    .expect("the joiner reads the plain message from the mirror alone");
    tokio::time::timeout(
        Duration::from_secs(60),
        wait_for(|| app_of(&joiner).is_some()),
    )
    .await
    .expect("the joiner opens the channel Yapp from the mirror alone");
    tokio::time::timeout(
        Duration::from_secs(60),
        wait_for(|| held(&joiner) == wanted),
    )
    .await
    .expect("the joiner holds every update from the mirror alone");

    let _ = mirror_runtime.shutdown().await;
    let _ = joiner_runtime.shutdown().await;
}
