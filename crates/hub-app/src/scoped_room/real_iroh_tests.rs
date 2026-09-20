//! ADR 0055 plan slice S14: the same two-account scoped-protocol scenario
//! `session_runtime_tests.rs`/`sync_tests.rs`/`join_tests.rs` already prove
//! entirely over `hub_net::scoped_link::MemoryNetwork` with a paused clock,
//! run once over real Iroh (`EndpointMode::LocalOnly`) instead.
//!
//! ## What only this file can prove
//!
//! `MemoryNetwork`'s own doc says it plainly: "This hides real QUIC flow
//! control and stream limits; the equivalent tests over real Iroh cover
//! that gap." Every in-memory test's link is a `tokio::io::duplex` pair with
//! a fixed 64 KiB local buffer and no notion of a QUIC stream's own dynamic
//! flow-control window, per-packet framing, or congestion control -- it can
//! prove the *protocol* (handshake, join exchange, heads/want/ops-push,
//! chase rounds) is correct, but it cannot prove that protocol still works
//! once a real QUIC stream's receive window is genuinely exhausted mid
//! session and the sender has to wait for the peer to actually drain it.
//! This file's single test pushes enough live traffic through one
//! already-established real session to force exactly that (see
//! [`FLOW_CONTROL_MESSAGE_COUNT`]'s own doc for the sizing), which is the
//! last bullet under the plan's own "Risks" section this slice exists to
//! close.
//!
//! ## Why this drives explicit endpoint addresses
//!
//! This test binds two real `iroh::Endpoint`s with `EndpointConfig::new(secret,
//! EndpointMode::LocalOnly).bind()` and hands the owner's own `.addr()`
//! straight to `IrohScopedDialer::dial`, with `IrohScopedListener::bind` on
//! the owner's side -- exactly what `hub-net`'s own
//! `iroh_link_round_trips_frames_local_only` already does. This is
//! deliberate, not a shortcut: `ScopedRoomSessionRuntime`'s own
//! reconciliation resolves a peer to a bare endpoint id and dials
//! `endpoint_addr_from_device_route(endpoint_id, None)` -- an address with
//! no direct addresses and no relay. That only ever resolves in production
//! because the desktop binds `EndpointMode::Public`, whose `presets::N0`
//! wires up real Iroh DNS discovery; `EndpointMode::LocalOnly` binds
//! `presets::Minimal`, which has no discovery at all, so a bare endpoint id
//! is unresolvable here *by design*. Supplying the address explicitly is
//! therefore the right shape for a `LocalOnly` test, not a workaround --
//! nobody should "fix" this into a bare-id dial. For the same reason (and
//! per this slice's own brief), this test drives `scoped_session_initiate`/
//! `scoped_session_accept` and `establish_and_join_scoped_session` directly,
//! exactly as `join_tests.rs` does for its own invitee-joins scenarios --
//! `establish_and_join_scoped_session` itself starts the ordinary S11b1
//! sync loop (`sync::spawn_from_established_stream`, `spawn_scoped_sync`'s
//! own sibling for a stream that has already been established rather than
//! opened fresh) the moment the join exchange finishes, so nothing here
//! calls `spawn_scoped_sync` a second time -- never through
//! `ScopedRoomSessionRuntime`.
//!
//! ## No paused clock
//!
//! Real endpoints need real time: unlike every sibling file above, this
//! test's own `#[tokio::test]` does not pass `start_paused = true`, so
//! `tokio::time::sleep`/`timeout`/`Instant::now` all observe genuine wall
//! time. [`with_timeout`] (copied from `hub-net`'s own `scoped_link.rs`
//! tests) bounds every finite network operation so a real regression fails
//! this test promptly instead of stalling the shared Cargo lane; [`wait_for`]
//! bounds its own polling loop the same way, just with a real deadline
//! instead of a virtual one. Every `now_ms` this test authors against is
//! derived from [`test_now_ms`] (real wall-clock milliseconds) plus a small
//! forward offset, never a small standalone constant like `1_040`: nothing
//! in `session.rs`/`join.rs`/`sync.rs` itself reads the real clock
//! independently of the `now_ms` a caller supplies, but `ScopedRoomSessionRuntime`'s
//! own inbound admission does (`session_runtime_tests.rs`'s own module doc
//! explains exactly why), and staying disciplined about real wall-clock
//! `now_ms` throughout -- especially the invite's own expiry, checked twice
//! over (at handshake classification and again at the join exchange) --
//! costs nothing and avoids that whole class of mistake regardless of which
//! code path might someday read the clock directly.
//!
//! ## Copied, not shared, helpers
//!
//! `TestAccount`/`test_now_ms`/`has_message_text`/`wait_for` are trimmed,
//! adapted copies of `session_runtime_tests.rs`'s own helpers of the same
//! name, and [`owner_creates_space_with_history_and_invite`] is copied the
//! same way from that file's own (singular) copy of `join_tests.rs`'s
//! helper -- per `session_runtime_tests.rs`'s own module doc about copying
//! rather than sharing helpers across sibling test modules.
//! [`collect_all_message_texts`]/[`flow_control_message_text`] are new to
//! this file.

