//! ADR 0055 plan slice S11b1: the scoped session sync loop between two
//! members, over one [`hub_net::ScopedLink`] whose S11a handshake
//! ([`super::scoped_session_initiate`]/[`super::scoped_session_accept`])
//! already completed. No ALPN registration lives here (S11c); the S11b2
//! invitee join exchange lives in [`super::join`], which reuses this
//! module's own [`establish_sync_stream`]/[`spawn_from_established_stream`]
//! (`pub(super)`) to run its join-exchange frames over the exact same
//! stream before ever calling [`run_scoped_sync_loop`], so a session that
//! just admitted a new member continues into this loop without
//! reconnecting. [`spawn_scoped_sync`] itself only drives an
//! already-established (or, for a first-time joiner, freshly joined)
//! session's post-handshake traffic.
//!
//! ## The protocol loop
//!
//! The handshake's own bidirectional stream is not reused (`session.rs`
//! never returns it); this module opens a *second* bidirectional stream on
//! the same link, exactly the way one link carries many independent QUIC
//! streams in production. Whichever side was the handshake's
//! [`RoomScopedSessionRole::INITIATOR`] calls [`hub_net::ScopedLink::open_bi`]
//! for this second stream; the [`RoomScopedSessionRole::RESPONDER`] calls
//! [`hub_net::ScopedLink::accept_bi`] (and, in doing so, first clears the
//! inbound admission gate below). Both sides then run the identical loop:
//!
//! 1. **On start:** send [`RoomScopedFrameKind::Heads`] for every scope this
//!    side currently judges the peer may see ([`visible_scopes_for_peer`],
//!    G12), one frame per scope (paginated at
//!    [`hub_core::limits::ROOM_SCOPED_SESSION_HEADS_PER_PAGE`] heads).
//! 2. **On an incoming `Heads`:** look up each declared head directly
//!    against this device's durable per-scope store
//!    ([`hub_store::Store::room_scoped_durable_operation`]); anything not
//!    already known is requested with [`RoomScopedFrameKind::WantOps`]
//!    (paginated at [`hub_core::limits::ROOM_SCOPED_SESSION_WANT_OPERATIONS`]).
//! 3. **On an incoming `WantOps`:** resolve every requested id against the
//!    *same* visible-scope set this side would send heads for (never a
//!    scope the peer may not see), then answer with
//!    [`RoomScopedFrameKind::OpsPush`] batches -- the resolved operations,
//!    each `MESSAGE` operation's channel object, and (ADR 0055 owner
//!    decision 20) every channel epoch key grant the requesting peer's own
//!    devices may need for a channel it may see -- chunked to respect the
//!    frame's per-kind bounds. See "Channel epoch key grants" below for
//!    exactly how that last part is resolved.
//! 4. **On an incoming `OpsPush`:** feed the operations, objects and epoch
//!    key grants into [`super::ScopedRoomUseCases::admit_batch`] in one
//!    call. Operations still `Pending` on a named missing reference are
//!    chased with one more `WantOps` naming exactly those ids; see
//!    "Unknown-reference rounds" below for the bound on this.
//! 5. **Anti-entropy:** every [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] (a
//!    [`tokio::time::interval`], so a paused-clock test can drive it), redo
//!    step 1 unconditionally.
//! 6. **Live push:** every room this device authors into or admits into
//!    publishes the newly admitted operations on a per-room broadcast
//!    (`registry::ScopedRoomRuntime::publish_live`, subscribed here via
//!    `subscribe_live`). On receipt, this side filters the batch down to
//!    operations in a currently visible scope and answers with `OpsPush`
//!    exactly as step 3 does -- so a live message reaches a connected peer
//!    without waiting for step 5 -- **except for one session: the batch's
//!    own [`registry::ScopedLiveAdmission::origin`], if any.** ADR 0055
//!    plan slice S26: a batch admitted from a peer's own inbound push
//!    (step 4) or the join exchange's acceptance admission is published
//!    with that peer's account as its origin, and the session talking to
//!    that exact peer skips it -- it is the peer's own data coming straight
//!    back to it, which it already has and gains nothing from seeing
//!    again. Every *other* connected session for this room still relays it
//!    normally: forwarding a peer's operations on to third peers is the
//!    whole point of live push, and only echoing them back to their own
//!    source is waste. See [`send_live_admission`]'s own doc for where
//!    this check sits and [`registry::ScopedLiveAdmission::origin`]'s own
//!    doc for why a peer account identifies the right session to skip. A
//!    lagging subscriber ([`tokio::sync::broadcast::error::RecvError::Lagged`])
//!    is not an error here: it simply redoes step 1, the same as an
//!    anti-entropy tick, since a full heads exchange recovers from any
//!    amount of missed live traffic. ADR 0055 plan slice S16: this step
//!    also re-derives this side's own local judgment of the peer's visible
//!    scope set ([`visible_scopes_for_peer`]) on every batch and compares
//!    it with what the last such round already covered
//!    ([`note_visible_scopes_grew`]). A batch that grows it -- most
//!    commonly a `CHANNEL_ACCESS_GRANTED` newly admitted for the peer, or
//!    for a fellow member of a channel the peer can already see -- also
//!    redoes step 1 immediately, the same as a lagging subscriber, and
//!    resets the anti-entropy interval, so a peer just given access to a
//!    channel reads its existing history at once instead of waiting up to
//!    one interval. See [`send_live_admission`]'s own doc for exactly how
//!    that comparison stays cheap and bounded.
//!
//! ## Writer task: the loop never stops reading while it writes
//!
//! ADR 0055 plan slice S26 fixed a bidirectional flow-control deadlock (see
//! that slice's own paragraph in
//! `docs/mvp-implementation-plans/10-scoped-vertical-slice.md`) whose other
//! half was structural, not just the echo above: every step's own write used
//! to run inline, right inside this loop's `select!` arm, so a peer slow to
//! read could make one of *this* side's writes block for the whole of
//! [`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`] -- and for exactly that long, this
//! side's own [`spawn_frame_reader`] (whose one-slot channel only ever
//! buffers a single frame ahead) had nobody draining it, so it stopped
//! reading too. Once *both* sides hit that at once -- which the echo above
//! made far more likely, since it doubles traffic in the opposite direction
//! at the moment a burst arrives -- neither side could ever get back to
//! reading, and both writes stayed stuck until their own timeouts fired.
//!
//! The fix establishes one invariant: **this loop never stops draining
//! `frame_rx`, no matter how long any one write is taking.** [`spawn_frame_writer`]
//! owns the send stream for the rest of the session, as a dedicated task fed
//! by [`WriterQueue`]; every place this module used to call `write_frame`
//! directly now calls one of `WriterQueue`'s enqueue methods instead, which
//! only ever encodes a frame and hands it to an unbounded channel -- neither
//! ever awaits the network, so the loop's own `select!` is always free to
//! come straight back around to `frame_rx.recv()`. The two enqueue methods
//! differ in what happens when the writer task is genuinely behind:
//!
//! - A live push (step 6) is an optimisation, not the correctness path --
//!   heads plus `WantOps` (steps 1-3) already is. `WriterQueue::enqueue_live`
//!   therefore *drops* a live push outright, without ever blocking or
//!   growing `WriterQueue`'s own outstanding-byte total past
//!   [`SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES`], and [`send_live_admission`]
//!   answers a drop by sending an immediate heads round instead -- the same
//!   round the peer's own next anti-entropy tick would eventually trigger
//!   anyway, just not deferred. The peer then pulls whatever it turns out to
//!   be missing through the ordinary `WantOps` chase.
//! - A `WantOps` *response* (step 3) is not droppable the same way: it is
//!   direct evidence of this side's own progress against the peer's
//!   `ChaseBudget` (see "Unknown-reference rounds" below), so silently
//!   dropping one would look to the peer exactly like a round that made no
//!   progress at all, eating into a budget that exists to catch a genuinely
//!   stuck peer, not a slow one. `WriterQueue::enqueue_required` -- used for
//!   every `WantOps` response, every `Heads` round, and every `WantOps`
//!   *request* this side issues -- therefore never drops anything, but is
//!   still bounded: past the much larger [`SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES`],
//!   it refuses instead of enqueueing, and every caller maps that refusal to
//!   [`ScopedSyncError::QueueLimitExceeded`] (closed `LIMIT`) rather than
//!   growing this session's memory without bound or blocking to wait for
//!   room. A close frame ([`WriterQueue::enqueue_close`]) bypasses both
//!   budgets outright: it is this session's own last frame, fixed and small,
//!   and every shutdown path below needs it to actually reach the peer.
//!
//! [`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`] keeps exactly its old meaning: the
//! writer task itself still bounds every single write by it, so a peer that
//! cannot make progress on a write *at all* for that long is still a dead
//! peer, and [`spawn_frame_writer`] still ends the session over it (reported
//! back to this loop's own `select!`, which races the writer task's failure
//! precisely so a truly dead peer is still caught promptly, never left to
//! rot). What changed is only that a *slow* write no longer stalls this
//! side's own reading; writes still cannot hang forever.
//!
//! ## Unknown-reference rounds (bounded, G14-adjacent hardening)
//!
//! Every "chase" `WantOps` sent in step 4 above (a missing reference
//! discovered while admitting an `OpsPush` -- the initial, ordinary
//! `WantOps` a `Heads` frame provokes in step 2 does not count) advances
//! two counters: consecutive rounds with no progress, reset to zero the
//! moment a round admits at least one operation and bounded by
//! [`SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS`]; and a total that never
//! resets, bounded by the much larger
//! [`SCOPED_SYNC_MAX_TOTAL_CHASE_ROUNDS`]. Either bound exceeded ends the
//! session with [`ScopedSyncError::UnknownReferenceRoundsExceeded`] (closed
//! `PROTOCOL`). The split matters: a cold peer's very first sync
//! legitimately walks a whole causal chain (Space genesis, invite,
//! acceptance, channel creation, every channel-access grant, a writer
//! lane's own `OPENED`, and only then its messages) a handful of same-scope
//! ancestors at a time (see [`serve_want_ops`]'s own ancestor expansion),
//! which is many rounds but always *progressing*; the no-progress bound
//! catches a peer that is genuinely stuck, and the total bound is the
//! backstop against a peer that oscillates between admitting something
//! trivial and still missing something else, which would otherwise keep
//! resetting the no-progress counter forever.
//!
//! ## Inbound admission control (G14, owner decision 12)
//!
//! [`accept_inbound_sync_stream`] is the *only* place this module acquires
//! anything from a budget: the responder side, right after accepting the
//! second bidirectional stream, tries
//! [`crate::sync::RoomRecoveryBudget::try_acquire_inbound`] on this room's
//! own independent budget instance
//! (`registry::ScopedRoomRuntime::recovery_budget` -- reused, not
//! reinvented, exactly as directed). A refusal writes
//! `Close { BUSY, retry_after_ms: Some(SCOPED_SYNC_BUSY_RETRY_AFTER_MS) }`
//! (bounded `250..=5_000` by the carrier itself) and ends the session
//! before anything else runs; a grant is held for the session's entire
//! lifetime and released on drop when it ends, for any reason. The
//! initiator side acquires nothing: only inbound (serving) sessions are
//! rate-limited here, matching the budget's own inbound/outbound split.
//!
//! ## Session shutdown
//!
//! [`ScopedSyncHandle::stop`] cancels a [`tokio_util::sync::CancellationToken`]
//! the loop selects on; the loop answers by enqueueing a clean
//! `Close { DONE, .. }` (see "Writer task" above) and returns `Ok(())`. The
//! loop also independently races [`hub_net::ScopedLink::closed`] and ends
//! the session with [`ScopedSyncError::LinkClosed`] the moment the link
//! itself reports closed (covering a transport that tears the whole
//! connection down on close/partition without necessarily failing this
//! session's own stream read/write first -- exactly
//! `hub_net::MemoryNetwork::partition`'s own documented behavior), and races
//! the writer task's own failure the same way (see "Writer task" above).
//! Any other termination --a protocol violation, the unknown-reference
//! bound, the writer queue's own hard ceiling, or the peer's own
//! `Close`-- maps through `close_code_for` to the closest typed close code,
//! enqueued the same best-effort way (a failure to actually get it onto the
//! wire is not itself reported) before the loop's error propagates to the
//! spawned task's own result, which `stop` (or simply awaiting the task)
//! surfaces. [`run_scoped_sync_loop`] does not return until the writer task
//! itself has drained and finished (bounded by
//! [`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`]), so by the time a caller observes
//! this session as stopped, any close frame it enqueued has already had its
//! chance to actually reach the peer. Every network await in this module
//! carries an explicit timeout, and the loop's own per-iteration `select!`
//! (whose `live_rx.recv()`/`frame_rx.recv()` branches are otherwise
//! unbounded on their own, since they wait on real work rather than a
//! timer) is additionally wrapped end-to-end in
//! [`SCOPED_SYNC_LOOP_STEP_TIMEOUT`], so a step that fails to resolve for
//! any reason ends the session with a typed error at that exact step
//! rather than hanging.
//!
//! Frame kinds this slice does not serve at all (`SupportFetchRequest`/
//! `SupportFetchResponse` -- bounded recovery is S12; `ObjectFetch`/
//! `Objects` -- this slice only ever pushes objects inline alongside their
//! owning operation, never on a separate fetch; `JoinRequest`/
//! `JoinAccepted` -- the invitee join exchange is S11b2; `AuthorityPage` --
//! only exchanged during the S11a handshake) are a decided, typed
//! `Protocol` violation if received here, closed `PROTOCOL`. This is never
//! reachable for `JoinRequest`/`JoinAccepted` in ordinary operation: S11b2
//! (`super::join`) fully reads (a first-time joiner's own two frames plus
//! the issuer's echoed acceptance) or writes (the issuer's admitted-echo
//! acknowledgement) every one of its own frames -- on both the issuer and
//! the invitee side -- and only calls [`spawn_from_established_stream`]
//! *after* that exchange has completely finished, so this loop's own frame
//! reader ([`spawn_frame_reader`]) never starts against the shared stream
//! until every S11b2 frame is already drained or delivered. A
//! `JoinRequest`/`JoinAccepted` reaching this match arm is therefore always
//! a genuine violation (for example, a peer whose local visibility
//! disagrees with this side's about whether a join was still needed),
//! never a leftover from this session's own join phase.
//!
//! ## Channel epoch key grants (ADR 0055 owner decision 20)
//!
//! [`hub_core::room_scoped_session::RoomScopedFrameKind::OpsPush`]'s
//! `epoch_key_grants` field carries detached
//! [`hub_core::channel_epoch_key_grant::ChannelEpochKeyGrant`]s -- the
//! retired per-message carrier this field replaced outright (there is one
//! unreleased wire version and no compatibility to keep). Both `serve_want_ops`
//! and `send_live_admission` (steps 3 and 6 above) call
//! [`epoch_key_grants_for_peer`] to attach every one of the requesting
//! peer's own devices' *current* epoch key grants for a channel it may see,
//! restricted to exactly the channels [`visible_scopes_for_peer`] already
//! names -- so a peer is never served a grant for a channel, or a
//! superseded epoch, it may not see. On the receiving side,
//! [`process_inbound_ops_push`] hands the frame's own `epoch_key_grants`
//! straight to [`super::ScopedRoomUseCases::admit_batch_from_peer`], which
//! verifies and durably stores each one exactly as
//! [`super::ScopedRoomUseCases::admit_batch`] already does for one supplied
//! directly (`import_operations`). Nothing in this loop opens a grant with a
//! live device key: that stays a read-time concern
//! (`super::ScopedRoomUseCases::resolve_channel_epoch_key`, via
//! `send_text`/`messages`), which lazily opens and process-locally caches a
//! device's own grant the first time it is actually needed -- exactly once
//! it is durably admitted here, "later messages decrypt" already holds
//! without this loop itself ever touching key material.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    bounded::{BoundedBytes, LimitError},
    channel_epoch_key_grant::ChannelEpochKeyGrant,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, IrohEndpointId, RoomId, RoomOperationId, RoomScopeId},
    limits::{
        ROOM_SCOPED_SESSION_HEADS_PER_PAGE, ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH,
        ROOM_SCOPED_SESSION_OPS_PUSH_BYTES, ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS,
        ROOM_SCOPED_SESSION_WANT_OPERATIONS,
    },
    message::MessageType,
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        RoomScopedCloseCode, RoomScopedEpochKeyGrantBatch, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedHeadsList, RoomScopedObjectBatch, RoomScopedObjectPush, RoomScopedOpsList,
        RoomScopedSessionRole, RoomScopedWantOpsList,
    },
    wire::{RoomScopedAttachmentPermitNonce, WireVersion},
};
use hub_net::{
    GenericFrameIoError, ScopedLink, ScopedLinkClosed, ScopedLinkError, ScopedRecvStream,
    ScopedSendStream,
};
use hub_store::{RoomScopedAdmissionObject, Store};
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

