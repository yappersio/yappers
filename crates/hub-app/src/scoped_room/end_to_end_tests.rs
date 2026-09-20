//! In-process end-to-end tests for ADR 0055 plan slice S13: "In-memory
//! two-account end-to-end test, including partition, heal, restart and
//! delivery permutations." Every test here runs two full
//! [`ScopedRoomSessionRuntime`]s over `hub_net::scoped_link::MemoryNetwork`
//! with a paused clock -- the exact shape `session_runtime_tests.rs`'s own
//! `two_runtimes_converge_a_message_end_to_end` already proves for a single
//! live message, extended here to interleaved multi-author convergence, a
//! cold join, partition/heal, a mid-test runtime restart, and a
//! visibility-gated delivery permutation. No test drives a session by hand
//! (calling `scoped_session_initiate`/`scoped_session_accept`/
//! `spawn_scoped_sync`/`establish_and_join_scoped_session` directly from the
//! test body) *except* [`invitee_joins_over_the_runtimes_and_receives_history`],
//! whose own doc comment explains the one call this codebase genuinely has
//! no runtime-driven path for yet.
//!
//! `TestAccount`/`join_space`/`has_message_text`/`wait_for`/`settle` are
//! trimmed, adapted copies of `session_runtime_tests.rs`'s own helpers of
//! the same name, per that module's (and `sync_tests.rs`'s) own doc comment
//! about copying rather than sharing helpers across sibling test modules;
//! only the helpers this file actually uses are kept. [`message_summaries`]
//! and [`wait_until_ok`] are new to this file.
//!
//! Two tests fall short of the letter of "no manual session call anywhere"
//! and say so in their own doc comments rather than silently working around
//! it: [`invitee_joins_over_the_runtimes_and_receives_history`] (member's
//! own first cold dial has no runtime-driven path to redeem an invite
//! ticket yet -- `session_runtime.rs::reconcile_targets` only ever dials a
//! peer already folded as a current Space member) and
//! [`a_message_that_arrives_before_its_channel_access_is_delivered_after`]
//! (this codebase's current single-epoch design makes a channel access
//! grant and its epoch key grant land atomically whenever a full-runtime
//! peer pair can grant access at all, so the exact "admission blocked on a
//! not-yet-delivered dependency" ordering the plan asked for cannot be
//! produced through the public API without a hand-fed frame).

use std::{sync::Arc, time::Duration};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedListener, endpoint_addr_from_device_route,
};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector};