use std::{sync::Arc, time::Duration};

use hub_core::{
    content::{CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES},
    ids::{AccountId, RoomChannelId, RoomId},
    limits::{
        CHANNEL_OBJECT_IDENTITY_BYTES, ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES,
        ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH,
    },
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointConfig, EndpointMode, IrohScopedDialer, IrohScopedListener, ScopedDialer,
    ScopedListener,
};
use hub_store::LocalIdentity;
use iroh::SecretKey;

use crate::{HubApp, InitialVaultProtector};

use super::{
    MAX_SCOPED_MESSAGE_PAGE_MESSAGES, ScopedInviteTicket, ScopedMessageContent,
    ScopedMessagePageRequest, ScopedSessionVisibility, establish_and_join_scoped_session,
    scoped_session_accept, scoped_session_initiate,
};

/// Bound on every discrete, finite network operation this test awaits
/// (endpoint bind, dial/accept, handshake, join exchange). Copied in spirit
/// from `hub-net`'s own `scoped_link.rs::with_timeout`, just with a more
/// generous bound: real crypto plus real (tempdir-backed) store commits on
/// both sides make this slower than that file's own bare frame round trip.
const OPERATION_TIMEOUT: Duration = Duration::from_secs(30);

/// Hard ceiling (real time) on [`wait_for`]'s own polling loop. Generous
/// enough to cover the flow-control batch's own catch-up, which is by far
/// the slowest thing this test waits on.
const WAIT_FOR_HARD_BOUND: Duration = Duration::from_secs(90);

/// Slack subtracted below [`LARGE_MESSAGE_TEXT_BYTES`]'s own tight
/// arithmetic bound, so that bound stays correct even if this test's own
/// reasoning about the content-container framing below is off by a handful
/// of bytes. Not a stand-in for the real derivation -- everything else
/// subtracted alongside it *is* that derivation.
const CIPHERTEXT_OVERHEAD_SAFETY_MARGIN_BYTES: usize = 256;