use super::{EstablishedScopedSession, ScopedRoomError, admission, authoring, registry};

/// Re-exchange heads with a connected peer this often, unconditionally,
/// independent of any live push (plan slice S11 row's own stated interval).
/// A [`tokio::time::interval`] rather than a plain `sleep` loop so a
/// paused-clock test can advance exactly one period at a time.
pub const SCOPED_SYNC_ANTI_ENTROPY_INTERVAL: Duration = Duration::from_secs(30);
/// Hard ceiling on *consecutive* "chase" `WantOps` rounds that admit
/// nothing new (see the module doc's "Unknown-reference rounds"). Reset to
/// zero the moment any round admits at least one operation: a cold peer
/// legitimately needs many rounds (genesis, invite, acceptance, channel
/// creation, access grants, the writer lane's own `OPENED`, and only then
/// a message), as long as each one makes progress. Exceeding it ends the
/// session with [`ScopedSyncError::UnknownReferenceRoundsExceeded`] rather
/// than chasing a genuinely stuck peer forever.
pub const SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS: u32 = 8;
/// Hard ceiling on the *total* number of chase rounds one session will
/// ever run, win or lose, and never reset. Generous relative to
/// [`SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS`] so it never bounds a
/// genuinely converging cold peer, but it stops a peer that oscillates
/// between "admits something trivial" and "still missing something else"
/// -- which would otherwise keep resetting the no-progress counter above
/// forever -- from spinning indefinitely.
pub const SCOPED_SYNC_MAX_TOTAL_CHASE_ROUNDS: u32 = 256;
/// `retry_after_ms` this module issues on a `BUSY` close (gap G14 / owner
/// decision 12), bounded well inside the carrier's own
/// `250..=5_000` range.
pub const SCOPED_SYNC_BUSY_RETRY_AFTER_MS: u32 = 1_000;
/// Bound on reading the next post-handshake frame. Generous, since the
/// anti-entropy interval and any live push both race the same read inside
/// one `select!`, so this is a dead-peer backstop rather than the loop's
/// normal cadence.
const SCOPED_SYNC_FRAME_READ_TIMEOUT: Duration = Duration::from_secs(300);
/// Bound on writing any one post-handshake frame.
const SCOPED_SYNC_FRAME_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound on opening or accepting this module's own second bidirectional
/// stream over an already-established link.
const SCOPED_SYNC_STREAM_ESTABLISH_TIMEOUT: Duration = Duration::from_secs(15);
/// Bound on [`ScopedSyncHandle::stop`] waiting for the loop to notice
/// cancellation, enqueue its clean close and return.
const SCOPED_SYNC_STOP_TIMEOUT: Duration = Duration::from_secs(10);
/// Defensive backstop on one `run_scoped_sync_loop` iteration (see that
/// function's own doc). Comfortably above [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`]
/// (which, together with [`SCOPED_SYNC_FRAME_READ_TIMEOUT`], already bounds
/// every branch on its own) so it never fires in ordinary operation; it
/// exists purely so an unanticipated stall ends the session with a typed
/// `Protocol` error at a specific step instead of hanging silently.
const SCOPED_SYNC_LOOP_STEP_TIMEOUT: Duration = Duration::from_secs(90);
/// Per-device scan cap passed to
/// [`hub_store::Store::room_scoped_channel_epoch_grants_for_target`] in
/// [`epoch_key_grants_for_peer`]. Generous relative to the wire frame's own
/// [`hub_core::channel_epoch_key_grant::CHANNEL_EPOCH_KEY_GRANT_PAGE_ITEMS`]
/// (32) bound -- this slice's own scenarios never approach it -- so the
/// later filter down to a peer's currently visible channels' *current*
/// epochs is very unlikely to have anything relevant scanned away.
const SCOPED_SYNC_EPOCH_GRANT_SCAN_LIMIT: usize = 256;
/// ADR 0055 plan slice S26: soft ceiling on live-push bytes
/// ([`WriterQueue::enqueue_live`]) buffered for [`spawn_frame_writer`]'s
/// task at once -- see the module doc's "Writer task" for the policy this
/// enforces. Sized to one [`ROOM_SCOPED_SESSION_OPS_PUSH_BYTES`] (the
/// dominant frame kind's own worst-case ceiling, comfortably larger than
/// any live push this slice's own scenarios produce): once this much is
/// already queued, the peer is behind enough that one more live push
/// buys nothing an immediate heads round would not already recover in one
/// pass, so live push simply steps aside rather than queuing further.
const SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES: usize = ROOM_SCOPED_SESSION_OPS_PUSH_BYTES;
/// ADR 0055 plan slice S26: hard ceiling on *every* byte
/// [`spawn_frame_writer`]'s task has been handed but not yet written,
/// live push and must-deliver traffic combined
/// ([`WriterQueue::enqueue_required`]) -- see the module doc's "Writer
/// task". Nothing here is ever silently dropped the way a live push is:
/// exceeding this ends the session with
/// [`ScopedSyncError::QueueLimitExceeded`] instead. Four times
/// [`SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES`] -- generous enough that
/// ordinary must-deliver traffic (a handful of `Heads`/`WantOps` rounds)
/// never approaches it even while a live-push backlog already sits at
/// that soft budget, while still bounded: a peer that keeps driving this
/// session's own must-deliver traffic past it is asking this session to
/// buffer more than four maximal pushes' worth of bytes it cannot get rid
/// of, which is this session's problem to refuse, not to keep absorbing.
const SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES: usize = SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES * 4;

