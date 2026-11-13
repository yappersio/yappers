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
//! This file's first test pushes enough live traffic through one
//! already-established real session to force exactly that (see
//! [`FLOW_CONTROL_MESSAGE_COUNT`]'s own doc for the sizing), which is the
//! last bullet under the plan's own "Risks" section this slice exists to
//! close. Its other two (ADR 0055 plan slice S17b) prove what no in-memory
//! test can either: that a redemption dials the addresses its link carries
//! -- see "Redeeming over a link's own addresses" below.
//!
//! ## Why this drives explicit endpoint addresses
//!
//! This test binds each device's own real `iroh::Endpoint` -- its device key, which its
//! manifest names, as a session requires (TH-35) -- in `EndpointMode::LocalOnly`, and hands
//! the owner's own `.addr()`
//! straight to `IrohScopedDialer::dial`, with `IrohScopedListener::bind` on
//! the owner's side -- exactly what `hub-net`'s own
//! `iroh_link_round_trips_frames_local_only` already does. This is
//! deliberate, not a shortcut: `ScopedRoomSessionRuntime`'s own
//! reconciliation resolves a peer to a bare endpoint id and dials
//! `endpoint_addr_from_device_route(endpoint_id, None)` -- an address with
//! no direct addresses and no relay. That only ever resolves in production
//! because the desktop binds `EndpointMode::Public`, whose address lookup
//! tries the dialer's own relays and asks the operator's pkarr relay
//! (`hub_net::EndpointMode`); `EndpointMode::LocalOnly` binds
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
//! ## Redeeming over a link's own addresses
//!
//! [`invitee_redeems_an_invite_over_the_addresses_its_link_carries`] and
//! [`requester_redeems_a_join_link_over_the_addresses_it_carries`] (ADR 0055
//! plan slice S17b) are the exception to the section above: they run two
//! full `ScopedRoomSessionRuntime`s over real `LocalOnly` endpoints
//! ([`spawn_real_runtime`]), because what they prove is precisely that a
//! redemption no longer dials a bare endpoint id. A native smoke on two
//! local-only desktops found every invite redemption failing at once with
//! `scoped_network_unavailable`: the link carried only its issuer's id,
//! which `presets::Minimal` cannot resolve. A link now carries its issuer's
//! live address -- the id plus the direct addresses and relay URLs its
//! endpoint reported when the link was made (`ScopedEndpointHint`) -- and a
//! redemption dials all of it. The invite test first asserts the premise
//! (the owner's bare id is undialable here); both then redeem from the
//! link's text alone. Only the redemption's own dial is at issue: the
//! session it installs carries everything after it, exactly as in
//! production.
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
//! this file, as are [`owner_creates_space_with_history`],
//! and [`spawn_real_runtime`] (ADR 0055 plan slice S17b).

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    channel_message_payload::CHANNEL_MESSAGE_TEXT_BYTES,
    ids::{AccountId, RoomChannelId, RoomId},
    limits::ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH,
    room_scoped_control::RoomScopedJoinPolicy,
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, IrohEndpoint, IrohEndpointAddr, IrohScopedDialer, IrohScopedListener,
    ScopedDialer, ScopedLink, ScopedLinkError, ScopedLinkFuture, ScopedListener,
};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, ScopedInviteLink, ScopedJoinLink};