/// The largest `text` this test can hand `ScopedRoomUseCases::send_text`
/// while keeping its encrypted channel object's ciphertext under the wire's
/// own per-object ceiling, `ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES` --
/// the bound `sync.rs`'s `resolve_object_for_operation` enforces
/// (`BoundedBytes::new(stored.ciphertext)?`) on every object it packs into
/// an `OpsPush`, which is *tighter* than `send_text`'s own looser
/// `MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES` (16 KiB) plaintext check: a message
/// at that plaintext ceiling would encrypt to a ciphertext the wire itself
/// then refuses to carry.
///
/// This mirrors `hub_store::room_scoped_admission`'s own private
/// `MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES` derivation (identity prefix, one
/// content-container chunk's header/manifest/tag framing, plaintext) run in
/// reverse, solving for the plaintext instead of the ciphertext:
/// `CHANNEL_OBJECT_IDENTITY_BYTES` is that identity's own validated
/// *maximum* encoded size (`ChannelObjectIdentity`'s own `CanonicalBody`
/// bound), so this stays a safe upper bound on the resulting ciphertext
/// regardless of this test's own identity's exact encoded length, and
/// `CONTENT_CONTAINER_PREFIX_BYTES` already bundles the container header
/// plus the encrypted manifest that same content-container format always
/// writes ahead of the one AEAD-sealed chunk (small enough here to need
/// only one) that carries the identity and the message text together.
const LARGE_MESSAGE_TEXT_BYTES: usize = ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES
    - CHANNEL_OBJECT_IDENTITY_BYTES
    - CONTENT_CONTAINER_PREFIX_BYTES
    - CONTENT_AEAD_TAG_BYTES
    - CIPHERTEXT_OVERHEAD_SAFETY_MARGIN_BYTES;

/// How many [`LARGE_MESSAGE_TEXT_BYTES`]-sized messages the flow-control
/// batch authors, back to back with no `.await` between them (so every one
/// is already queued for live push -- see `sync.rs`'s own module doc step
/// 6 -- before the owner's own sync-loop task gets to write even the
/// first): four full `ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH`-sized
/// `OpsPush` batches' worth, so no legitimate batching
/// (`sync.rs::send_ops_push_batches`) could ever carry this as one frame.
///
/// Their combined ciphertext -- `FLOW_CONTROL_MESSAGE_COUNT` times each
/// object's own worst-case size, `ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES`
/// -- is exactly 2 MiB at that worst case (this test's own actual messages,
/// sized down by `CIPHERTEXT_OVERHEAD_SAFETY_MARGIN_BYTES` per object, land
/// a little under it). `hub_net::endpoint::hub_transport_config` builds its
/// `QuicTransportConfig` from `noq::TransportConfig::default` and never
/// overrides `stream_receive_window`, so every scoped-room QUIC stream this
/// codebase ever opens -- in this test and in production alike -- runs
/// under that default's own per-stream flow-control receive window:
/// `(12_500_000 bytes/s / 1000) * 100 ms` = 1,250,000 bytes, about 1.19
/// MiB (`noq-proto`'s own `TransportConfig::default`, vendored source read
/// directly since this is not a `hub-core` constant). This batch's ~2 MiB
/// is comfortably past that -- not a bare majority over it -- so the
/// owner's own sync-loop write genuinely has to block on the invitee
/// actually draining and acknowledging bytes at least once, not just queue
/// everything into slack the window already had.
const FLOW_CONTROL_MESSAGE_COUNT: usize = ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH * 4;

/// Unique per-message marker prefix for the flow-control batch, so
/// [`collect_all_message_texts`]'s result can be filtered down to exactly
/// this batch (the channel also holds the pre-join history message and the
/// two ordinary post-join messages) without relying on message count alone.
const FLOW_CONTROL_MESSAGE_PREFIX: &str = "flow-control-message-";

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Copied and trimmed from `session_runtime_tests.rs`'s own
/// `TestAccount` of the same shape: an owned `Arc<DeviceKeyBundle>`, via one
/// throwaway `LocalOnly` bind purely to move the device out of its vault
/// session (`DeviceKeyBundle` deliberately has no `Clone`). Unlike every
/// sibling file, the transport this test's own session actually runs over
/// is never this throwaway bind -- it is the separate, explicitly-addressed
/// pair of real `iroh::Endpoint`s the test function itself binds and keeps
/// alive; see the module doc.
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
}

/// Real wall-clock milliseconds. Copied from `session_runtime_tests.rs`'s
/// own helper of the same name; see the module doc for why every `now_ms`
/// this test authors against is derived from this rather than a small
/// standalone constant.
fn test_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .expect("system clock is available and in range")
}