#[derive(Debug, thiserror::Error)]
pub enum ScopedSyncError {
    #[error(transparent)]
    App(#[from] ScopedRoomError),
    #[error(transparent)]
    Link(#[from] ScopedLinkError),
    #[error(transparent)]
    Frame(#[from] GenericFrameIoError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// The peer closed the session with a typed `RoomScopedFrame::Close`
    /// other than a clean `DONE`.
    #[error("scoped sync session peer closed with code {code} (retry_after_ms {retry_after_ms:?})")]
    ClosedByPeer {
        code: u16,
        retry_after_ms: Option<u32>,
    },
    /// This room's inbound recovery budget had no free permit (G14).
    #[error("scoped sync session refused: this room's inbound recovery budget is busy")]
    Busy { retry_after_ms: u32 },
    /// A structural protocol violation: an unexpected/unsupported frame
    /// kind, or a bound this module itself enforces overflowing.
    #[error("scoped sync session protocol violation: {0}")]
    Protocol(&'static str),
    /// The unknown-reference chase bound was exceeded; see the module doc.
    #[error("scoped sync session exceeded its bound on unknown-reference chase rounds")]
    UnknownReferenceRoundsExceeded,
    /// ADR 0055 plan slice S26: [`WriterQueue::enqueue_required`] refused a
    /// must-deliver frame because
    /// [`SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES`] was already reached -- see
    /// the module doc's "Writer task". Closed `LIMIT`.
    #[error(
        "scoped sync session's writer queue exceeded its hard byte ceiling on must-deliver traffic"
    )]
    QueueLimitExceeded,
    /// The underlying [`hub_net::ScopedLink`] itself reported closed (a real
    /// transport drop, or -- in `MemoryNetwork` tests --
    /// [`hub_net::MemoryNetwork::partition`]). Watched independently of any
    /// stream-level read/write error, since this in-memory transport double
    /// only tears down *new* stream establishment on a link close/partition,
    /// never a stream already handed out; production Iroh links do tear
    /// existing streams down, but watching the link directly costs nothing
    /// there and is exactly what lets a paused-clock test simulate a harder
    /// failure than "the next read timed out".
    #[error("scoped sync session's underlying link closed: {0:?}")]
    LinkClosed(ScopedLinkClosed),
    /// The spawned session task panicked instead of returning.
    #[error("scoped sync session task panicked")]
    TaskPanicked,
    /// [`ScopedSyncHandle::stop`] did not observe the task finish within
    /// [`SCOPED_SYNC_STOP_TIMEOUT`] of asking it to.
    #[error("scoped sync session did not stop within its bound after being asked to")]
    StopTimedOut,
}

/// A running sync session's handle (see the module doc's "Session
/// shutdown"). Dropping this without calling [`Self::stop`] leaves the
/// session running detached; callers that need a clean shutdown call
/// `stop`.
#[derive(Debug)]
pub struct ScopedSyncHandle {
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<Result<(), ScopedSyncError>>,
}

impl ScopedSyncHandle {
    /// Signals the loop to stop, waits (bounded by [`SCOPED_SYNC_STOP_TIMEOUT`])
    /// for it to write its clean close and return, and surfaces the loop's
    /// own result. A session that had already ended (for any reason) before
    /// this call simply returns that same result.
    pub async fn stop(self) -> Result<(), ScopedSyncError> {
        self.cancel.cancel();
        match tokio::time::timeout(SCOPED_SYNC_STOP_TIMEOUT, self.task).await {
            Ok(Ok(result)) => result,
            Ok(Err(_join_error)) => Err(ScopedSyncError::TaskPanicked),
            Err(_elapsed) => Err(ScopedSyncError::StopTimedOut),
        }
    }

    /// Whether the session has already ended, for any reason.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }
}

/// Spawns the sync loop for one already-established session (see the module
/// doc). `link` must be the same link `session`'s handshake ran over; this
/// opens (or accepts) a *second* bidirectional stream on it.
#[must_use]
pub fn spawn_scoped_sync(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
) -> ScopedSyncHandle {
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    let task =
        tokio::spawn(async move { establish_and_drive(app, link, session, task_cancel).await });
    ScopedSyncHandle { cancel, task }
}

async fn establish_and_drive(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
    cancel: CancellationToken,
) -> Result<(), ScopedSyncError> {
    let room_id = session.room_id;
    let peer_account_id = session.peer_account_id;
    let (send, recv, permit) = establish_sync_stream(&app, &link, &session).await?;
    drive_established_stream(
        &app,
        room_id,
        peer_account_id,
        send,
        recv,
        &link,
        &cancel,
        permit,
    )
    .await
}

/// Establishes this module's own second bidirectional stream over an
/// already-completed S11a handshake (see the module doc's "The protocol
/// loop"), clearing the inbound admission gate (G14) for a responder.
/// `pub(super)` so [`super::join`] (S11b2) can run its own join-exchange
/// frames over this exact stream before either side ever calls
/// [`run_scoped_sync_loop`]: the join exchange and the ordinary sync loop
/// share one stream, never a fresh one, so a joined invitee's session
/// really does continue "without reconnecting".
pub(super) async fn establish_sync_stream(
    app: &Arc<HubApp>,
    link: &Arc<dyn ScopedLink>,
    session: &EstablishedScopedSession,
) -> Result<
    (
        ScopedSendStream,
        ScopedRecvStream,
        Option<crate::sync::RoomRecoveryPermit>,
    ),
    ScopedSyncError,
> {
    if session.local_role == RoomScopedSessionRole::RESPONDER {
        let (send, recv, permit) = accept_inbound_sync_stream(app, link, session.room_id).await?;
        Ok((send, recv, Some(permit)))
    } else {
        let (send, recv) = timeout_link(link.open_bi()).await?;
        Ok((send, recv, None))
    }
}

/// Spawns the ordinary sync loop over a stream (and, for a responder, an
/// inbound budget permit) [`establish_sync_stream`] already established --
/// used directly by [`spawn_scoped_sync`] above and, after a successful
/// S11b2 join exchange over that same stream, by
/// [`super::join::establish_and_join_scoped_session`]. `pub(super)` for the
/// same reason as `establish_sync_stream`.
pub(super) fn spawn_from_established_stream(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    room_id: RoomId,
    peer_account_id: AccountId,
    send: ScopedSendStream,
    recv: ScopedRecvStream,
    permit: Option<crate::sync::RoomRecoveryPermit>,
) -> ScopedSyncHandle {
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    let task = tokio::spawn(async move {
        drive_established_stream(
            &app,
            room_id,
            peer_account_id,
            send,
            recv,
            &link,
            &task_cancel,
            permit,
        )
        .await
    });
    ScopedSyncHandle { cancel, task }
}

/// Runs the ordinary sync loop to completion over an already-established
/// stream ([`run_scoped_sync_loop`], which owns the whole writer-task
/// lifecycle -- spawn through a best-effort close frame for any error the
/// loop itself does not already report as a clean `DONE`, through the
/// writer's own final drain -- see that function's own doc). Holds
/// `_permit` alive for exactly this call's duration, releasing it (if any)
/// on return -- matching the lifetime the inbound budget permit was held
/// for before this helper existed (the whole session, established stream
/// through loop exit).
async fn drive_established_stream(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    send: ScopedSendStream,
    recv: ScopedRecvStream,
    link: &Arc<dyn ScopedLink>,
    cancel: &CancellationToken,
    _permit: Option<crate::sync::RoomRecoveryPermit>,
) -> Result<(), ScopedSyncError> {
    run_scoped_sync_loop(app, room_id, peer_account_id, send, recv, link, cancel).await
}

/// Accepts this module's own second bidirectional stream and clears this
/// room's inbound admission gate (G14). See the module doc's "Inbound
/// admission control". Exposed `pub(super)` so `sync_tests` can exercise the
/// busy path directly, without a full S11a handshake on each of the
/// concurrent sessions it needs.
pub(super) async fn accept_inbound_sync_stream(
    app: &Arc<HubApp>,
    link: &Arc<dyn ScopedLink>,
    room_id: RoomId,
) -> Result<
    (
        ScopedSendStream,
        ScopedRecvStream,
        crate::sync::RoomRecoveryPermit,
    ),
    ScopedSyncError,
> {
    let (mut send, recv) = timeout_link(link.accept_bi()).await?;
    match app
        .scoped_room_runtime
        .recovery_budget(room_id)
        .try_acquire_inbound()
    {
        Ok(permit) => Ok((send, recv, permit)),
        Err(_busy) => {
            let _ = write_close(
                &mut send,
                RoomScopedCloseCode::BUSY,
                Some(SCOPED_SYNC_BUSY_RETRY_AFTER_MS),
                SCOPED_SYNC_FRAME_WRITE_TIMEOUT,
            )
            .await;
            Err(ScopedSyncError::Busy {
                retry_after_ms: SCOPED_SYNC_BUSY_RETRY_AFTER_MS,
            })
        }
    }
}

async fn timeout_link<F, T>(future: F) -> Result<T, ScopedSyncError>
where
    F: std::future::Future<Output = Result<T, ScopedLinkError>>,
{
    match tokio::time::timeout(SCOPED_SYNC_STREAM_ESTABLISH_TIMEOUT, future).await {
        Ok(result) => Ok(result?),
        Err(_elapsed) => Err(ScopedSyncError::Protocol(
            "scoped sync stream establishment timed out",
        )),
    }
}

enum LoopControl {
    Continue,
    Stop,
}

/// Aborts the wrapped task on drop. Used so every exit path out of
/// [`run_scoped_sync_loop`] (an early `?`, the clean-close `return`, or any
/// other `return`) uniformly stops [`spawn_frame_reader`]'s task and drops
/// its exclusively owned [`ScopedRecvStream`], without repeating
/// `reader.abort()` at each one.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Spawns a dedicated task that owns `recv` exclusively for the rest of
/// this session and forwards each frame it reads through a one-slot
/// channel. `run_scoped_sync_loop` below races that channel -- never the
/// raw stream read itself -- against the anti-entropy interval and the live
/// broadcast inside one `select!`. That distinction matters:
/// `tokio::select!` drops every losing branch's future on each pass, and a
/// `read_next_frame` cancelled partway through would silently discard bytes
/// already consumed off the underlying stream, desyncing every frame after
/// it; a channel receive has no such partial-progress state to lose. The
/// one-slot channel means the reader always waits for this loop to drain
/// the previous frame before it starts reading the next, so nothing here
/// buffers unboundedly. The reader stops on its own once it hits a read
/// error (after forwarding it) or once nobody drains its channel anymore.
fn spawn_frame_reader(
    recv: ScopedRecvStream,
) -> (
    mpsc::Receiver<Result<RoomScopedFrame, ScopedSyncError>>,
    AbortOnDrop,
) {
    let (frame_tx, frame_rx) = mpsc::channel(1);
    let task = tokio::spawn(async move {
        let mut recv = recv;
        loop {
            let outcome = read_next_frame(&mut recv, SCOPED_SYNC_FRAME_READ_TIMEOUT).await;
            let stop = outcome.is_err();
            if frame_tx.send(outcome).await.is_err() || stop {
                return;
            }
        }
    });
    (frame_rx, AbortOnDrop(task))
}

/// One frame queued for [`spawn_frame_writer`]'s dedicated task, paired
/// with the exact encoded length [`WriterQueue`]'s enqueue methods already
/// charged against its shared `outstanding_bytes` counter -- charged back
/// off by that same exact number once the writer task has written it (or
/// given up trying), so the counter never drifts. A close frame's own
/// `encoded_len` is always `0`: [`WriterQueue::enqueue_close`] bypasses
/// both budgets outright, so it never charges anything in the first place.
struct QueuedFrame {
    frame: RoomScopedFrame,
    encoded_len: usize,
}

/// Feeds [`spawn_frame_writer`]'s dedicated task and tracks exactly how
/// many bytes are enqueued but not yet written (ADR 0055 plan slice S26) --
/// see the module doc's "Writer task: the loop never stops reading while it
/// writes" for why this exists and how its two enqueue methods differ.
/// [`run_scoped_sync_loop`] owns the one instance for a session's whole
/// lifetime, lending it out by reference to
/// [`run_scoped_sync_loop_body`] and everything that call tree enqueues
/// through, so its own post-loop close-frame step can still reach it
/// after that call returns.
struct WriterQueue {
    frames: mpsc::UnboundedSender<QueuedFrame>,
    outstanding_bytes: Arc<AtomicUsize>,
}

impl WriterQueue {
    fn encode(frame: RoomScopedFrame) -> Result<QueuedFrame, ScopedSyncError> {
        let encoded_len = encode_canonical_body(&frame)?.len();
        Ok(QueuedFrame { frame, encoded_len })
    }

    /// Reserves `len` more outstanding bytes against `budget`, atomically
    /// -- a compare-and-swap loop over the shared counter, not merely a
    /// load-then-add: [`spawn_frame_writer`]'s own concurrent `fetch_sub`
    /// as it drains the queue must never race this into an incorrect
    /// admission. `true` and the reservation is made; `false` and nothing
    /// changed. `.then(...)`, not `.then_some(...)`: the latter evaluates
    /// its argument unconditionally, and `current + len` (unlike the
    /// `saturating_add` used for the comparison itself) must never run when
    /// the budget check already failed.
    fn reserve(&self, len: usize, budget: usize) -> bool {
        self.outstanding_bytes
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current.saturating_add(len) <= budget).then(|| current + len)
            })
            .is_ok()
    }

    /// Enqueues a droppable live push (module doc "Writer task"): silently
    /// dropped, never blocking and never growing past
    /// [`SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES`], if the peer is already
    /// behind enough that adding it would cross that budget. Returns
    /// whether it was actually enqueued, so [`send_live_admission`] knows
    /// to fall back to an immediate heads round for whatever a drop leaves
    /// the peer missing.
    fn enqueue_live(&self, frame: RoomScopedFrame) -> Result<bool, ScopedSyncError> {
        let queued = Self::encode(frame)?;
        if !self.reserve(queued.encoded_len, SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES) {
            return Ok(false);
        }
        // The writer task is the only other holder of this channel's
        // receiver; a `send` failure here means it has already ended (its
        // own failure, if any, already on its way to `run_scoped_sync_loop`
        // over `failure_tx`), so there is nothing new for this call to
        // report -- the loop's own `select!` finds out independently.
        let _ = self.frames.send(queued);
        Ok(true)
    }

    /// Enqueues must-deliver traffic (module doc "Writer task"): a `Heads`
    /// round, a `WantOps` request this side is issuing, or -- most
    /// importantly -- a `WantOps` *response*, never simply dropped the way
    /// [`Self::enqueue_live`] drops a live push (the peer's own
    /// `ChaseBudget` would count a dropped response as a no-progress
    /// round). Bounded instead by [`SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES`]:
    /// [`ScopedSyncError::QueueLimitExceeded`] past it, never unbounded
    /// growth and never a block.
    fn enqueue_required(&self, frame: RoomScopedFrame) -> Result<(), ScopedSyncError> {
        let queued = Self::encode(frame)?;
        if !self.reserve(queued.encoded_len, SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES) {
            return Err(ScopedSyncError::QueueLimitExceeded);
        }
        let _ = self.frames.send(queued);
        Ok(())
    }

    /// Enqueues a close frame, this session's own last, bypassing every
    /// budget above (module doc "Writer task"): fixed, small, and every
    /// shutdown path needs it to actually reach the writer task regardless
    /// of how full the queue already is. Best-effort, like every close
    /// write this module has ever made: a failure here only means the
    /// writer task has already ended on its own, nothing new to report.
    fn enqueue_close(&self, code: RoomScopedCloseCode, retry_after_ms: Option<u32>) {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::Close {
                code,
                retry_after_ms,
            },
        };
        let _ = self.frames.send(QueuedFrame {
            frame,
            encoded_len: 0,
        });
    }
}