use super::{
    SCOPED_SYNC_ANTI_ENTROPY_INTERVAL, ScopedMessageContent, ScopedMessagePageRequest,
    ScopedRoomSessionRuntime, ScopedSessionVisibility, authoring,
    establish_and_join_scoped_session, scoped_session_initiate,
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

/// Hard ceiling embedded in [`wait_for`]/[`wait_until_ok`] themselves
/// (virtual time). Mirrors `session_runtime_tests.rs`'s/`sync_tests.rs`'s
/// own constant of the same name and purpose.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(120);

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
/// bootstrap Space membership *before* spawning either runtime, exactly
/// like `two_runtimes_converge_a_message_end_to_end` already does: the two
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
    page.messages.iter().any(
        |message| matches!(&message.content, ScopedMessageContent::Text(value) if value == text),
    )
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
            let ScopedMessageContent::Text(text) = message.content else {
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
/// This test's own two phases are deliberately not symmetric, and that
/// asymmetry is the interesting part, not an oversight:
///
/// **Phase A**, the one manual step this codebase cannot yet avoid: member
/// dials straight at the owner's own already-running
/// [`ScopedRoomSessionRuntime`] and drives its own initiator/invitee side of
/// the S11a handshake and S11b2 join exchange by hand
/// ([`scoped_session_initiate`]/[`establish_and_join_scoped_session`]).
/// *Owner's* whole half of this exchange is genuinely runtime-driven with no
/// test code involved at all: that runtime's inbound accept path
/// (`session_runtime.rs::run_inbound_accept`) classifies an unrecognised
/// dialer and runs the *issuer* side generically, exactly as it would for a
/// real incoming invitee dial in production (see `account_network_runtime.rs`'s
/// own `ScopedRoomSessionRuntime::spawn` wiring, which registers this same
/// accept path against the shared production router). Member's side cannot
/// be driven by *its own* runtime instead: `session_runtime.rs::reconcile_targets`
/// only ever dials a peer this store already folds as a *current member* of
/// an *already-known* room (`if !state.is_member(local_account_id) {
/// continue }`, and its target list, `space_member_accounts`, never names a
/// mere invitee) -- a brand-new invitee holding only an out-of-band ticket
/// has no local membership yet on *either* side, so neither runtime's own
/// reconcile loop would ever dial the other for it. Nothing else in this
/// codebase wires a "redeem this ticket" outbound dial into the runtime
/// either -- `hub_app`'s crate root re-exports `scoped_session_initiate`/
/// `establish_and_join_scoped_session` publicly for exactly this
/// still-unbuilt caller (a future "accept invite" UI action). This is
/// therefore the minimum irreducible manual step, not a shortcut around a
/// path that already exists.
///
/// **Phase B**: once the join finishes and its history is confirmed, the
/// hand-driven session is stopped cleanly and member's *own*
/// [`ScopedRoomSessionRuntime`] is spawned for the first time -- now that
/// member is genuinely a local Space member, its reconcile loop finds owner
/// as a peer and reconnects on its own. Everything from here on (a message
/// each direction) is proven with zero manual session calls, over the exact
/// same owner runtime that ran through the whole join above.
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
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member_account, base + 40)
        .expect("invite member");

    let network = MemoryNetwork::new();
    let owner_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&owner.app),
        owner.identity,
        Arc::clone(&owner.device),
        network.dialer(owner.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(owner.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
    );

    // Phase A -- see the doc comment above for exactly why this one dial and
    // its handshake/join exchange are driven by hand. It lands on owner's
    // own already-registered, already-running listener.
    let dialer = network.dialer(member.endpoint_id());
    let owner_addr = endpoint_addr_from_device_route(owner.endpoint_id(), None)
        .expect("owner's own endpoint id converts to a dialable address");
    let link = dialer
        .dial(owner_addr, ROOM_SCOPED_SESSION_ALPN)
        .await
        .expect("member dials owner's already-running runtime");
    let member_session = scoped_session_initiate(
        &member.app,
        Arc::clone(&link),
        room_id,
        &member.device,
        base + 1_000,
    )
    .await
    .expect("member initiates the handshake");
    assert_eq!(member_session.visibility, ScopedSessionVisibility::Invitee);
    let member_handle = establish_and_join_scoped_session(
        Arc::clone(&member.app),
        link,
        member_session,
        &member.device,
        Some(&ticket),
        base + 1_100,
    )
    .await
    .expect("member joins over the session; the join exchange itself carries the history");

    tokio::time::timeout(
        Duration::from_secs(30),
        wait_for(|| has_message_text(&member, room_id, channel_id, "before you joined")),
    )
    .await
    .expect("member converged on the owner's pre-existing history within 30 virtual seconds");

    let member_state = authoring::fetch_state(
        member.app.store(),
        room_id,
        &[authoring::space_scope(room_id)],
    )
    .expect("member folds its own space state");
    assert!(
        member_state.is_member(member_account),
        "member's own store must consider it a Space member after joining"
    );

    // Tear the hand-driven session down cleanly before handing the account
    // over to its own runtime, so the two never race for the same peer.
    member_handle
        .stop()
        .await
        .expect("the hand-driven join session stops cleanly");
    settle().await;

    // Phase B -- member's own runtime, spawned for the first time now that
    // it is genuinely a local member, takes over with no further manual
    // session call anywhere; owner's runtime is the exact same instance
    // that ran through the whole join above.
    let member_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&member.app),
        member.identity,
        Arc::clone(&member.device),
        network.dialer(member.endpoint_id()) as Arc<dyn ScopedDialer>,
        network.listen(member.endpoint_id(), ROOM_SCOPED_SESSION_ALPN) as Arc<dyn ScopedListener>,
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
/// runtimes' own ordinary mechanics alone.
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
///    the recipient's authority and fails outright if that authority is not
///    already known, so whenever it succeeds it *always* seals the
///    channel's current (in this slice, only) epoch key to the recipient in
///    the very same atomic commit as the access grant. Two full runtimes
///    always complete an S11a handshake (which durably persists each
///    side's authority) before either can grant anything, so the epoch
///    grant can never be observed arriving separately, later, in this
///    single-epoch slice.
///
/// So the closest honest scenario: the owner authors a message in a channel
/// the member cannot see *at all* yet (proven with a settled negative
/// assertion -- a structural guarantee from (1) above, not a timing race,
/// since no amount of settling changes what is visible), then grants
/// access. That one grant is simultaneously the message's admission
/// dependency and its read dependency landing; the message itself is not
/// pushed at grant time (only the grant operation is, over live push -- see
/// `sync.rs`'s own `send_live_admission`), so its delivery still genuinely
/// waits for the owner's session's next anti-entropy round, which this test
/// advances the clock past deterministically rather than guessing how fast
/// `wait_for`'s own auto-advance would otherwise find it.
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
        .create_channel(&owner.device, room_id, "general", 1_040)
        .expect("create channel");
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
            2_100,
        )
        .expect("grant member channel access, sealing the channel's current epoch key to it too");

    // The grant itself reaches member over live push almost at once; the
    // message authored *before* the grant existed already missed that
    // round's own visibility filter and only rejoins on the owner's next
    // anti-entropy round.
    tokio::time::advance(SCOPED_SYNC_ANTI_ENTROPY_INTERVAL + Duration::from_millis(1)).await;
    wait_for(|| has_message_text(&member, room_id, channel_id, "no access yet")).await;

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