use super::{
    MAX_SCOPED_MESSAGE_PAGE_MESSAGES, ScopedEndpointHint, ScopedInviteTicket,
    ScopedJoinLinkRedemption, ScopedMessageContent, ScopedMessagePageRequest,
    ScopedRoomSessionRuntime, ScopedSessionVisibility, establish_and_join_scoped_session,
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

/// The largest `text` this test can hand `ScopedRoomUseCases::send_text`
/// (ADR 0055 plan slice S23, owner decision 21): now that a message's
/// plaintext is a framed `ChannelMessagePayload` rather than bare UTF-8,
/// `send_text` itself refuses any longer text -- through
/// `channel_message_payload`'s own `ChannelMessageText::new` bound check --
/// before ever reaching the wire at all. `CHANNEL_MESSAGE_TEXT_BYTES` is
/// therefore simply the largest text this test, or any caller, can author
/// today; it needs no reverse derivation from the wire's own per-object
/// ciphertext ceiling the way this constant did before S23 framed the
/// plaintext.
///
/// That reverse derivation is no longer the binding constraint, but it is
/// still worth checking it stays slack: a text-only payload at this bound
/// encodes to `CHANNEL_MESSAGE_PAYLOAD_BYTES` minus the space S23 reserves
/// for up to eight attachment references (see that constant's own doc), and
/// even at `ChannelObjectIdentity`'s own validated *maximum* encoded size
/// (`CHANNEL_OBJECT_IDENTITY_BYTES`) plus one content-container chunk's own
/// fixed header/manifest/tag framing on top, the resulting ciphertext still
/// lands comfortably under `ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES` --
/// with margin to spare roughly the size of the reserved attachment budget
/// itself. `sync.rs`'s `resolve_object_for_operation` (`BoundedBytes::new(stored.ciphertext)?`)
/// therefore never has anything left to refuse here.
const LARGE_MESSAGE_TEXT_BYTES: usize = CHANNEL_MESSAGE_TEXT_BYTES;

/// How many [`LARGE_MESSAGE_TEXT_BYTES`]-sized messages the flow-control
/// batch authors, back to back with no `.await` between them (so every one
/// is already queued for live push -- see `sync.rs`'s own module doc step
/// 6 -- before the owner's own sync-loop task gets to write even the
/// first): four full `ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH`-sized
/// `OpsPush` batches' worth, so no legitimate batching
/// (`sync.rs::ops_push_frames_for`) could ever carry this as one frame.
///
/// Their combined ciphertext -- `FLOW_CONTROL_MESSAGE_COUNT` times each
/// object's own worst case at today's (attachment-free) text-only ceiling,
/// comfortably under `ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES` per
/// [`LARGE_MESSAGE_TEXT_BYTES`]'s own doc -- still lands at roughly 1.6 MiB,
/// well past `hub_net::endpoint::hub_transport_config`'s own per-stream
/// flow-control receive window: `QuicTransportConfig` is built from
/// `noq::TransportConfig::default`, never overriding `stream_receive_window`,
/// so every scoped-room QUIC stream this codebase ever opens -- in this test
/// and in production alike -- runs under that default's own window,
/// `(12_500_000 bytes/s / 1000) * 100 ms` = 1,250,000 bytes, about 1.19 MiB
/// (`noq-proto`'s own `TransportConfig::default`, vendored source read
/// directly since this is not a `hub-core` constant). Before S23 framed the
/// plaintext, this batch's worst case was closer to 2 MiB (this constant was
/// sized straight from the object's own 16 KiB ceiling); the margin over the
/// window is smaller now that `LARGE_MESSAGE_TEXT_BYTES` is `send_text`'s
/// own tighter bound, but still large enough -- several hundred KiB -- that
/// the owner's own sync-loop write genuinely has to block on the invitee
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
    /// The device's own `LocalOnly` endpoint, under the key its manifest names.
    node: crate::LocalDeviceNode,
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
        let node = with_timeout(unlocked.bind(EndpointMode::LocalOnly))
            .await
            .expect("bind the device's own endpoint");
        let device = node.shared_signing_device();
        Self {
            _dir: dir,
            app,
            identity,
            device,
            node,
        }
    }

    /// The device's own real endpoint.
    fn endpoint(&self) -> IrohEndpoint {
        self.node.endpoint().clone()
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
/// The ticket carries no endpoint hint, exactly as `invite` returns it; a
/// test that shares it as a link attaches one itself.
fn owner_creates_space_with_history_and_invite(
    owner: &TestAccount,
    invitee_account: AccountId,
    base_ms: u64,
) -> (RoomId, RoomChannelId, ScopedInviteTicket) {
    let (room_id, channel_id) = owner_creates_space_with_history(owner, base_ms);
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, invitee_account, base_ms + 40)
        .expect("invite the invitee");
    (room_id, channel_id, ticket)
}

/// The Space, channel, writer lane and pre-join message half of
/// [`owner_creates_space_with_history_and_invite`], on its own for ADR 0055
/// plan slice S17b's join-link test: its requester must hold no invite,
/// since the owner classifies an invited dialer an invitee, never a
/// join-link requester. Consumes `base_ms ..= base_ms + 30`.
fn owner_creates_space_with_history(owner: &TestAccount, base_ms: u64) -> (RoomId, RoomChannelId) {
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
        .expect("owner sends text before anyone joins");
    (room_id, channel_id)
}