/// Spawns the dedicated task that owns `send` for the rest of this session
/// (ADR 0055 plan slice S26) -- see the module doc's "Writer task: the loop
/// never stops reading while it writes". Every frame [`run_scoped_sync_loop_body`]
/// wants to send goes through a [`WriterQueue`] instead of a direct
/// `write_frame` call: enqueueing never awaits the network, so the loop's
/// own `select!` always gets straight back to `frame_rx.recv()`, whatever
/// this task is doing. This task itself writes each queued frame in order,
/// still bounded by [`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`] per write -- a write
/// that cannot make progress at all for that long is still a dead peer and
/// still ends the session; the fix is that a *slow* write no longer blocks
/// the reader, never that a write may now hang forever. On its own first
/// write failure, this task reports it on `failure_tx` (read back by
/// [`run_scoped_sync_loop_body`]'s own `select!`, which races it exactly
/// like [`hub_net::ScopedLink::closed`]) and stops; on a clean shutdown --
/// the session's one [`WriterQueue`] dropped and the channel drained -- it
/// simply returns, reporting nothing, since that only ever happens *after*
/// [`run_scoped_sync_loop`] has already decided to stop on its own.
fn spawn_frame_writer(
    mut send: ScopedSendStream,
    mut queue_rx: mpsc::UnboundedReceiver<QueuedFrame>,
    outstanding_bytes: Arc<AtomicUsize>,
    failure_tx: mpsc::UnboundedSender<ScopedSyncError>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(queued) = queue_rx.recv().await {
            let result =
                write_frame(&mut send, &queued.frame, SCOPED_SYNC_FRAME_WRITE_TIMEOUT).await;
            outstanding_bytes.fetch_sub(queued.encoded_len, Ordering::AcqRel);
            if let Err(error) = result {
                let _ = failure_tx.send(error);
                return;
            }
        }
    })
}

/// One `run_scoped_sync_loop_body` iteration's outcome, produced *inside*
/// the [`SCOPED_SYNC_LOOP_STEP_TIMEOUT`]-bounded `select!` and matched on
/// *outside* it, so every `return`/error path below runs unconditionally
/// rather than racing the timeout a second time.
enum LoopStep {
    Cancelled,
    LinkClosed(ScopedLinkClosed),
    WriterFailed(ScopedSyncError),
    Tick,
    Live(Result<registry::ScopedLiveAdmission, broadcast::error::RecvError>),
    Frame(Option<Result<RoomScopedFrame, ScopedSyncError>>),
}