/// Bounds one `.await` so a regression in the real transport or the
/// session/join/sync code it carries fails this test promptly instead of
/// hanging until the coordinator's own kill bound. Copied in spirit from
/// `hub-net`'s own `scoped_link.rs::with_timeout` (see [`OPERATION_TIMEOUT`]'s
/// own doc for the bound itself).
async fn with_timeout<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(OPERATION_TIMEOUT, future)
        .await
        .expect("operation must not hang past the test's timeout bound")
}

/// Creates a Space as `owner`, invites `invitee_account`, and authors one
/// pre-join message -- copied from `session_runtime_tests.rs`'s own
/// `owner_creates_space_with_history_and_invite` (itself copied from
/// `join_tests.rs`'s `owner_creates_space_with_history_and_invites`), per
/// this file's own doc comment about copying rather than sharing helpers.
/// `invitee_account`'s own store is left completely untouched: it must
/// join over the real link below with nothing but the returned ticket, the
/// exact starting point this slice's own join exchange exists to handle.
fn owner_creates_space_with_history_and_invite(
    owner: &TestAccount,
    invitee_account: AccountId,
    base_ms: u64,
) -> (RoomId, RoomChannelId, ScopedInviteTicket) {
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

/// Whether `account` currently sees a message with exactly `text` in
/// `channel_id`. Copied from `session_runtime_tests.rs`'s own helper of the
/// same name; a single default-sized page is always enough here, since
/// every call site checks for a message that is still among the newest few
/// at the time it is polled.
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

/// Polls `condition` every 20 real milliseconds until it becomes true,
/// bounded by [`WAIT_FOR_HARD_BOUND`] of real time. Structurally the same
/// as every sibling file's own `wait_for`, just sleeping in real time
/// instead of relying on a paused clock's auto-advance, since this test
/// runs no paused clock at all -- see the module doc.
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
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Every message `account` currently sees in `channel_id`, oldest first.
/// `ScopedRoomUseCases::messages` itself pages newest-first and bounded by
/// [`MAX_SCOPED_MESSAGE_PAGE_MESSAGES`] (100); this walks every page via
/// `next_cursor` and reverses the concatenated result, since this test's
/// own channel holds more messages than one page once the flow-control
/// batch lands. Panics on a message that is not yet a fully resolved
/// `Text`: every call site here only reads after already having waited for
/// the specific message it cares about, so an unresolved one at that point
/// would itself be the bug under test, not a condition to tolerate.
fn collect_all_message_texts(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<String> {
    let mut newest_first = Vec::new();
    let mut before = None;
    loop {
        let page = account
            .app
            .scoped_rooms()
            .messages(
                &account.device,
                room_id,
                channel_id,
                ScopedMessagePageRequest {
                    before,
                    limit: MAX_SCOPED_MESSAGE_PAGE_MESSAGES,
                },
            )
            .expect("read a page of messages");
        for message in &page.messages {
            let ScopedMessageContent::Text(text) = &message.content else {
                panic!(
                    "expected fully resolved text content, found {:?}",
                    message.content
                );
            };
            newest_first.push(text.clone());
        }
        match page.next_cursor {
            Some(cursor) => before = Some(cursor),
            None => break,
        }
    }
    newest_first.reverse();
    newest_first
}

/// Deterministically builds the `index`th flow-control message: a short,
/// unique, orderable marker (used both to filter
/// [`collect_all_message_texts`]'s result down to this batch and to prove
/// ordering, since two calls with the same `index` always produce the
/// identical string) padded with filler up to exactly
/// [`LARGE_MESSAGE_TEXT_BYTES`].
fn flow_control_message_text(index: usize) -> String {
    let mut text = format!("{FLOW_CONTROL_MESSAGE_PREFIX}{index:04}-");
    let filler_len = LARGE_MESSAGE_TEXT_BYTES.saturating_sub(text.len());
    text.extend(std::iter::repeat('x').take(filler_len));
    text
}

/// ADR 0055 plan slice S14. Owner creates a Space and a channel, invites a
/// second account, and the invitee joins over a real Iroh link through the
/// genuine S11b2 join exchange, receiving the owner's pre-join history
/// (mirrors `join_tests.rs::invitee_joins_over_session_and_receives_history`
/// and `session_runtime_tests.rs`'s own S15 join tests, over real iroh
/// instead of `MemoryNetwork`). Both accounts then author a message and
/// both converge on the other's. Finally, the owner pushes
/// [`FLOW_CONTROL_MESSAGE_COUNT`] near-the-inline-ceiling messages through
/// that same already-established session in one uninterrupted burst -- see
/// that constant's own doc for exactly why this volume, over real Iroh,
/// necessarily exercises genuine QUIC flow control and multi-frame chunking
/// in a way no in-memory test can -- and every one of them must still
/// arrive at the invitee, in authorship order, with its text intact.
#[cfg(windows)]
// A multi-threaded runtime, unlike every in-memory sibling test here: the
// store commits this scenario drives are synchronous, so on a
// current-thread runtime both accounts' commits serialise onto the one
// thread and the flow-control batch below takes about eight times as long
// (measured 2026-09-20: 162s against 21s for the same 128 messages). The
// desktop's own runtime is multi-threaded, so this is also the more
// faithful shape; the serialisation is a property of blocking store IO
// inside async tasks, recorded for B1 rather than worked around here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owner_and_invitee_converge_over_real_iroh_under_flow_control_pressure() {
    let base_ms = test_now_ms();
    let owner = TestAccount::create("s14-owner").await;
    let invitee = TestAccount::create("s14-invitee").await;
    let invitee_account = invitee.account_id();

    let (room_id, channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee_account, base_ms);

    // Real Iroh transport, explicit addresses -- see the module doc.
    let owner_endpoint = with_timeout(
        EndpointConfig::new(SecretKey::from_bytes(&[141; 32]), EndpointMode::LocalOnly).bind(),
    )
    .await
    .expect("bind owner's real endpoint");
    let owner_addr = owner_endpoint.addr();
    let listener = IrohScopedListener::bind(owner_endpoint, ROOM_SCOPED_SESSION_ALPN);

    let invitee_endpoint = with_timeout(
        EndpointConfig::new(SecretKey::from_bytes(&[142; 32]), EndpointMode::LocalOnly).bind(),
    )
    .await
    .expect("bind invitee's real endpoint");
    let dialer = IrohScopedDialer::new(invitee_endpoint.clone());

    let (dial_result, accept_result) = tokio::join!(
        with_timeout(dialer.dial(owner_addr, ROOM_SCOPED_SESSION_ALPN)),
        with_timeout(listener.accept()),
    );
    let invitee_link = dial_result.expect("invitee dials the owner over real iroh");
    let owner_link = accept_result.expect("owner accepts the invitee's real iroh link");

    let handshake_now_ms = base_ms + 1_000;
    let (initiated, accepted) = tokio::join!(
        with_timeout(scoped_session_initiate(
            &invitee.app,
            invitee_link.clone(),
            room_id,
            &invitee.device,
            handshake_now_ms,
        )),
        with_timeout(scoped_session_accept(
            &owner.app,
            owner_link.clone(),
            &owner.device,
            handshake_now_ms,
        )),
    );
    let invitee_session = initiated.expect("invitee completes the handshake as initiator");
    let owner_session = accepted.expect("owner completes the handshake as responder");
    assert_eq!(invitee_session.visibility, ScopedSessionVisibility::Invitee);
    assert_eq!(owner_session.visibility, ScopedSessionVisibility::Invitee);

    let join_now_ms = base_ms + 1_100;
    let (invitee_joined, owner_joined) = tokio::join!(
        with_timeout(establish_and_join_scoped_session(
            Arc::clone(&invitee.app),
            invitee_link,
            invitee_session,
            &invitee.device,
            Some(&ticket),
            join_now_ms,
        )),
        with_timeout(establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            owner_link,
            owner_session,
            &owner.device,
            None,
            join_now_ms,
        )),
    );
    let invitee_handle = invitee_joined.expect("invitee joins over the real iroh link");
    let owner_handle = owner_joined.expect("owner admits the join over the real iroh link");

    // Proves the invitee's own sync loop chased the whole causal chain back
    // (Space genesis, invite, its own acceptance, channel creation, its
    // channel access grant and epoch key, and finally the message) over the
    // real link, with no manual import anywhere above.
    wait_for(|| has_message_text(&invitee, room_id, channel_id, "before you joined")).await;

    invitee
        .app
        .scoped_rooms()
        .ensure_writer_lane(&invitee.device, room_id, channel_id, base_ms + 1_200)
        .expect("invitee opens its own writer lane after joining");
    invitee
        .app
        .scoped_rooms()
        .send_text(
            &invitee.device,
            room_id,
            channel_id,
            "hello from invitee",
            base_ms + 1_210,
        )
        .expect("invitee sends its first live message");
    owner
        .app
        .scoped_rooms()
        .send_text(
            &owner.device,
            room_id,
            channel_id,
            "hello from owner",
            base_ms + 1_220,
        )
        .expect("owner sends a live message after the join");

    wait_for(|| has_message_text(&owner, room_id, channel_id, "hello from invitee")).await;
    wait_for(|| has_message_text(&invitee, room_id, channel_id, "hello from owner")).await;

    // The part only real iroh can prove: push a batch whose combined
    // ciphertext comfortably exceeds one QUIC stream's flow-control window
    // through this same session -- see `FLOW_CONTROL_MESSAGE_COUNT`'s own
    // doc. Authored in one tight, non-`.await`ing loop so every message is
    // already queued for live push before either side's sync-loop task
    // gets to write even the first of them.
    let flow_control_texts: Vec<String> = (0..FLOW_CONTROL_MESSAGE_COUNT)
        .map(flow_control_message_text)
        .collect();
    let flow_control_base_ms = base_ms + 2_000;
    for (index, text) in flow_control_texts.iter().enumerate() {
        let now_ms = flow_control_base_ms + index as u64;
        owner
            .app
            .scoped_rooms()
            .send_text(&owner.device, room_id, channel_id, text, now_ms)
            .unwrap_or_else(|error| panic!("owner sends flow-control message {index}: {error:?}"));
    }

    let last_text = flow_control_texts
        .last()
        .expect("flow-control batch is non-empty");
    wait_for(|| has_message_text(&invitee, room_id, channel_id, last_text)).await;

    let invitee_flow_texts: Vec<String> = collect_all_message_texts(&invitee, room_id, channel_id)
        .into_iter()
        .filter(|text| text.starts_with(FLOW_CONTROL_MESSAGE_PREFIX))
        .collect();
    assert_eq!(
        invitee_flow_texts, flow_control_texts,
        "every flow-control message must reach the invitee in authorship order, with its \
         text unchanged"
    );

    // The owner's own local view was never in doubt (it authored every one
    // of these), but re-deriving it the same paginated way cross-checks
    // that helper against a second, independent store rather than trusting
    // it once.
    let owner_flow_texts: Vec<String> = collect_all_message_texts(&owner, room_id, channel_id)
        .into_iter()
        .filter(|text| text.starts_with(FLOW_CONTROL_MESSAGE_PREFIX))
        .collect();
    assert_eq!(
        owner_flow_texts, flow_control_texts,
        "the owner's own local view must match exactly what it authored"
    );

    let _ = invitee_handle.stop().await;
    let _ = owner_handle.stop().await;
    with_timeout(invitee_endpoint.close()).await;
}