/// A full [`ScopedRoomSessionRuntime`] for `account` over one real
/// `LocalOnly` endpoint -- an [`IrohScopedDialer`] and an
/// [`IrohScopedListener`] sharing it, as production shares the account's
/// own endpoint between the two (ADR 0055 plan slice S17b's tests).
fn spawn_real_runtime(account: &TestAccount, endpoint: &IrohEndpoint) -> ScopedRoomSessionRuntime {
    let dialer = IrohScopedDialer::new(endpoint.clone());
    let listener = IrohScopedListener::bind(endpoint.clone(), ROOM_SCOPED_SESSION_ALPN);
    ScopedRoomSessionRuntime::spawn(
        Arc::clone(&account.app),
        account.identity,
        Arc::clone(&account.device),
        Arc::new(dialer),
        Arc::new(listener),
    )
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
    page.messages.iter().any(|message| {
        matches!(
            &message.content,
            ScopedMessageContent::Available { text: Some(value), .. } if value == text
        )
    })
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
            let ScopedMessageContent::Available {
                text: Some(text), ..
            } = &message.content
            else {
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
/// identical string) padded with filler to the largest text a message holds,
/// within a few bytes of [`LARGE_MESSAGE_TEXT_BYTES`].
fn flow_control_message_text(index: usize) -> String {
    let text =
        super::test_support::largest_text(&format!("{FLOW_CONTROL_MESSAGE_PREFIX}{index:04}-"));
    assert!(text.len() <= LARGE_MESSAGE_TEXT_BYTES);
    text
}

/// ADR 0055 plan slice S14. Owner creates a Space and a channel, invites a
/// second account, and the invitee joins over a real Iroh link through the
/// genuine S11b2 join exchange, receiving the owner's pre-join history
/// (mirrors `join_tests.rs::joined_member_continues_in_the_same_session`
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
    let owner_endpoint = owner.endpoint();
    let owner_addr = owner_endpoint.addr();
    let listener = IrohScopedListener::bind(owner_endpoint, ROOM_SCOPED_SESSION_ALPN);

    let invitee_endpoint = invitee.endpoint();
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
            Arc::clone(&invitee.device),
            Some(&ticket),
            join_now_ms,
        )),
        with_timeout(establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            owner_link,
            owner_session,
            Arc::clone(&owner.device),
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

/// ADR 0055 plan slice S17b: the native smoke's own failure, over real
/// Iroh. `EndpointMode::LocalOnly` resolves no bare endpoint id, so the
/// owner is reachable only through the addresses a link carries -- asserted
/// first, by dialing the owner's bare id and failing exactly the way the
/// smoke's redemption did. The invitee's own [`ScopedRoomSessionRuntime`]
/// then redeems the invite from the link's text alone, the owner's live
/// endpoint address included, against the owner's own runtime, and receives
/// the pre-join history over the session that redemption installed.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invitee_redeems_an_invite_over_the_addresses_its_link_carries() {
    let base_ms = test_now_ms();
    let owner = TestAccount::create("s17b-invite-owner").await;
    let invitee = TestAccount::create("s17b-invite-invitee").await;
    let (room_id, channel_id, ticket) =
        owner_creates_space_with_history_and_invite(&owner, invitee.account_id(), base_ms);

    let owner_endpoint = owner.endpoint();
    let invitee_endpoint = invitee.endpoint();

    let invitee_dialer = IrohScopedDialer::new(invitee_endpoint.clone());
    let bare_id = IrohEndpointAddr::new(owner_endpoint.id());
    let bare_id_dial = with_timeout(invitee_dialer.dial(bare_id, ROOM_SCOPED_SESSION_ALPN)).await;
    assert!(
        matches!(bare_id_dial, Err(ScopedLinkError::Connect(_))),
        "a LocalOnly endpoint must not resolve the owner's bare endpoint id"
    );

    // The link the owner shares: its ticket plus its own endpoint's live
    // address, through the text a person pastes.
    let owner_hint = ScopedEndpointHint::from_endpoint_addr(&owner_endpoint.addr())
        .expect("the owner's endpoint reports its loopback address");
    let link_text = ScopedInviteLink::from_ticket(ScopedInviteTicket {
        issuer_endpoint_hint: Some(owner_hint),
        ..ticket
    })
    .and_then(ScopedInviteLink::into_text)
    .expect("encode the invite link");
    let redeemed_ticket = ScopedInviteLink::parse(&link_text)
        .expect("parse the invite link")
        .into_ticket();

    let owner_runtime = spawn_real_runtime(&owner, &owner_endpoint);
    let invitee_runtime = spawn_real_runtime(&invitee, &invitee_endpoint);

    let redeemed_room_id = with_timeout(invitee_runtime.redeem_invite(redeemed_ticket))
        .await
        .expect("the invitee redeems the invite over the link's own addresses");
    assert_eq!(redeemed_room_id, room_id);
    wait_for(|| has_message_text(&invitee, room_id, channel_id, "before you joined")).await;

    let _ = invitee_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
    with_timeout(invitee_endpoint.close()).await;
    with_timeout(owner_endpoint.close()).await;
}