/// Runs the ordinary sync loop to completion over an already-established
/// stream (ADR 0055 plan slice S26): spawns the dedicated writer task
/// ([`spawn_frame_writer`]), which owns `send` for the rest of this call,
/// drives [`run_scoped_sync_loop_body`] over a [`WriterQueue`] instead of
/// `send` directly, then -- whatever that returns -- enqueues a
/// best-effort close frame for any error it does not already report as a
/// clean `DONE` (`close_code_for`), drops that [`WriterQueue`] so the
/// writer task notices there is no more work coming, and waits
/// (bounded by [`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`]) for it to actually
/// drain and finish before returning -- so by the time this call returns,
/// any close frame it enqueued has already had its chance to reach the
/// peer.
async fn run_scoped_sync_loop(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    send: ScopedSendStream,
    recv: ScopedRecvStream,
    link: &Arc<dyn ScopedLink>,
    cancel: &CancellationToken,
) -> Result<(), ScopedSyncError> {
    let (frame_tx, frame_rx) = mpsc::unbounded_channel();
    let (failure_tx, failure_rx) = mpsc::unbounded_channel();
    let outstanding_bytes = Arc::new(AtomicUsize::new(0));
    let writer_task =
        spawn_frame_writer(send, frame_rx, Arc::clone(&outstanding_bytes), failure_tx);
    let queue = WriterQueue {
        frames: frame_tx,
        outstanding_bytes,
    };

    let result = run_scoped_sync_loop_body(
        app,
        room_id,
        peer_account_id,
        &queue,
        recv,
        link,
        cancel,
        failure_rx,
    )
    .await;

    if let Err(ref error) = result {
        if let Some((code, retry_after_ms)) = close_code_for(error) {
            queue.enqueue_close(code, retry_after_ms);
        }
    }
    // `run_scoped_sync_loop_body` and everything it called only ever
    // borrowed `queue`, never cloned it (there is nothing to clone: this
    // is its one and only owner), so dropping it here is what lets
    // `spawn_frame_writer`'s own `queue_rx.recv()` finally return `None`
    // once it has drained the close frame just enqueued, if any.
    drop(queue);
    let _ = tokio::time::timeout(SCOPED_SYNC_FRAME_WRITE_TIMEOUT, writer_task).await;
    result
}

async fn run_scoped_sync_loop_body(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    recv: ScopedRecvStream,
    link: &Arc<dyn ScopedLink>,
    cancel: &CancellationToken,
    mut failure_rx: mpsc::UnboundedReceiver<ScopedSyncError>,
) -> Result<(), ScopedSyncError> {
    // ADR 0055 plan slice S23c1: this session's own authenticated peer
    // endpoint, resolved once (the link's own identity never changes for
    // this session's lifetime) and threaded into `handle_inbound_frame` for
    // its `AttachmentPermitRequest` arm -- the endpoint a granted permit is
    // bound to (`hub_net::ScopedAttachmentPermitAuthority::requester_endpoint_id`),
    // the natural choice since it is exactly what this session's handshake
    // already authenticated the peer as (`session.rs`'s own module doc).
    let peer_endpoint_id = link.remote().endpoint_id();

    // ADR 0055 plan slice S16: this session's own most-recently-revealed
    // scope set, advanced every time `send_all_heads` runs (including the
    // unconditional call immediately below) and consulted by
    // `send_live_admission` on every live-admitted batch to decide whether
    // this side just became able to reveal more than it already has -- see
    // that function's own doc. Starts empty rather than pre-seeded from a
    // separate lookup: the very first `send_all_heads` call below both
    // sends this session's first round *and* seeds this set from it, in one
    // pass, so nothing here duplicates that lookup.
    let mut known_visible_scopes: BTreeSet<RoomScopeId> = BTreeSet::new();

    // Sent unconditionally, as the very first thing this loop does, before
    // any timer or interval exists to gate it on. The previous design
    // consumed `Interval`'s own documented "first tick fires immediately"
    // behaviour to trigger this send; that made the loop's very first
    // network action depend on Tokio's timer machinery behaving exactly as
    // expected inside a freshly spawned task under a paused clock, which is
    // an unproven assumption to build the loop's own liveness on. This
    // codebase's own established convention for "run one action immediately,
    // then periodically" is an explicit flag/action checked before any
    // interval is even created (see `joined_space_lifecycle_runtime`'s
    // `reconcile_needed`), never a consumed first tick; this follows that
    // convention instead.
    send_all_heads(
        app,
        room_id,
        peer_account_id,
        queue,
        &mut known_visible_scopes,
    )
    .await?;

    let mut live_rx = app.scoped_room_runtime.subscribe_live(room_id);
    // The *next* anti-entropy round is one full interval from now: the first
    // round already ran, unconditionally, immediately above. `interval_at`
    // (rather than `interval`) makes this deliberate -- this interval's own
    // first tick is never meant to fire immediately, sidestepping the
    // ambiguity above entirely instead of merely working around it.
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
        SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
    );
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let (mut frame_rx, _reader) = spawn_frame_reader(recv);
    let mut chase_budget = ChaseBudget::default();
    loop {
        // Every branch below is already bounded on its own (a timer, or
        // real non-timer work raced against one); this outer timeout is a
        // defensive backstop so a step that unexpectedly never resolves --
        // for any reason, including one this module's author did not
        // anticipate -- surfaces as a typed `Protocol` error here, at this
        // exact step, instead of hanging the session silently.
        let step = tokio::time::timeout(SCOPED_SYNC_LOOP_STEP_TIMEOUT, async {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => LoopStep::Cancelled,
                closed = link.closed() => LoopStep::LinkClosed(closed),
                // ADR 0055 plan slice S26: a truly dead peer (one this
                // session's own writer task cannot make progress writing to
                // at all, for `SCOPED_SYNC_FRAME_WRITE_TIMEOUT`) must still
                // end this session -- see the module doc's "Writer task".
                // `recv()` on an already-closed channel (the writer ended
                // cleanly, which only happens after this loop has already
                // returned) never actually races this arm in practice; the
                // fallback error only guards a writer task that panicked
                // instead of reporting through `failure_tx`.
                failure = failure_rx.recv() => LoopStep::WriterFailed(failure.unwrap_or(
                    ScopedSyncError::Protocol("writer task ended without reporting an error"),
                )),
                _ = interval.tick() => LoopStep::Tick,
                live = live_rx.recv() => LoopStep::Live(live),
                next = frame_rx.recv() => LoopStep::Frame(next),
            }
        })
        .await
        .map_err(|_elapsed| ScopedSyncError::Protocol("scoped sync loop step timed out"))?;

        match step {
            LoopStep::Cancelled => {
                queue.enqueue_close(RoomScopedCloseCode::DONE, None);
                return Ok(());
            }
            LoopStep::LinkClosed(closed) => return Err(ScopedSyncError::LinkClosed(closed)),
            LoopStep::WriterFailed(error) => return Err(error),
            LoopStep::Tick => {
                send_all_heads(
                    app,
                    room_id,
                    peer_account_id,
                    queue,
                    &mut known_visible_scopes,
                )
                .await?;
            }
            LoopStep::Live(live) => match live {
                Ok(admission) => {
                    send_live_admission(
                        app,
                        room_id,
                        peer_account_id,
                        queue,
                        admission,
                        &mut known_visible_scopes,
                        &mut interval,
                    )
                    .await?;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    send_all_heads(
                        app,
                        room_id,
                        peer_account_id,
                        queue,
                        &mut known_visible_scopes,
                    )
                    .await?;
                }
                Err(broadcast::error::RecvError::Closed) => {}
            },
            LoopStep::Frame(next) => {
                let frame = next.ok_or(ScopedSyncError::Protocol(
                    "scoped sync frame reader ended without a final error",
                ))??;
                let outcome = handle_inbound_frame(
                    app,
                    room_id,
                    peer_account_id,
                    peer_endpoint_id,
                    queue,
                    frame,
                    &mut chase_budget,
                )
                .await?;
                match outcome {
                    LoopControl::Continue => {}
                    LoopControl::Stop => return Ok(()),
                }
            }
        }
    }
}

async fn handle_inbound_frame(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer_endpoint_id: IrohEndpointId,
    queue: &WriterQueue,
    frame: RoomScopedFrame,
    chase_budget: &mut ChaseBudget,
) -> Result<LoopControl, ScopedSyncError> {
    match frame.kind {
        RoomScopedFrameKind::Heads { scope, heads, .. } => {
            handle_heads(app.store(), queue, scope, heads.as_slice()).await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::WantOps { operation_ids } => {
            serve_want_ops(
                app,
                room_id,
                peer_account_id,
                queue,
                operation_ids.as_slice(),
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::OpsPush {
            ops,
            objects,
            epoch_key_grants,
        } => {
            handle_ops_push(
                app,
                room_id,
                peer_account_id,
                queue,
                ops.into_inner(),
                objects.into_inner(),
                epoch_key_grants.into_inner(),
                chase_budget,
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => {
            if code == RoomScopedCloseCode::DONE {
                Ok(LoopControl::Stop)
            } else {
                Err(ScopedSyncError::ClosedByPeer {
                    code: code.code(),
                    retry_after_ms,
                })
            }
        }
        RoomScopedFrameKind::AttachmentPermitRequest {
            origin_operation_id,
            nonce,
        } => {
            serve_attachment_permit_request(
                app,
                room_id,
                peer_account_id,
                peer_endpoint_id,
                queue,
                origin_operation_id,
                nonce,
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::SupportFetchRequest(_)
        | RoomScopedFrameKind::SupportFetchResponse(_)
        | RoomScopedFrameKind::ObjectFetch { .. }
        | RoomScopedFrameKind::Objects { .. }
        | RoomScopedFrameKind::JoinRequest(..)
        | RoomScopedFrameKind::JoinAccepted(_)
        | RoomScopedFrameKind::AuthorityPage { .. }
        // ADR 0055 plan slice S23c1: this device only ever *serves*
        // `AttachmentPermitRequest` (the arm above); it never issues one
        // itself yet (S23c2), so an inbound response is never expected
        // here -- the same "not this slice's job" treatment every other
        // not-yet-served frame kind above already gets.
        | RoomScopedFrameKind::AttachmentPermitResponse { .. } => Err(ScopedSyncError::Protocol(
            "frame kind is not served by the S11b1 sync loop",
        )),
    }
}

/// ADR 0055 plan slice S23c1, owner decision 21: answers one inbound
/// `AttachmentPermitRequest` -- this device's own provider duty for this
/// slice; the requesting side (sending a request, awaiting this response,
/// fetching, pinning) is S23c2 and does not exist yet. The whole decision
/// (four grant conditions) and, on a grant, the permit book reservation
/// live in [`super::ScopedRoomUseCases::grant_scoped_attachment_permit`] --
/// this function only resolves the session's own real wall-clock time,
/// calls it, and answers with the exact `origin_operation_id`/`nonce` the
/// request carried, so the peer can correlate the response.
///
/// [`WriterQueue::enqueue_required`], never [`WriterQueue::enqueue_live`]:
/// a permit response is direct evidence this session is making progress on
/// the peer's own request, the same must-deliver treatment a `WantOps`
/// response already gets (module doc "Writer task") -- silently dropping
/// one would strand the peer waiting for a response that already happened.
async fn serve_attachment_permit_request(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer_endpoint_id: IrohEndpointId,
    queue: &WriterQueue,
    origin_operation_id: RoomOperationId,
    nonce: RoomScopedAttachmentPermitNonce,
) -> Result<(), ScopedSyncError> {
    let now_ms = system_now_ms()?;
    let result = app.scoped_rooms().grant_scoped_attachment_permit(
        room_id,
        peer_account_id,
        peer_endpoint_id,
        origin_operation_id,
        now_ms,
    )?;
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::AttachmentPermitResponse {
            origin_operation_id,
            nonce,
            result,
        },
    };
    queue.enqueue_required(frame)
}

/// Real wall-clock milliseconds since the Unix epoch -- the one place this
/// module touches wall-clock time at all (every other admission here works
/// from the operations' own signed `created_at_ms`, never an observer's
/// clock), needed only for [`serve_attachment_permit_request`]'s own permit
/// reservation TTL. Every module in this crate that needs this same small
/// formula keeps its own copy rather than sharing one (see
/// `super::authoring::genesis_scope_proof`'s own doc for why); this one
/// does too, rather than reaching into `super::session_runtime`'s private
/// copy of the identical formula.
fn system_now_ms() -> Result<u64, ScopedSyncError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .filter(|now_ms| *now_ms != 0)
        .ok_or(ScopedSyncError::Protocol("system clock is unavailable"))
}

/// G12 visibility filter: every scope `peer_account_id` may currently see,
/// from this device's own local state alone -- never the peer's own claims.
/// Empty when the peer is not (per local state) a current Space member at
/// all. `pub(super)` so `sync_tests` can assert the filter directly.
pub(super) fn visible_scopes_for_peer(
    store: &Store,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    let space_scope = authoring::space_scope(room_id);
    let space_state = authoring::fetch_state(store, room_id, &[space_scope])?;
    if !space_state.is_member(peer_account_id) {
        return Ok(Vec::new());
    }

    let mut scopes = vec![space_scope];
    for channel_id in super::projection::known_channel_ids(store, room_id)? {
        let channel_scope = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(store, room_id, &[space_scope, channel_scope])?;
        if state
            .channel_access_grant(channel_id, peer_account_id)
            .is_none()
        {
            continue;
        }
        scopes.push(channel_scope);
        for member_account_id in authoring::channel_member_accounts(store, room_id, channel_id)? {
            if let Some(grant_id) = state.channel_access_grant(channel_id, member_account_id) {
                scopes.push(authoring::writer_scope(
                    room_id,
                    channel_id,
                    member_account_id,
                    grant_id,
                ));
            }
        }
    }
    Ok(scopes)
}

/// ADR 0055 owner decision 20: every one of `peer_account_id`'s own current
/// devices' channel epoch key grants for a *current* epoch of a channel
/// scope in `visible` (see the module doc's "Channel epoch key grants").
/// `visible` must be exactly the set [`visible_scopes_for_peer`] already
/// computed for this same call -- this never widens it, so a peer already
/// known unable to see a channel is never handed a grant for it, even if
/// this device's own store still holds one (for example, from before a
/// membership change this device has not yet folded). Returns no grants at
/// all, never an error, for a peer this device cannot yet name any devices
/// for ([`super::ScopedRoomUseCases::peer_active_device_ids`]'s own
/// "not yet known" case) or for a call whose `visible` names no channel
/// scope at all -- either way there is simply nothing this round to serve.
fn epoch_key_grants_for_peer(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    visible: &[RoomScopeIdBody],
) -> Result<Vec<ChannelEpochKeyGrant>, ScopedSyncError> {
    let use_cases = app.scoped_rooms();
    let mut current_epoch_ids = BTreeSet::new();
    for scope in visible {
        if scope.kind != RoomScopeKind::CHANNEL_AUTHORITY {
            continue;
        }
        let Some(channel_id) = scope.channel_id else {
            continue;
        };
        if let Some(epoch_id) = use_cases
            .channel_current_epoch_id(room_id, channel_id)
            .map_err(ScopedSyncError::App)?
        {
            current_epoch_ids.insert(epoch_id);
        }
    }
    if current_epoch_ids.is_empty() {
        return Ok(Vec::new());
    }

    let store = app.store();
    let mut grants = Vec::new();
    for device_id in use_cases
        .peer_active_device_ids(room_id, peer_account_id)
        .map_err(ScopedSyncError::App)?
    {
        for grant in store
            .room_scoped_channel_epoch_grants_for_target(
                device_id,
                SCOPED_SYNC_EPOCH_GRANT_SCAN_LIMIT,
            )
            .map_err(ScopedRoomError::from)?
        {
            if current_epoch_ids.contains(&grant.unsigned.aad.epoch_id) {
                grants.push(grant);
            }
        }
    }
    Ok(grants)
}

/// Sends one full heads round (module doc step 1/5) and, in the same pass,
/// advances `known_visible_scopes` to exactly the scope set this round just
/// revealed (ADR 0055 plan slice S16) -- every caller (the loop's initial
/// round, an anti-entropy tick, and a lagged live subscriber recovering)
/// wants this tracker kept current, so it lives here rather than being
/// duplicated at each call site.
async fn send_all_heads(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    known_visible_scopes: &mut BTreeSet<RoomScopeId>,
) -> Result<(), ScopedSyncError> {
    let store = app.store();
    let scopes = visible_scopes_for_peer(store, room_id, peer_account_id)?;
    *known_visible_scopes = scope_id_set(&scopes)?;
    send_heads_for_scopes(store, &scopes, queue).await
}

/// Sends one [`RoomScopedFrameKind::Heads`] round for exactly `scopes`,
/// already resolved by the caller -- the shared primitive behind both
/// [`send_all_heads`] (which resolves `scopes` itself, from scratch) and
/// [`send_live_admission`]'s own ADR 0055 plan slice S16 immediate round
/// (which reuses the `visible_scopes_for_peer` result it already had to
/// compute for its own filter, rather than resolving it a second time).
async fn send_heads_for_scopes(
    store: &Store,
    scopes: &[RoomScopeIdBody],
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    for scope in scopes {
        send_heads_for_scope(store, *scope, queue).await?;
    }
    Ok(())
}

/// Hashes a [`visible_scopes_for_peer`] result down to the [`RoomScopeId`]
/// set form used for the ADR 0055 plan slice S16 growth comparison (and,
/// identically, [`send_live_admission`]'s own pre-existing visibility
/// filter). Pure and store-free: `derive_room_scope_id` only hashes fields
/// the caller already has in hand, never reads anything. `pub(super)` so
/// `sync_tests` can build the same set form `note_visible_scopes_grew`
/// compares against real `visible_scopes_for_peer` fixtures.
pub(super) fn scope_id_set(
    scopes: &[RoomScopeIdBody],
) -> Result<BTreeSet<RoomScopeId>, ScopedSyncError> {
    let mut ids = BTreeSet::new();
    for scope in scopes {
        ids.insert(derive_room_scope_id(scope)?);
    }
    Ok(ids)
}

/// ADR 0055 plan slice S16: compares `current` -- the scope set
/// [`visible_scopes_for_peer`] was just recomputed into, for this session's
/// peer -- against `known`, that same computation's result the last time
/// this check ran for this session, then unconditionally advances `known`
/// to `current` so the next call's own comparison is always against the
/// immediately preceding state, never a stale one several batches back.
/// Returns whether `current` names anything `known` did not.
///
/// A strict superset is exactly "grew" in this slice's own model: no
/// revocation exists yet (deferred to M05), so one session's own
/// `visible_scopes_for_peer` result only ever grows, never shrinks or
/// changes shape at the same size. [`send_live_admission`] gates its own
/// immediate heads round on exactly this -- not on "did this batch contain
/// a control operation", a looser proxy that would both fire on a control
/// operation that does not actually widen *this* peer's own visibility (a
/// grant for a channel this peer still cannot see) and cost nothing less,
/// since `visible_scopes_for_peer` is recomputed there unconditionally
/// anyway for the pre-existing filter this call's caller already needs.
///
/// `pub(super)` so `sync_tests` can exercise the bare comparison directly
/// against real fixtures, the same way [`ChaseBudget`] already is.
pub(super) fn note_visible_scopes_grew(
    known: &mut BTreeSet<RoomScopeId>,
    current: &BTreeSet<RoomScopeId>,
) -> bool {
    let grew = !current.is_subset(known);
    known.clone_from(current);
    grew
}

async fn send_heads_for_scope(
    store: &Store,
    scope: RoomScopeIdBody,
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let generation = authoring::genesis_scope_proof(scope)?.generation;
    let generation_id = authoring::genesis_generation_id(scope_id)?;
    let heads = store
        .room_scoped_heads(scope_id, generation_id)
        .map_err(ScopedRoomError::from)?;

    if heads.is_empty() {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::Heads {
                scope,
                generation,
                heads: RoomScopedHeadsList::new(Vec::new())?,
                page: 0,
            },
        };
        return queue.enqueue_required(frame);
    }

    for (index, chunk) in heads.chunks(ROOM_SCOPED_SESSION_HEADS_PER_PAGE).enumerate() {
        let page = u16::try_from(index)
            .map_err(|_| ScopedSyncError::Protocol("scoped sync heads page count overflowed"))?;
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::Heads {
                scope,
                generation,
                heads: RoomScopedHeadsList::new(chunk.to_vec())?,
                page,
            },
        };
        queue.enqueue_required(frame)?;
    }
    Ok(())
}

async fn handle_heads(
    store: &Store,
    queue: &WriterQueue,
    scope: RoomScopeIdBody,
    heads: &[RoomOperationId],
) -> Result<(), ScopedSyncError> {
    if heads.is_empty() {
        return Ok(());
    }
    let scope_id = derive_room_scope_id(&scope)?;
    let mut unknown = Vec::new();
    for head in heads {
        if store
            .room_scoped_durable_operation(scope_id, *head)
            .map_err(ScopedRoomError::from)?
            .is_none()
        {
            unknown.push(*head);
        }
    }
    if unknown.is_empty() {
        return Ok(());
    }
    unknown.sort_unstable();
    unknown.dedup();
    for chunk in unknown.chunks(ROOM_SCOPED_SESSION_WANT_OPERATIONS) {
        send_want_ops(queue, chunk).await?;
    }
    Ok(())
}

async fn send_want_ops(
    queue: &WriterQueue,
    ids: &[RoomOperationId],
) -> Result<(), ScopedSyncError> {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::WantOps {
            operation_ids: RoomScopedWantOpsList::new(ids.to_vec())?,
        },
    };
    // ADR 0055 plan slice S26: a `WantOps` request this side is issuing is
    // must-deliver, not droppable -- see `WriterQueue::enqueue_required`'s
    // own doc.
    queue.enqueue_required(frame)
}

/// Resolves every requested id, then (unlike a plain exact-id lookup)
/// walks each resolved operation's still-unserved same-scope ancestors --
/// `previous_operation_id` and `causal_parents`, transitively -- so a cold
/// peer's chase converges in a handful of rounds instead of one dangling
/// reference at a time (see the module doc's "Unknown-reference rounds").
/// The walk is bounded by [`ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS`], this
/// frame kind's own per-batch operation cap, so one `WantOps` can never
/// provoke unbounded work or traffic; anything past that bound simply
/// surfaces as a further missing reference on the requester's next
/// `OpsPush` admission attempt, chased the same way. Ancestors are only
/// ever looked up in the same scope as the operation naming them (the S3
/// reducer's own model: `causal_parents`/`previous_operation_id` are
/// same-scope only), so this never has to re-check scope visibility --
/// staying inside a scope this device already resolved the seed operation
/// from is exactly as safe as that seed lookup already was.
async fn serve_want_ops(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    operation_ids: &[RoomOperationId],
) -> Result<(), ScopedSyncError> {
    let store = app.store();
    let visible = visible_scopes_for_peer(store, room_id, peer_account_id)?;
    let mut scope_ids = Vec::with_capacity(visible.len());
    for scope in &visible {
        scope_ids.push(derive_room_scope_id(scope)?);
    }

    let mut seen: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut resolved: Vec<(RoomScopeId, SignedRoomScopedOperation)> = Vec::new();
    for operation_id in operation_ids {
        if resolved.len() >= ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS {
            break;
        }
        for scope_id in &scope_ids {
            if let Some(operation) = store
                .room_scoped_durable_operation(*scope_id, *operation_id)
                .map_err(ScopedRoomError::from)?
            {
                if seen.insert(*operation_id) {
                    resolved.push((*scope_id, operation));
                }
                break;
            }
        }
    }

    let mut cursor = 0;
    while cursor < resolved.len() && resolved.len() < ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS {
        let (scope_id, operation) = resolved[cursor].clone();
        cursor += 1;
        let body = &operation.unsigned.id_body;
        let mut ancestor_ids = body.causal_parents.as_slice().to_vec();
        if let Some(previous) = body.previous_operation_id {
            ancestor_ids.push(previous);
        }
        for ancestor_id in ancestor_ids {
            if resolved.len() >= ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS {
                break;
            }
            if !seen.insert(ancestor_id) {
                continue;
            }
            if let Some(ancestor) = store
                .room_scoped_durable_operation(scope_id, ancestor_id)
                .map_err(ScopedRoomError::from)?
            {
                resolved.push((scope_id, ancestor));
            }
        }
    }

    if resolved.is_empty() {
        return Ok(());
    }
    let ops: Vec<SignedRoomScopedOperation> = resolved.into_iter().map(|(_, op)| op).collect();
    let epoch_key_grants = epoch_key_grants_for_peer(app, room_id, peer_account_id, &visible)?;
    // ADR 0055 plan slice S26: a `WantOps` *response* is must-deliver, not
    // droppable -- see `WriterQueue::enqueue_required`'s own doc and the
    // module doc's "Writer task". The returned "was everything enqueued"
    // bool is meaningless for `PushKind::Required` (always `true` when
    // `Ok`), so it is discarded here same as `send_all_heads`/`handle_heads`
    // already discard `enqueue_required`'s own `Ok(())`.
    send_ops_push_batches(store, queue, PushKind::Required, ops, epoch_key_grants)
        .await
        .map(|_everything_sent| ())
}

async fn handle_ops_push(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    ops: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedObjectPush>,
    epoch_key_grants: Vec<ChannelEpochKeyGrant>,
    chase_budget: &mut ChaseBudget,
) -> Result<(), ScopedSyncError> {
    let missing = process_inbound_ops_push(
        app,
        room_id,
        peer_account_id,
        ops,
        objects,
        epoch_key_grants,
        chase_budget,
    )?;
    if !missing.is_empty() {
        send_want_ops(queue, &missing).await?;
    }
    Ok(())
}

/// Tracks the two bounds described in the module doc's "Unknown-reference
/// rounds": consecutive chase rounds that admitted nothing
/// (`rounds_without_progress`, reset on any progress) and the total number
/// of chase rounds this session has ever run (`total_rounds`, never
/// reset). One instance lives for a whole session, threaded through every
/// `handle_ops_push` call by [`run_scoped_sync_loop`].
#[derive(Default)]
pub(super) struct ChaseBudget {
    rounds_without_progress: u32,
    total_rounds: u32,
}

impl ChaseBudget {
    /// Records one chase round's outcome and enforces both bounds.
    /// `admitted_anything` is true iff [`admission::ScopedAdmissionReport::admitted`]
    /// was non-empty for that round -- the caller's own evidence of
    /// progress, never re-derived here.
    fn record_round(&mut self, admitted_anything: bool) -> Result<(), ScopedSyncError> {
        self.total_rounds = self.total_rounds.saturating_add(1);
        self.rounds_without_progress = if admitted_anything {
            0
        } else {
            self.rounds_without_progress.saturating_add(1)
        };
        if self.rounds_without_progress > SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS
            || self.total_rounds > SCOPED_SYNC_MAX_TOTAL_CHASE_ROUNDS
        {
            return Err(ScopedSyncError::UnknownReferenceRoundsExceeded);
        }
        Ok(())
    }

    /// Current consecutive-no-progress count. Test-only, so `sync_tests`
    /// can assert on it directly, matching the round-by-round rigor the
    /// original single-counter bound's own test already had.
    #[cfg(test)]
    #[must_use]
    pub(super) const fn rounds_without_progress(&self) -> u32 {
        self.rounds_without_progress
    }

    /// Current total chase-round count, never reset. Test-only for the
    /// same reason as `rounds_without_progress`.
    #[cfg(test)]
    #[must_use]
    pub(super) const fn total_rounds(&self) -> u32 {
        self.total_rounds
    }
}

/// Admits one inbound `OpsPush` batch and reports exactly which operation
/// ids should be chased with another `WantOps`, enforcing both
/// [`ChaseBudget`] bounds (see the module doc). `pub(super)` so
/// `sync_tests` can drive the round bounds directly without a full
/// network round trip per round.
pub(super) fn process_inbound_ops_push(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    ops: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedObjectPush>,
    epoch_key_grants: Vec<ChannelEpochKeyGrant>,
    chase_budget: &mut ChaseBudget,
) -> Result<Vec<RoomOperationId>, ScopedSyncError> {
    let store_objects: Vec<RoomScopedAdmissionObject> = objects
        .into_iter()
        .map(|object| RoomScopedAdmissionObject {
            commitment: object.commitment,
            ciphertext: object.ciphertext.into_inner(),
        })
        .collect();

    // ADR 0055 owner decision 20: the frame's own `epoch_key_grants` go
    // straight to `admit_batch_from_peer`, exactly as one supplied directly
    // through `import_operations` would -- see the module doc's "Channel
    // epoch key grants". ADR 0055 plan slice S26: this batch's own origin
    // is exactly `peer_account_id` -- this session's own authenticated
    // peer is who pushed it -- so it goes through the peer-attributed
    // entry point, never the plain `admit_batch` every other caller here
    // uses. See `registry::ScopedLiveAdmission::origin`'s own doc for why
    // that distinction is what stops `send_live_admission` from echoing it
    // straight back to this same peer.
    let use_cases = app.scoped_rooms();
    let report = use_cases
        .admit_batch_from_peer(
            room_id,
            ops,
            store_objects,
            epoch_key_grants,
            peer_account_id,
        )
        .map_err(ScopedSyncError::App)?;

    let mut missing_ids: BTreeSet<RoomOperationId> = BTreeSet::new();
    for pending in &report.pending {
        let admission::ScopedAdmissionPendingReason::MissingReference { missing } = &pending.reason
        else {
            continue;
        };
        for (_scope, operation_id) in missing {
            missing_ids.insert(*operation_id);
        }
    }
    if missing_ids.is_empty() {
        return Ok(Vec::new());
    }

    chase_budget.record_round(!report.admitted.is_empty())?;
    Ok(missing_ids
        .into_iter()
        .take(ROOM_SCOPED_SESSION_WANT_OPERATIONS)
        .collect())
}

/// Forwards one live-admitted batch to this session's peer, filtered to
/// exactly the scopes this side currently judges the peer may see (module
/// doc step 6), and, before that, runs the ADR 0055 plan slice S16 check:
/// this call needs `visible_scopes_for_peer`'s result unconditionally
/// anyway for that very filter, so comparing it against
/// `known_visible_scopes` (the same tracker [`send_all_heads`] keeps
/// current on every full round) costs nothing beyond the
/// [`note_visible_scopes_grew`] set comparison itself -- bounded, like the
/// recompute it piggybacks on, by this room's own scope count.
///
/// A growing result (typically a `CHANNEL_ACCESS_GRANTED` newly admitted
/// for the peer, or for a fellow member of a channel the peer can already
/// see) means this side can now legitimately reveal *history* the peer has
/// had no chance to ask for: the filter below only ever forwards *this
/// batch's own* operations, never anything admitted earlier, so nothing
/// else in this loop would otherwise tell the peer that history exists
/// before the next anti-entropy tick, up to
/// [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] later. Redoing a full heads round
/// immediately ([`send_heads_for_scopes`], the same primitive
/// `send_all_heads` itself calls) closes that gap: the peer's own
/// `handle_heads` discovers the newly revealed scope's real heads and
/// chases them exactly as it would on connect. Resetting `anti_entropy`
/// alongside it means a burst of admissions around the same time collapses
/// into whatever rounds this check itself fires rather than *also* drawing
/// an imminent tick.
///
/// This cannot drive an unbounded number of rounds between two peers, even
/// if both sides of a session grow at once (each granting the other access
/// to a different channel, say): each side's own `known_visible_scopes` is
/// advanced to the full new set on every check regardless of outcome, so a
/// side can only ever fire again for a *further* increase, and
/// `visible_scopes_for_peer`'s result is bounded above by this room's own
/// total scope count (one Space scope, plus one channel scope and one
/// writer scope per member for every channel) -- a fixed quantity that
/// grows only when a genuinely new `CHANNEL_CREATED`/`CHANNEL_ACCESS_GRANTED`
/// admits, never merely because history now flows. The catch-up traffic
/// these rounds themselves cause (ordinary `MESSAGE` operations) never
/// itself changes `visible_scopes_for_peer`, so it can never feed back into
/// firing another one.
async fn send_live_admission(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    admission: registry::ScopedLiveAdmission,
    known_visible_scopes: &mut BTreeSet<RoomScopeId>,
    anti_entropy: &mut tokio::time::Interval,
) -> Result<(), ScopedSyncError> {
    // ADR 0055 plan slice S26 (no echo): this batch's own origin, if any,
    // is the peer whose session it arrived on. When that is exactly this
    // session's own peer, it is that peer's data coming straight back to
    // it -- already has it, gains nothing from seeing it again -- so this
    // whole round is skipped outright, before any of the work below.
    // Every *other* session for this room still reaches this same
    // function unaffected: relaying a peer's operations on to third peers
    // is the point of live push, only echoing them back to their own
    // source is waste. See `registry::ScopedLiveAdmission::origin`'s own
    // doc and the module doc's step 6.
    if admission.origin == Some(peer_account_id) {
        return Ok(());
    }

    let store = app.store();
    let visible = visible_scopes_for_peer(store, room_id, peer_account_id)?;
    let visible_ids = scope_id_set(&visible)?;

    if note_visible_scopes_grew(known_visible_scopes, &visible_ids) {
        send_heads_for_scopes(store, &visible, queue).await?;
        anti_entropy.reset();
    }

    let mut visible_ops = Vec::new();
    for operation in admission.operations {
        let scope_id = derive_room_scope_id(&operation.unsigned.id_body.scope)?;
        if visible_ids.contains(&scope_id) {
            visible_ops.push(operation);
        }
    }
    if visible_ops.is_empty() {
        return Ok(());
    }
    let epoch_key_grants = epoch_key_grants_for_peer(app, room_id, peer_account_id, &visible)?;
    // ADR 0055 plan slice S26: a live push is an optimisation, not the
    // correctness path -- heads plus `WantOps` already is (see the module
    // doc's "Writer task"). If the writer queue is already too full to
    // take all of it, `send_ops_push_batches` drops what does not fit
    // rather than blocking, and an immediate heads round substitutes for
    // exactly what got dropped -- the same round `note_visible_scopes_grew`
    // above already triggers for a visibility change -- so the peer's own
    // `handle_heads` chases whatever it finds missing from there.
    let everything_sent =
        send_ops_push_batches(store, queue, PushKind::Live, visible_ops, epoch_key_grants).await?;
    if !everything_sent {
        send_heads_for_scopes(store, &visible, queue).await?;
    }
    Ok(())
}

/// One operation's companion channel object, if it is a `MESSAGE` whose
/// object this device holds. Channel epoch key grants ride on the frame
/// alongside these -- see [`epoch_key_grants_for_peer`] and
/// [`send_ops_push_batches`] -- rather than per operation, since one grant
/// covers every message in a channel's current epoch, not one object.
fn resolve_object_for_operation(
    store: &Store,
    operation: &SignedRoomScopedOperation,
) -> Result<Option<RoomScopedObjectPush>, ScopedSyncError> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return Ok(None);
    }
    let Ok(publication) = decode_scoped_channel_publication(operation) else {
        return Ok(None);
    };
    let object_id = derive_channel_object_commitment_digest(&publication.commitment)?;
    store
        .room_scoped_object(object_id)
        .map_err(ScopedRoomError::from)?
        .map(|stored| -> Result<RoomScopedObjectPush, ScopedSyncError> {
            Ok(RoomScopedObjectPush {
                commitment: stored.commitment,
                ciphertext: BoundedBytes::new(stored.ciphertext)?,
            })
        })
        .transpose()
}