/// ADR 0055 plan slice S17b, the join link's half of the same gap: a
/// requester's own [`ScopedRoomSessionRuntime`] redeems an `OPEN` Space's
/// join link from its text alone, reaching the owner's runtime over real
/// `LocalOnly` Iroh only through the address the link carries, joins on
/// that first redemption and receives the pre-join history.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requester_redeems_a_join_link_over_the_addresses_it_carries() {
    let base_ms = test_now_ms();
    let owner = TestAccount::create("s17b-join-owner").await;
    let requester = TestAccount::create("s17b-join-requester").await;
    let (room_id, channel_id) = owner_creates_space_with_history(&owner, base_ms);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            &owner.device,
            room_id,
            RoomScopedJoinPolicy::OPEN,
            base_ms + 40,
        )
        .expect("owner opens the Space to join links");

    let owner_endpoint = owner.endpoint();
    let requester_endpoint = requester.endpoint();

    let owner_hint = ScopedEndpointHint::from_endpoint_addr(&owner_endpoint.addr())
        .expect("the owner's endpoint reports its loopback address");
    let link_text = owner
        .app
        .scoped_rooms()
        .create_join_link(
            &owner.device,
            room_id,
            super::ScopedJoinLinkOptions {
                expires_in_ms: None,
                max_uses: None,
                requires_approval: false,
            },
            owner_hint,
            base_ms + 50,
        )
        .expect("owner creates a join link")
        .into_text()
        .expect("encode the join link");
    let join_link = ScopedJoinLink::parse(&link_text).expect("parse the join link");

    let owner_runtime = spawn_real_runtime(&owner, &owner_endpoint);
    let requester_runtime = spawn_real_runtime(&requester, &requester_endpoint);

    let outcome = with_timeout(requester_runtime.redeem_join_link(join_link, None, None))
        .await
        .expect("the requester redeems the join link over its own addresses");
    assert_eq!(outcome, ScopedJoinLinkRedemption::Joined(room_id));
    wait_for(|| has_message_text(&requester, room_id, channel_id, "before you joined")).await;

    let _ = requester_runtime.shutdown().await;
    let _ = owner_runtime.shutdown().await;
    with_timeout(requester_endpoint.close()).await;
    with_timeout(owner_endpoint.close()).await;
}

#[cfg(windows)]
struct Counted(IrohScopedDialer, AtomicUsize);
impl ScopedDialer for Counted {
    fn dial<'a>(
        &'a self,
        remote: IrohEndpointAddr,
        alpn: &'a [u8],
    ) -> ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.dial(remote, alpn)
    }
}