/// Which [`WriterQueue`] policy applies to [`send_ops_push_batches`]'s own
/// resulting `OpsPush` frame(s) (ADR 0055 plan slice S26) -- see the module
/// doc's "Writer task" for what the distinction is for.
#[derive(Clone, Copy)]
enum PushKind {
    /// A live push ([`send_live_admission`]): droppable
    /// ([`WriterQueue::enqueue_live`]).
    Live,
    /// A `WantOps` response ([`serve_want_ops`]): must-deliver
    /// ([`WriterQueue::enqueue_required`]).
    Required,
}

/// Packs `ops` into as few [`RoomScopedFrameKind::OpsPush`] frames as
/// possible while respecting every per-kind bound
/// (`ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS`,
/// `ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH`), starting a fresh frame whenever
/// the next operation (and its own object) would overflow either of them.
/// `epoch_key_grants` rides on the *first* frame this call flushes only --
/// the caller ([`serve_want_ops`]/[`send_live_admission`], via
/// [`epoch_key_grants_for_peer`]) already resolved the complete set the
/// peer needs for this round, so repeating it on every frame of the same
/// round would only spend bytes, never add information.
///
/// Returns whether every resulting frame was actually enqueued (ADR 0055
/// plan slice S26): always `true` when `kind` is [`PushKind::Required`]
/// (a drop there is `Err(ScopedSyncError::QueueLimitExceeded)` instead, per
/// [`WriterQueue::enqueue_required`]'s own doc), and possibly `false` for
/// [`PushKind::Live`], whose own [`WriterQueue::enqueue_live`] can drop a
/// frame outright -- see that method's own doc and
/// [`send_live_admission`]'s own use of this return value.
async fn send_ops_push_batches(
    store: &Store,
    queue: &WriterQueue,
    kind: PushKind,
    ops: Vec<SignedRoomScopedOperation>,
    epoch_key_grants: Vec<ChannelEpochKeyGrant>,
) -> Result<bool, ScopedSyncError> {
    let mut current_ops: Vec<SignedRoomScopedOperation> = Vec::new();
    let mut current_objects: Vec<RoomScopedObjectPush> = Vec::new();
    let mut pending_epoch_key_grants = Some(epoch_key_grants);
    let mut everything_sent = true;

    for operation in ops {
        let object = resolve_object_for_operation(store, &operation)?;
        let added_objects = usize::from(object.is_some());
        if !current_ops.is_empty()
            && (current_ops.len() + 1 > ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS
                || current_objects.len() + added_objects > ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH)
        {
            let grants = pending_epoch_key_grants.take().unwrap_or_default();
            everything_sent &=
                flush_ops_push(queue, kind, &mut current_ops, &mut current_objects, grants).await?;
        }
        current_ops.push(operation);
        if let Some(object) = object {
            current_objects.push(object);
        }
    }
    if !current_ops.is_empty() {
        let grants = pending_epoch_key_grants.take().unwrap_or_default();
        everything_sent &=
            flush_ops_push(queue, kind, &mut current_ops, &mut current_objects, grants).await?;
    }
    Ok(everything_sent)
}

async fn flush_ops_push(
    queue: &WriterQueue,
    kind: PushKind,
    ops: &mut Vec<SignedRoomScopedOperation>,
    objects: &mut Vec<RoomScopedObjectPush>,
    epoch_key_grants: Vec<ChannelEpochKeyGrant>,
) -> Result<bool, ScopedSyncError> {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(std::mem::take(ops))?,
            objects: RoomScopedObjectBatch::new(std::mem::take(objects))?,
            epoch_key_grants: RoomScopedEpochKeyGrantBatch::new(epoch_key_grants)?,
        },
    };
    match kind {
        PushKind::Live => queue.enqueue_live(frame),
        PushKind::Required => {
            queue.enqueue_required(frame)?;
            Ok(true)
        }
    }
}

async fn read_next_frame(
    recv: &mut ScopedRecvStream,
    deadline: Duration,
) -> Result<RoomScopedFrame, ScopedSyncError> {
    let frame = hub_net::read_frame_generic(recv, &[MessageType::RoomScoped], deadline).await?;
    Ok(decode_canonical_body(frame.body())?)
}

async fn write_frame(
    send: &mut ScopedSendStream,
    frame: &RoomScopedFrame,
    deadline: Duration,
) -> Result<(), ScopedSyncError> {
    let body = encode_canonical_body(frame)?;
    hub_net::write_frame_generic(send, MessageType::RoomScoped, &body, deadline).await?;
    Ok(())
}

async fn write_close(
    send: &mut ScopedSendStream,
    code: RoomScopedCloseCode,
    retry_after_ms: Option<u32>,
    deadline: Duration,
) -> Result<(), ScopedSyncError> {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        },
    };
    write_frame(send, &frame, deadline).await
}

fn close_code_for(error: &ScopedSyncError) -> Option<(RoomScopedCloseCode, Option<u32>)> {
    match error {
        ScopedSyncError::Busy { retry_after_ms } => {
            Some((RoomScopedCloseCode::BUSY, Some(*retry_after_ms)))
        }
        ScopedSyncError::UnknownReferenceRoundsExceeded | ScopedSyncError::Protocol(_) => {
            Some((RoomScopedCloseCode::PROTOCOL, None))
        }
        ScopedSyncError::Canonical(_) => Some((RoomScopedCloseCode::PROTOCOL, None)),
        // ADR 0055 plan slice S26: a misbehaving peer's own problem (see
        // `WriterQueue::enqueue_required`'s own doc), not a transient one
        // -- `LIMIT`, never `BUSY`, and so never a `retry_after_ms`.
        ScopedSyncError::QueueLimitExceeded => Some((RoomScopedCloseCode::LIMIT, None)),
        ScopedSyncError::App(_)
        | ScopedSyncError::Link(_)
        | ScopedSyncError::Frame(_)
        | ScopedSyncError::Limit(_)
        | ScopedSyncError::ClosedByPeer { .. }
        | ScopedSyncError::LinkClosed(_)
        | ScopedSyncError::TaskPanicked
        | ScopedSyncError::StopTimedOut => None,
    }
}