/// QUIC drops undelivered frames on application close: definitive refusals must survive it.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn join_refusals_over_quic_are_definitive_without_redial() {
    use hub_core::room_scoped_session::RoomScopedCloseCode;
    for banned in [false, true] {
        let owner = TestAccount::create("review-refusal-owner").await;
        let requester = TestAccount::create("review-refusal-requester").await;
        let now = test_now_ms();
        let (room, _) = owner_creates_space_with_history(&owner, now);
        let rooms = owner.app.scoped_rooms();
        rooms
            .set_join_policy(&owner.device, room, RoomScopedJoinPolicy::OPEN, now + 40)
            .unwrap();
        let issuer = owner.endpoint();
        let client = requester.endpoint();
        let link = rooms
            .create_join_link(
                &owner.device,
                room,
                super::ScopedJoinLinkOptions {
                    expires_in_ms: None,
                    max_uses: None,
                    requires_approval: false,
                },
                ScopedEndpointHint::from_endpoint_addr(&issuer.addr()).unwrap(),
                now + 50,
            )
            .unwrap();
        let link = if banned {
            rooms
                .ban_member(&owner.device, room, requester.account_id(), None, now + 60)
                .unwrap();
            link
        } else {
            ScopedJoinLink::new(
                room,
                link.link_operation_id(),
                hub_crypto::RoomJoinLinkKey::from_seed(zeroize::Zeroizing::new([0x5a; 32])),
                link.issuer_endpoint_hint().clone(),
            )
        };
        let owner_runtime = spawn_real_runtime(&owner, &issuer);
        let dialer = Arc::new(Counted(
            IrohScopedDialer::new(client.clone()),
            AtomicUsize::new(0),
        ));
        let runtime = ScopedRoomSessionRuntime::spawn(
            Arc::clone(&requester.app),
            requester.identity,
            Arc::clone(&requester.device),
            dialer.clone(),
            Arc::new(IrohScopedListener::bind(
                client.clone(),
                ROOM_SCOPED_SESSION_ALPN,
            )),
        );
        let error = with_timeout(runtime.redeem_join_link(link, None, None))
            .await
            .unwrap_err();
        assert!(!error.is_transient(), "{error:?}");
        let code = match &error {
            super::ScopedJoinLinkRedemptionError::JoinRefused(
                super::ScopedJoinError::ClosedByPeer { code, .. },
            )
            | super::ScopedJoinLinkRedemptionError::HandshakeFailed(
                super::ScopedSessionError::ClosedByPeer { code, .. },
            ) => *code,
            other => panic!("expected a real refusal, got {other:?}"),
        };
        assert_eq!(code, RoomScopedCloseCode::UNAUTHORIZED.code());
        assert_eq!(
            dialer.1.load(Ordering::Relaxed),
            1,
            "definitive refusal must not redial"
        );
        runtime.shutdown().await.unwrap();
        owner_runtime.shutdown().await.unwrap();
        client.close().await;
        issuer.close().await;
    }
}

/// A fresh Space/link is redeemed immediately through the real issuer. Two transient
/// action-admission misses after the handshake must reach the requester as BUSY and recover.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn immediate_new_space_join_retries_real_issuer_admission_until_ready() {
    let owner = TestAccount::create("batch17c-owner").await;
    let requester = TestAccount::create("batch17c-requester").await;
    let issuer = owner.endpoint();
    let client = requester.endpoint();
    let owner_runtime = spawn_real_runtime(&owner, &issuer);
    let dialer = Arc::new(Counted(
        IrohScopedDialer::new(client.clone()),
        AtomicUsize::new(0),
    ));
    let requester_runtime = ScopedRoomSessionRuntime::spawn(
        Arc::clone(&requester.app),
        requester.identity,
        Arc::clone(&requester.device),
        dialer.clone(),
        Arc::new(IrohScopedListener::bind(
            client.clone(),
            ROOM_SCOPED_SESSION_ALPN,
        )),
    );
    let now = test_now_ms();
    let (room, channel) = owner_creates_space_with_history(&owner, now);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_join_policy(&owner.device, room, RoomScopedJoinPolicy::OPEN, now + 40)
        .unwrap();
    let link = rooms
        .create_join_link(
            &owner.device,
            room,
            super::ScopedJoinLinkOptions {
                expires_in_ms: None,
                max_uses: None,
                requires_approval: false,
            },
            ScopedEndpointHint::from_endpoint_addr(&issuer.addr()).unwrap(),
            now + 50,
        )
        .unwrap();
    // Per-app injection acts only in record_signed_join_request, in the join exchange. Handshake,
    // proof of work, signing, admission, storage, and all frames use production code.
    owner
        .app
        .scoped_room_runtime
        .unavailable_join_admissions
        .store(2, Ordering::Relaxed);
    let outcome = with_timeout(requester_runtime.redeem_join_link(link, None, None))
        .await
        .unwrap();
    assert_eq!(outcome, ScopedJoinLinkRedemption::Joined(room));
    assert_eq!(
        owner
            .app
            .scoped_room_runtime
            .unavailable_join_admissions
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        dialer.1.load(Ordering::Relaxed),
        4,
        "one work ask, two BUSY refusals, then a successful join"
    );
    assert_eq!(
        owner.app.scoped_room_runtime.join_guard().verifications(),
        1,
        "transient retries reuse the verified work rather than spending the verification budget"
    );
    wait_for(|| has_message_text(&requester, room, channel, "before you joined")).await;
    requester_runtime.shutdown().await.unwrap();
    owner_runtime.shutdown().await.unwrap();
    client.close().await;
    issuer.close().await;
}
