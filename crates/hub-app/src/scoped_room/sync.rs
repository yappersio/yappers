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
//! [`hub_net::ScopedLink::accept_bi`] (admission was already decided before
//! this module runs; see "Inbound admission control" below). Both sides then
//! run the identical loop:
//!
//! 1. **On start:** send [`RoomScopedFrameKind::Heads`] for every scope this
//!    side currently judges the peer may see ([`visible_scopes_for_peer`],
//!    G12), one frame per scope (paginated at
//!    [`hub_core::limits::ROOM_SCOPED_SESSION_HEADS_PER_PAGE`] heads) -- or,
//!    when it judges the peer may see none, one empty page of the Space
//!    scope, so the peer sees the stream open ([`send_opening_heads`]).
//! 2. **On an incoming `Heads`:** look up each declared head directly
//!    against this device's durable per-scope store
//!    ([`hub_store::Store::room_scoped_durable_operation`]); anything not
//!    already known is requested with [`RoomScopedFrameKind::WantOps`]
//!    (paginated at [`hub_core::limits::ROOM_SCOPED_SESSION_WANT_OPERATIONS`]),
//!    bar what gossip is bringing (plan slice P1): an operation a session is
//!    admitting from a push, or one a neighbour announced within the last
//!    second, which the gossip core grafts. A later round asks for it should
//!    it not come. Heads the peer sends unprompted -- neither its first of a
//!    scope in the session nor an answer to this side's digest -- are taken
//!    for a pull nudge, and what they ask for nudges nobody in turn (see
//!    [`gossip`]'s "Pulled operations").
//! 3. **On an incoming `WantOps`:** resolve every requested id against the
//!    *same* visible-scope set this side would send heads for (never a
//!    scope the peer may not see), then answer with
//!    [`RoomScopedFrameKind::OpsPush`] batches -- the resolved operations
//!    and their same-scope ancestors the peer has not shown it holds (plan
//!    slice P1: named in its heads or announcements, or sent in its pushes)
//!    nor was sent, oldest first and a bounded part at a time, followed by
//!    the scopes' heads while more remains (ADR 0055 plan slice S37d, see
//!    [`serve_want_ops`]), and each `MESSAGE` operation's channel object --
//!    chunked to respect the frame's per-kind bounds. A sealed channel epoch key travels as an
//!    ordinary `CHANNEL_KEY_EPOCH_SEALED` operation now (ADR 0055 plan
//!    slice S27b2, owner decision 26), so it needs no separate resolution
//!    here; see "Channel epoch key grants" below.
//! 4. **On an incoming `OpsPush`:** drop every operation this device already
//!    holds or is admitting from a push, but not one waiting in its pending
//!    buffer, before any signature is verified and before the room lock is taken
//!    (plan slice P1, as a gossip push is sorted), then feed the rest and
//!    the objects into [`super::ScopedRoomUseCases::admit_batch`] in one
//!    call. Operations still `Pending` on a named missing reference are
//!    chased with one more `WantOps` naming exactly those ids, bar what
//!    gossip is bringing; see "Unknown-reference rounds" below for the
//!    bound on this.
//! 5. **Anti-entropy by digest (ADR 0055 plan slice M11e, owner decisions
//!    37 and 39):** every [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] (a
//!    [`tokio::time::interval`], so a paused-clock test can drive it), send
//!    one [`RoomScopedFrameKind::HeadsDigest`] with `request` unset per topic
//!    -- the Space's governance scope, or one channel with its writer lanes
//!    -- the peer may see by step 1's filter, instead of step 1's per-scope
//!    heads ([`send_all_digests`]). A receiver compares a digest with its own
//!    of the same topic ([`handle_heads_digest`]): equal, nothing; different,
//!    it sends its per-scope heads for the topic and, unless the digest was
//!    itself a request, its own digest with `request` set, which the other
//!    side answers with its per-scope heads; steps 2-4 then converge both. A
//!    digest for a topic the receiver does not know, or judges its peer may
//!    not read, gets no answer, so it never shows that the topic exists.
//!    Each side answers one topic at most once per interval of its own. The
//!    digests travel on the control class and the heads answering them are
//!    must-deliver (see "Writer task" below); a topic's digest comes from the
//!    heads the store indexes, cached per room by the gossip driver until an
//!    admission in the topic ([`gossip`]'s "Heads digests"). Step 1's round
//!    as a session starts, the driver's heads nudge after a pull and plan
//!    slice S16's round for grown visibility (step 6) stay per-scope heads.
//! 6. **Live fan-out (ADR 0055 plan slices M11c and M11d):** before its loop
//!    reads a frame, every session registers with its room's gossip driver
//!    (see [`gossip`]'s module doc), the only live fan-out: it pushes,
//!    announces, grafts and prunes every operation this device admits
//!    through this session's [`WriterQueue`] -- so a live message reaches a
//!    connected peer without waiting for step 5 -- and runs plan slice S16's
//!    check: a peer whose visible scopes an admission grows (most commonly a
//!    `CHANNEL_ACCESS_GRANTED` for it) gets an immediate heads round, so it
//!    reads a channel's existing history at once. An operation pulled in
//!    steps 2-4 never enters a tree; the driver instead sends the heads of
//!    the scopes it grew to the room's other sessions, each scope at most
//!    once per nudge window, unless it answered a nudge itself.
//!    The session serves the gossip frames its peer sends: a `GossipPush` on
//!    a topic the peer may read goes through [`gossip::SessionGossip::triage`],
//!    which keeps every operation this device already knows away from
//!    admission, and the rest are admitted as in step 4, chase and authority
//!    relay included ([`handle_gossip_push`]); a `GossipIHave`, `GossipGraft`
//!    or `GossipPrune` goes to the driver as it is.
//! 7. **Voice presence (plan slice V4, owner decisions 37 and 45):** every
//!    session also registers with its room's voice presence book
//!    ([`voice_presence::SessionVoice`]) before its loop reads a frame and,
//!    right after step 1's heads, asks its peer for the states of every
//!    voice channel both sides read (`VoiceStateRequest`), and for each
//!    further one the peer comes to read while the session runs
//!    ([`gossip::PeerTopicsWatch`], plan slice S44e). A `VoiceState`
//!    goes to the book, which validates each state before holding or
//!    forwarding it; a `VoiceStateRequest` is answered with the channel's
//!    live states when the peer may read it. Both travel on the control
//!    class (see `voice_presence`'s module doc).
//! 8. **Delivery evidence (plan slice M07e1, ADR 0055 owner decision 57):**
//!    once admitting a push of step 4 or 6 has committed, this side sends
//!    its peer one [`RoomScopedFrameKind::OpsAdmitted`] per writer lane of
//!    the peer's that the admission newly filled, naming what it newly
//!    admitted there, on the control class: a dropped one only waits for the
//!    next heads or digest round. A received `OpsAdmitted`, the peer's
//!    `Heads` of the local account's writer lanes (step 2) and an equal
//!    digest (step 5) raise the local account's delivery watermarks, which
//!    turn its messages' ticks from sent to delivered -- only when the peer
//!    is another account. See [`delivery`]'s module doc.
//! 9. **Online presence and typing (plan slices S44e and S45b, ADR 0055
//!    owner decisions 77 to 83):** every session also registers with its
//!    Space's presence book ([`space_presence::SessionPresence`]) before
//!    its loop reads a frame and greets its peer once the peer reads the
//!    Space topic -- right after the voice requests of step 7, or once the
//!    peer's topics grow to it, as they do for the first session of a
//!    device joining the Space -- with this device's current presence state
//!    and, when the book was cold as the session started, a
//!    `PresenceRequest`. A `PresenceState` goes to the book,
//!    which validates each state before holding or forwarding it; a
//!    `PresenceRequest` is answered at most once a minute per peer; a
//!    `Typing` signal goes to the typing book (`super::typing`), which
//!    validates it before showing or forwarding it. All three travel on the
//!    droppable live class, never the gossip control class (see
//!    `space_presence`'s module doc).
//! 10. **Member names (plan slice S47b, ADR 0039):** every session also
//!    greets its peer, once the peer reads the Space topic, with this
//!    device's signed member profile card and, when it misses cards, a
//!    `MemberProfilesRequest` ([`member_profiles::SessionMemberProfiles`]). A
//!    `MemberProfiles` card is verified and stored before it is forwarded;
//!    a request is answered once per session. Both travel on the droppable
//!    live class (see `member_profiles`'s module doc).
//!
//! ## Writer task: the loop never stops reading while it writes
//!
//! ADR 0055 plan slice S26 fixed a bidirectional flow-control deadlock (see
//! that slice's own paragraph in
//! `docs/mvp-implementation-plans/10-scoped-vertical-slice.md`) whose other
//! half was structural, not just the echo of that time's live push (a
//! session pushing a peer's own operations straight back to it, which the
//! gossip trees of step 6 cannot do): every step's own write used
//! to run inline, right inside this loop's `select!` arm, so a peer slow to
//! read could make one of *this* side's writes block for the whole of
//! [`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`] -- and for exactly that long, this
//! side's own [`spawn_frame_reader`] (whose one-slot channel only ever
//! buffers a single frame ahead) had nobody draining it, so it stopped
//! reading too. Once *both* sides hit that at once -- which the echo made
//! far more likely, since it doubles traffic in the opposite direction
//! at the moment a burst arrives -- neither side could ever get back to
//! reading, and both writes stayed stuck until their own timeouts fired.
//!
//! The fix establishes one invariant: **this loop never stops draining
//! `frame_rx`, no matter how long any one write is taking.** [`spawn_frame_writer`]
//! owns the send stream for the rest of the session, as a dedicated task fed
//! by [`WriterQueue`]; every place this module used to call `write_frame`
//! directly now calls one of `WriterQueue`'s enqueue methods instead, which
//! only ever encodes a frame and hands it to an unbounded channel -- none
//! ever awaits the network, so the loop's own `select!` is always free to
//! come straight back around to `frame_rx.recv()`. The enqueue methods
//! differ in what happens when the writer task is genuinely behind:
//!
//! - A live push (step 6) is an optimisation, not the correctness path --
//!   heads plus `WantOps` (steps 1-3) already is. `WriterQueue::enqueue_live`
//!   therefore *drops* a live push outright, without ever blocking or
//!   growing `WriterQueue`'s own outstanding-byte total past
//!   [`SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES`], and the gossip driver
//!   answers a drop by announcing what the push carried to the same peer
//!   instead, which grafts whatever it turns out to be missing; anti-entropy
//!   stays the backstop.
//! - A `WantOps` *response* (step 3) is not droppable the same way: it is
//!   direct evidence of this side's own progress against the peer's
//!   `ChaseBudget` (see "Unknown-reference rounds" below), so silently
//!   dropping one would look to the peer exactly like a round that made no
//!   progress at all, eating into a budget that exists to catch a genuinely
//!   stuck peer, not a slow one. `WriterQueue::enqueue_required` -- used for
//!   every `WantOps` response, every `Heads` round (the heads answering a
//!   digest mismatch included), and every `WantOps` *request* this side
//!   issues -- therefore never drops anything, but is
//!   still bounded: past the much larger [`SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES`],
//!   it refuses instead of enqueueing, and every caller maps that refusal to
//!   [`ScopedSyncError::QueueLimitExceeded`] (closed `LIMIT`) rather than
//!   growing this session's memory without bound or blocking to wait for
//!   room. A close frame ([`WriterQueue::enqueue_close`]) bypasses both
//!   budgets outright: it is this session's own last frame, fixed and small,
//!   and every shutdown path below needs it to actually reach the peer.
//! - Gossip control frames (ADR 0055 plan slices M11c and M11d) --
//!   announcements, grafts, prunes and the driver's heads nudges after a
//!   pull -- and the heads digests of step 5 (plan slice M11e) are droppable
//!   like a live push, but counted on a class of their own
//!   ([`WriterQueue::enqueue_control`], bounded by
//!   [`SCOPED_SYNC_CONTROL_QUEUE_BUDGET_BYTES`]), so a backlog of pushes
//!   never gets one dropped; a dropped digest only waits for the next round.
//!   A peer whose control frames keep being dropped leaves every gossip
//!   topic until this queue drains ([`gossip`]'s "Slow peers"); its session,
//!   anti-entropy included, carries on. The heads answering a digest
//!   mismatch are must-deliver instead: one channel's writer lanes at 500
//!   members make a burst past the control budget, and a drop there would
//!   cut the same lanes out of every round.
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
//! lane's own `OPENED`, and only then its messages) one bounded part at a
//! time, oldest first (see [`serve_want_ops`]'s own ancestor expansion),
//! which is many rounds but always *progressing*; the no-progress bound
//! catches a peer that is genuinely stuck, and the total bound is the
//! backstop against a peer that oscillates between admitting something
//! trivial and still missing something else, which would otherwise keep
//! resetting the no-progress counter forever. Only references of
//! still-pending operations this peer pushed count as a round: admission
//! re-evaluates the room's whole pending buffer, which may hold operations
//! other peers pushed, and their references are asked for too but never
//! charged to this peer (see [`process_inbound_ops_push`]). With twenty
//! members relaying, charging every peer for the whole buffer let a few
//! unobtainable references end about 600 sessions in two minutes.
//!
//! ## Inbound admission control (G14, owner decisions 12 and 24)
//!
//! Nothing in this module limits how many sessions a room serves: a session
//! holds no budget permit, and [`establish_sync_stream`] simply accepts the
//! responder's stream. Admission is decided before this module runs, by
//! `session_runtime.rs`'s own `run_inbound_accept`, right after the S11a
//! handshake classifies the peer: an ordinary `Member` beyond owner decision
//! 24's per-room inbound cap
//! (`super::session_runtime::ScopedSessionFanout::inbound_limit_per_room`)
//! is refused by [`refuse_inbound_member_busy`] with
//! `Close { BUSY, retry_after_ms: Some(SCOPED_SYNC_BUSY_RETRY_AFTER_MS) }`
//! (bounded `250..=5_000` by the carrier itself); an `Invitee` join or a
//! join-link `Requester` is never refused. ADR 0055 plan slice S27c took
//! the legacy M03 recovery budget out of this path: each responder session
//! used to hold one of its room's two inbound permits for its whole life,
//! which capped a device at two member sessions per room.
//!
//! The refused dialer's own S11a handshake already succeeded, so its
//! session starts and then ends almost at once: its loop reads the `BUSY`
//! close and fails with [`ScopedSyncError::ClosedByPeer`], which
//! [`ScopedSyncError::busy_retry_after`] turns into the delay the dialer's
//! session runtime waits before dialing that peer again.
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
//! (whose `frame_rx.recv()` branch is otherwise unbounded on its own, since
//! it waits on real work rather than a timer) is additionally wrapped
//! end-to-end in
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
//! `JoinRequest`/`JoinAccepted` reaching this match arm is therefore never a
//! leftover from this session's own join phase. Since plan slice S37f (ADR
//! 0055 owner decision 68) it is a peer this side holds for a member asking
//! to join all the same -- a device of the account recovered from its seed,
//! or holding no state of the Space, redeeming a link -- and is answered
//! `JoinAlreadyMember`, followed by this side's heads, while the session goes
//! on (`answer_join_from_member`); the ticket holder's acceptance that
//! follows its request unasked is dropped. From a peer no longer a member it
//! is a violation.
//!
//! ## Channel epoch key grants (ADR 0055 plan slice S27b2, owner decision 26)
//!
//! A channel's sealed epoch keys are ordinary `CHANNEL_KEY_EPOCH_SEALED`
//! control operations in the channel's own `CHANNEL_AUTHORITY` scope now,
//! not a separate detached carrier this loop resolves or serves -- they
//! replicate exactly like any other channel operation, through steps 1-4
//! above, deduplicated by operation id and caught up by anti-entropy after
//! time offline. Nothing in this loop opens a grant with a live device key:
//! that stays a read-time concern
//! (`super::ScopedRoomUseCases::resolve_channel_epoch_key`, via
//! `send_text`/`messages`), which lazily opens and process-locally caches a
//! device's own grant the first time it is actually needed.
//!
//! ## Attachment permit requests (ADR 0055 plan slice S23c2a, owner decision 21)
//!
//! The requester-side counterpart to [`serve_attachment_permit_request`]'s
//! own provider duty (S23c1): [`ScopedSyncHandle::request_attachment_permit`]
//! (or, for `session_runtime.rs`'s own runtime-forwarded callers,
//! [`AttachmentPermitRequester::request`]) sends a fresh
//! `AttachmentPermitRequest` on this exact live session and awaits the
//! matching `AttachmentPermitResponse`, correlated by a nonce the requester
//! itself generates (several requests for the same origin can be
//! outstanding on one session at once -- see
//! [`hub_core::wire::RoomScopedAttachmentPermitNonce`]'s own doc). The
//! caller and the loop never touch each other directly: an
//! `mpsc::Sender<AttachmentPermitCommand>` carries a `Request` (a fresh
//! nonce and a `oneshot::Sender` to reply on) or a `Cancel` (a
//! since-abandoned nonce, best-effort removed) into this session's own loop,
//! which owns the one `pending_permit_requests` table this whole mechanism
//! turns on -- see that local's own doc, right before this loop's `loop {`,
//! for exactly how dropping it on any exit path already gives "fail every
//! pending waiter promptly" for free, with no explicit shutdown code of its
//! own.
//!
//! Three bounds keep this from growing unbounded or hanging: a per-request
//! timeout ([`SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`]), a ceiling on
//! how many requests one session holds pending replies for at once
//! ([`SCOPED_SYNC_MAX_OUTSTANDING_ATTACHMENT_PERMIT_REQUESTS`], refused
//! locally -- before anything reaches the peer -- once exceeded), and the
//! command channel's own bounded capacity (sized to that same ceiling, so a
//! well-behaved caller's `send` never needs to wait for room). An
//! unsolicited or duplicate `AttachmentPermitResponse` -- any nonce this
//! table holds no entry for -- is silently dropped by
//! [`handle_inbound_frame`]'s own arm for it, never an error: a peer can
//! send anything, and only a response to *this* session's own still-pending
//! request should ever be able to affect it.
//!
//! ## Account authority relay (ADR 0055 plan slice S27a, owner decisions
//! 17, 19, 24)
//!
//! An admission batch this loop runs (step 4, [`handle_ops_push`] ->
//! [`process_inbound_ops_push`]) can leave an operation pending purely
//! because its author's account authority is not registered anywhere on
//! this device yet
//! ([`admission::ScopedAdmissionPendingReason::UnknownAuthorAuthority`]), or
//! because the registered one lacks the manifest the operation names (ADR
//! 0055 plan slice S37b,
//! [`admission::ScopedAdmissionPendingReason::StaleAuthorAuthority`]): the
//! author's account moved on since, and the peer that delivered the
//! operation is asked for its newer authority the same way (never for the
//! local account's own, which account sync brings).
//! Until now the only way to learn an account's authority was the S11a
//! handshake, where each side exchanges only its *own* authority -- so a
//! member could read another member's messages only after a *direct*
//! session with that exact author, breaking offline-first and owner
//! decision 24's bounded session set (a device deliberately talks to only a
//! handful of members). An authority is self-certifying: it is rebuilt from
//! nothing but its own governance envelopes plus its current manifest (see
//! [`super::ScopedRoomUseCases::durable_peer_account_authority`], which
//! already reassembles one this same way from durable storage), so any
//! member holding it may safely relay it to any other member with standing
//! to ask; the receiver validates a relayed authority exactly as it
//! validates a handshake's.
//!
//! **Requesting.** [`request_authority_if_needed`], called from
//! [`handle_ops_push`] for every account [`process_inbound_ops_push`]
//! reports newly pending on unknown authority *this exact call*, sends a
//! fresh [`RoomScopedFrameKind::AuthorityRequest`] to this session's own
//! peer -- exactly who delivered the now-pending operations in the first
//! place, so it is always a peer that can plausibly answer. At most one
//! request is outstanding per account per session
//! ([`AuthorityRelayState::requests`]), and an attempt counter
//! ([`AuthorityRelayState::attempts`],
//! [`SCOPED_SYNC_MAX_AUTHORITY_REQUEST_ATTEMPTS`]) bounds how often it asks
//! within one [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`]. On every anti-entropy
//! tick, [`retry_stale_authority_requests`] -- piggybacked on that tick
//! rather than a dedicated timer -- drops unanswered requests, forgets
//! accounts this device has meanwhile learned from anywhere, and gives
//! every account still unresolved locally a fresh round, so an authority
//! this peer only learns later still arrives: the pending operations
//! themselves are never pushed again to trigger a new request.
//!
//! **Serving.** [`serve_authority_request`] answers an inbound
//! `AuthorityRequest` with this device's own local authority or a
//! durable/registered peer authority it already holds
//! ([`super::ScopedRoomUseCases::resolve_authority`]), paged as
//! [`RoomScopedFrameKind::AuthorityResponsePage`] frames
//! ([`send_authority_response_pages`]), but *only* when this session's own
//! peer is a current member of this room's Space
//! ([`hub_room::ScopedSpaceState::is_member`]) and the requested account
//! ever joined it -- so the relay never discloses an unrelated account's
//! authority to a peer with no standing to ask about it, while an account
//! a kick, ban or leave removed (ADR 0055 plan slice S31b) stays
//! verifiable: the prefix its cutoff keeps is still the Space's history.
//! Every other case -- not a member, or this device simply does not hold
//! the authority -- answers [`RoomScopedFrameKind::AuthorityUnavailable`]
//! ([`send_authority_unavailable`]) instead; the requester cannot tell
//! "you may not ask" apart from "I cannot answer", and does not need to.
//! Both answers are must-deliver ([`WriterQueue::enqueue_required`]), never
//! dropped as a live push, exactly like a `WantOps` response.
//!
//! **Validating a response.** [`handle_authority_response_page`]
//! accumulates `AuthorityResponsePage` frames by strictly increasing page
//! index until `last`, exactly as the S11a handshake's own `AuthorityPage`
//! exchange is accumulated, then builds
//! `hub_room::AcceptedRoomAccountAuthority` from the concatenated
//! envelopes -- the *identical* construction (and therefore identical
//! governance-replay, manifest-derivation and commitment validation) the
//! handshake itself uses, minus that handshake's own extra
//! `verify_peer_device_key` binding: that check only binds the *session
//! peer* to its own authority, and a third account's relayed authority
//! needs no such binding (see the ADR's own "Account authority relay"
//! design note). On success, the authority is persisted durably
//! ([`super::ScopedRoomUseCases::persist_peer_account_authority`]) and
//! admission is re-run for this room with no new operations
//! ([`super::ScopedRoomUseCases::admit_batch_from_peer`]): that call's own
//! pooling (`admission.rs`'s module doc) re-evaluates every operation still
//! sitting in the room's shared pending buffer, including whatever was
//! blocked purely on this account's now-resolved authority, without this
//! module needing any dedicated "retry admission" entry point of its own.
//! The re-admission is attributed to this session's own peer, exactly as
//! step 4's ordinary inbound-push admission already is; what it releases
//! from the pending buffer the gossip driver forwards or nudges like any
//! other released operation. An invalid completed response (a forged commitment account --
//! rejected by [`RoomScopedFrameKind::AuthorityResponsePage`]'s own shape
//! validation before this module ever sees it, since every page's
//! `account_id` field must already equal its own `commitment.account_id`
//! -- or envelopes that fail `AcceptedRoomAccountAuthority::new`'s deeper
//! governance/manifest validation) is a protocol violation: nothing is
//! persisted, and the session closes `PROTOCOL`, exactly like a malformed
//! handshake page. A page that does not match a currently outstanding
//! request (wrong account, or a stale/superseded nonce) is silently
//! ignored, the same tolerance [`handle_inbound_frame`]'s own
//! `AttachmentPermitResponse` arm already extends to every unmatched reply.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    bounded::{BoundedBytes, LimitError},
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::RootGovernanceEnvelope,
    ids::{AccountId, DeviceId, IrohEndpointId, RoomId, RoomOperationId, RoomScopeId},
    limits::{
        ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES, ROOM_SCOPED_SESSION_AUTHORITY_RELAY_PAGES,
        ROOM_SCOPED_SESSION_AUTHORITY_REQUESTS_PER_SESSION, ROOM_SCOPED_SESSION_HEADS_PER_PAGE,
        ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH, ROOM_SCOPED_SESSION_OPS_PUSH_BYTES,
        ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS, ROOM_SCOPED_SESSION_WANT_OPERATIONS,
    },
    manifest_authority::ManifestAuthorityCommitment,
    message::MessageType,
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        RoomScopedAttachmentPermitGrant, RoomScopedAttachmentPermitRefusal,
        RoomScopedAttachmentPermitResult, RoomScopedAuthorityEnvelopes,
        RoomScopedAuthorityRequestNonce, RoomScopedAuthorityResponsePage, RoomScopedCloseCode,
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedGossipPushEntry, RoomScopedHeadsDigest,
        RoomScopedHeadsList, RoomScopedObjectBatch, RoomScopedObjectPush, RoomScopedOpsList,
        RoomScopedSessionRole, RoomScopedWantOpsList, derive_room_scoped_gossip_topic,
        derive_room_scoped_heads_digest,
    },
    wire::{RoomScopedAttachmentPermitNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    GenericFrameIoError, ScopedLink, ScopedLinkClosed, ScopedLinkError, ScopedRecvStream,
    ScopedSendStream,
};
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::{RoomScopedAdmissionObject, Store};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

use super::{
    EstablishedScopedSession, ScopedRoomError, admission, authoring, delivery, gossip,
    member_profiles, space_presence, voice_presence,
};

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
/// `retry_after_ms` [`refuse_inbound_member_busy`] issues on a `BUSY` close
/// (gap G14 / owner decisions 12 and 24), bounded well inside the carrier's
/// own `250..=5_000` range. A refused dialer waits at least this long before
/// dialing the refusing device again (see the module doc's "Inbound
/// admission control").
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
/// ADR 0055 plan slice S27c: bound on [`refuse_inbound_member_busy`]
/// waiting, once its `BUSY` close is written, for the refused dialer to
/// finish its own side of the stream -- see that function's own doc for why
/// it waits at all. A dialer's loop ends the moment it reads the close, so
/// this only ever bounds a peer that never does.
const SCOPED_SYNC_BUSY_LINGER_TIMEOUT: Duration = Duration::from_secs(5);
/// Defensive backstop on one `run_scoped_sync_loop` iteration (see that
/// function's own doc). Comfortably above [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`]
/// (which, together with [`SCOPED_SYNC_FRAME_READ_TIMEOUT`], already bounds
/// every branch on its own) so it never fires in ordinary operation; it
/// exists purely so an unanticipated stall ends the session with a typed
/// `Protocol` error at a specific step instead of hanging silently.
const SCOPED_SYNC_LOOP_STEP_TIMEOUT: Duration = Duration::from_secs(90);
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
/// ADR 0055 plan slice M11c: ceiling on gossip control bytes -- announcements,
/// grafts and prunes ([`WriterQueue::enqueue_control`]) -- buffered for
/// [`spawn_frame_writer`]'s task at once, counted apart from every other
/// class. A control frame past it is dropped: the peer's own grafts and
/// anti-entropy recover what it would have told the peer.
const SCOPED_SYNC_CONTROL_QUEUE_BUDGET_BYTES: usize = 64 * 1024;
/// ADR 0055 plan slice S23c2a, owner decision 21: bound on one requester-side
/// [`ScopedSyncHandle::request_attachment_permit`] call awaiting its own
/// `AttachmentPermitResponse`. Generous relative to an ordinary round trip --
/// the provider's own grant decision walks its whole room's scopes to
/// resolve the origin and, on a live check, decrypts every non-deleted
/// message in the channel (`attachment_permit.rs`'s own module doc, step 1
/// and 4) -- while still short enough that a caller trying several peers in
/// turn (S23c2b) does not stall long on one that never answers. Well inside
/// [`SCOPED_SYNC_FRAME_READ_TIMEOUT`], so a provider that is merely slow
/// still has room to answer before this side's own read loop would time out
/// for an unrelated reason.
pub(super) const SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// ADR 0055 plan slice S23c2a: hard ceiling on how many attachment-permit
/// requests one session will hold answers pending for at once. Twice
/// [`hub_core::channel_message_payload::CHANNEL_MESSAGE_ATTACHMENT_REFS`]
/// (8) -- generous enough that a caller fetching every attachment off one
/// richly-attached message from the same peer concurrently never trips it,
/// while still bounded: nothing here lets a caller (or a bug) grow this
/// session's own pending-reply table without limit. A request past this
/// bound is refused locally, before anything is even sent to the peer --
/// see [`ScopedAttachmentPermitRequestError::TooManyOutstanding`].
pub(super) const SCOPED_SYNC_MAX_OUTSTANDING_ATTACHMENT_PERMIT_REQUESTS: usize = 16;
/// Capacity of the channel [`ScopedSyncHandle::request_attachment_permit`]
/// sends its own commands into. Sized to
/// [`SCOPED_SYNC_MAX_OUTSTANDING_ATTACHMENT_PERMIT_REQUESTS`]: a
/// well-behaved caller never has more requests in flight than this session
/// will ever admit into its own pending table at once, so the channel
/// itself never needs to make a well-behaved caller's `send` wait for room;
/// the pending-table bound above, not this capacity, is what actually
/// refuses an excess request.
const SCOPED_SYNC_ATTACHMENT_PERMIT_COMMAND_CAPACITY: usize =
    SCOPED_SYNC_MAX_OUTSTANDING_ATTACHMENT_PERMIT_REQUESTS;
/// ADR 0055 plan slice S27a: bound on how many times one session will ask
/// its own peer for one author account's authority (module doc "Account
/// authority relay") before giving up on that account for this session's
/// own lifetime -- a refusal or a retry-interval timeout each count as one
/// attempt. Small: another connected session may hold the account's
/// authority even when this one's own peer does not (owner decision 24's
/// bounded fan-out means a device can have several sessions open at once),
/// so this bound only ever stops one session from asking the *same* peer
/// the *same* question forever, never the room's overall chance of
/// eventually resolving it.
pub(super) const SCOPED_SYNC_MAX_AUTHORITY_REQUEST_ATTEMPTS: u32 = 3;
/// Plan slice P1: how many operation ids one session remembers its peer
/// showing it holds ([`PeerKnowledge`]) -- about a hundred seconds of a busy
/// channel.
const SCOPED_SYNC_PEER_HELD_CAPACITY: usize = 1_024;
/// ADR 0055 plan slice S37d: how many operation ids one session remembers
/// sending its peer in `WantOps` answers ([`PeerKnowledge::note_sent`]), so a
/// peer pulling a long history is sent each part once: a Space's scope folds
/// at most `hub_room::MAX_SCOPED_LOG_ACTIONS` operations.
const SCOPED_SYNC_PEER_SENT_CAPACITY: usize = 16_384;
/// ADR 0055 plan slice S37d: the most operations one `WantOps` answer sends
/// ([`serve_want_ops`]), two full `OpsPush` frames -- far inside the writer
/// queue's hard ceiling however large each operation is.
const SCOPED_SYNC_WANT_ANSWER_OPERATIONS: usize = 2 * ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS;
/// ADR 0055 plan slice S37d: how many of a scope's operations one `WantOps`
/// answer reads one by one before it reads the scope's whole history
/// instead ([`serve_want_ops`]).
const SCOPED_SYNC_WANT_POINT_READS: usize = 256;
/// ADR 0055 plan slice S37d: how long a head this side asked its peer for
/// holds back the scopes resting on its scope ([`PeerKnowledge::pull_blocked`])
/// -- one anti-entropy interval, after which the next round asks again.
const SCOPED_SYNC_WANT_PATIENCE: Duration = SCOPED_SYNC_ANTI_ENTROPY_INTERVAL;
/// ADR 0055 plan slice S37d: the most heads pages one session keeps parked
/// ([`PeerKnowledge::park`]).
const SCOPED_SYNC_MAX_PARKED_HEADS: usize = 1_024;
/// ADR 0055 plan slice S37d: the most heads one session keeps of what it asked
/// its peer for in all ([`PeerKnowledge::note_wanted`]), and of each scope the
/// peer showed, in as many scopes ([`PeerKnowledge::note_scope_heads`]).
const SCOPED_SYNC_MAX_TRACKED_HEADS: usize = 1_024;
/// Plan slice P1: how long after this side sends its peer a heads digest of
/// a topic the peer's heads of that topic count as the digest exchange's
/// answer rather than a nudge ([`PeerKnowledge::unprompted_heads`]).
const SCOPED_SYNC_DIGEST_ANSWER_WINDOW: Duration = Duration::from_secs(10);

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
    /// other than a clean `DONE` -- including the `BUSY` close a peer's
    /// inbound cap refuses this side with (see [`Self::busy_retry_after`]).
    #[error("scoped sync session peer closed with code {code} (retry_after_ms {retry_after_ms:?})")]
    ClosedByPeer {
        code: u16,
        retry_after_ms: Option<u32>,
    },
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

impl ScopedSyncError {
    /// ADR 0055 plan slice S27c: how long the peer's `BUSY` close asked this
    /// side to wait before dialing it again -- `Some` only for a
    /// [`Self::ClosedByPeer`] carrying the `BUSY` code, whose
    /// `retry_after_ms` the carrier itself bounds to `250..=5_000`. See the
    /// module doc's "Inbound admission control".
    pub(super) fn busy_retry_after(&self) -> Option<Duration> {
        match self {
            Self::ClosedByPeer {
                code,
                retry_after_ms: Some(retry_after_ms),
            } if *code == RoomScopedCloseCode::BUSY.code() => {
                Some(Duration::from_millis(u64::from(*retry_after_ms)))
            }
            _ => None,
        }
    }

    /// Plan slice S37f: whether the peer closed the session `UNAUTHORIZED`
    /// -- a device of an account the Space removed, served its removal
    /// notice, or refused one.
    pub(super) fn closed_unauthorized(&self) -> bool {
        matches!(
            self,
            Self::ClosedByPeer { code, .. } if *code == RoomScopedCloseCode::UNAUTHORIZED.code()
        )
    }
}

/// ADR 0055 plan slice S23c2a, owner decision 21: what a successful
/// [`ScopedSyncHandle::request_attachment_permit`] hands its caller --
/// enough to issue the later Blob GET (S23c2b does the fetching itself):
/// the wire grant's own hash and size
/// ([`hub_core::room_scoped_session::RoomScopedAttachmentPermitGrant`]),
/// plus the provider's own endpoint. `provider_endpoint_id` is never a
/// separate lookup: it is exactly the endpoint this session's own S11a
/// handshake already authenticated its peer as -- the same
/// `peer_endpoint_id` [`serve_attachment_permit_request`]'s provider side
/// binds a granted permit to
/// (`hub_net::ScopedAttachmentPermitAuthority::requester_endpoint_id`) --
/// so this can never name a different endpoint than the one the permit is
/// actually redeemable against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentPermitGrant {
    pub grant: RoomScopedAttachmentPermitGrant,
    pub provider_endpoint_id: IrohEndpointId,
}

/// ADR 0055 plan slice S23c2a: every way a requester-side
/// [`ScopedSyncHandle::request_attachment_permit`] call can end without a
/// grant. [`Self::Refused`] carries the provider's own typed reason
/// verbatim (`attachment_permit.rs`'s own four grant conditions); every
/// other variant is local to this side -- the provider never sent, or
/// never had the chance to send, an answer at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedAttachmentPermitRequestError {
    /// The provider answered with a typed refusal.
    #[error("the provider refused the attachment permit: {0:?}")]
    Refused(RoomScopedAttachmentPermitRefusal),
    /// No live scoped sync session with the requested peer exists in this
    /// room right now. `session_runtime.rs`'s own
    /// `ScopedRoomSessionRuntime::request_attachment_permit` resolves this
    /// case itself, before ever touching a session -- kept here too so a
    /// caller driving a [`ScopedSyncHandle`] directly (this module's own
    /// tests) has the identical typed reason available, for a session that
    /// simply never existed rather than one that ended.
    #[error("no live scoped sync session with that peer")]
    NoLiveSession,
    /// [`SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`] elapsed with no
    /// answer.
    #[error("the attachment permit request timed out")]
    TimedOut,
    /// [`SCOPED_SYNC_MAX_OUTSTANDING_ATTACHMENT_PERMIT_REQUESTS`] were
    /// already pending on this session; refused locally, before this
    /// request was ever sent to the peer.
    #[error("too many attachment permit requests are already outstanding on this session")]
    TooManyOutstanding,
    /// This session ended (for any reason) before answering -- including
    /// while this exact request was still pending, in which case the
    /// loop's own shutdown resolves it promptly rather than leaving it to
    /// this call's own [`Self::TimedOut`] bound (see the module doc's new
    /// "Attachment permit requests" section).
    #[error("the scoped sync session ended before answering the attachment permit request")]
    SessionEnded,
}

/// The channel [`ScopedSyncHandle::request_attachment_permit`] (via
/// [`send_attachment_permit_request`]) replies on: `Ok` carries the raw
/// wire result exactly as the provider sent it (translated to a
/// [`ScopedAttachmentPermitGrant`] or
/// [`ScopedAttachmentPermitRequestError::Refused`] by the caller), `Err` a
/// reason the loop itself decided locally, before ever consulting the wire
/// (today, only [`ScopedAttachmentPermitRequestError::TooManyOutstanding`]).
type AttachmentPermitReply =
    oneshot::Sender<Result<RoomScopedAttachmentPermitResult, ScopedAttachmentPermitRequestError>>;

/// One command sent from [`ScopedSyncHandle::request_attachment_permit`] (or
/// [`AttachmentPermitRequester::request`]) into this exact session's own
/// loop -- ADR 0055 plan slice S23c2a. Never constructed or matched outside
/// this module: `session_runtime.rs` reaches a session's own request
/// channel only through the cloneable [`AttachmentPermitRequester`], never
/// by naming this type.
enum AttachmentPermitCommand {
    /// Send a fresh `AttachmentPermitRequest` for `origin_operation_id`,
    /// correlated by `nonce` (requester-generated, per
    /// [`RoomScopedAttachmentPermitNonce`]'s own doc), and register `reply`
    /// to receive the matching `AttachmentPermitResponse`.
    Request {
        origin_operation_id: RoomOperationId,
        nonce: RoomScopedAttachmentPermitNonce,
        reply: AttachmentPermitReply,
    },
    /// The caller waiting on `nonce` gave up
    /// ([`SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`] elapsed):
    /// best-effort removes its now-unwanted entry from the loop's own
    /// pending table, so
    /// [`SCOPED_SYNC_MAX_OUTSTANDING_ATTACHMENT_PERMIT_REQUESTS`] frees
    /// this slot immediately rather than only once a (now-unwanted)
    /// response eventually arrives or the session itself ends.
    Cancel {
        nonce: RoomScopedAttachmentPermitNonce,
    },
}

/// A cheap, cloneable capability to send an attachment-permit request into
/// one specific live session's own loop -- ADR 0055 plan slice S23c2a.
/// [`ScopedSyncHandle`] itself is not `Clone` (it uniquely owns the
/// session's [`tokio::task::JoinHandle`]/[`CancellationToken`]), so
/// `session_runtime.rs`'s own runtime loop -- which must forward a
/// caller's request without blocking its own reconciliation loop on the
/// up-to-[`SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`] round trip --
/// clones one of these out of the session's own tracked entry and moves it
/// into its own spawned forwarding task, rather than trying to move or
/// borrow the handle itself out of the map that still owns it.
#[derive(Clone)]
pub(super) struct AttachmentPermitRequester {
    commands: mpsc::Sender<AttachmentPermitCommand>,
    provider_endpoint_id: IrohEndpointId,
}

impl AttachmentPermitRequester {
    /// See [`ScopedSyncHandle::request_attachment_permit`]; identical
    /// behaviour, reached through a clone of the session's own request
    /// channel instead of the handle itself.
    pub(super) async fn request(
        &self,
        origin_operation_id: RoomOperationId,
    ) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
        send_attachment_permit_request(
            &self.commands,
            self.provider_endpoint_id,
            origin_operation_id,
        )
        .await
    }
}

/// Sends one `AttachmentPermitRequest` on the session `commands` belongs to
/// and awaits its matching `AttachmentPermitResponse`, bounded by
/// [`SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`] -- the shared
/// implementation behind [`ScopedSyncHandle::request_attachment_permit`]
/// and [`AttachmentPermitRequester::request`]. Generates this request's own
/// nonce itself: the requester is exactly who owner decision 21 makes
/// responsible for it (see [`RoomScopedAttachmentPermitNonce`]'s own doc),
/// and nothing above this function has any other use for one. On a
/// timeout, best-effort sends [`AttachmentPermitCommand::Cancel`] so the
/// loop's own pending table frees this slot promptly rather than only once
/// the session itself eventually ends; a failure to deliver that cancel
/// (the loop is already gone) is not itself reported, since
/// [`ScopedAttachmentPermitRequestError::TimedOut`] already tells the
/// caller everything it needs to know.
async fn send_attachment_permit_request(
    commands: &mpsc::Sender<AttachmentPermitCommand>,
    provider_endpoint_id: IrohEndpointId,
    origin_operation_id: RoomOperationId,
) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
    // `OsEntropy` failing at all is exceedingly rare (an unavailable OS RNG
    // source) and, like every other nonce/key generation call site in this
    // crate family, is treated as a typed-but-unspecific local failure
    // rather than a panic; `SessionEnded` is the closest fit among this
    // enum's own variants for "this call cannot proceed for a local reason
    // that has nothing to do with the peer's own answer."
    let mut nonce_bytes = [0_u8; 32];
    OsEntropy
        .fill(&mut nonce_bytes)
        .map_err(|_entropy_error| ScopedAttachmentPermitRequestError::SessionEnded)?;
    let nonce = RoomScopedAttachmentPermitNonce::from_bytes(nonce_bytes);

    let (reply, reply_rx) = oneshot::channel();
    commands
        .send(AttachmentPermitCommand::Request {
            origin_operation_id,
            nonce,
            reply,
        })
        .await
        .map_err(|_send_error| ScopedAttachmentPermitRequestError::SessionEnded)?;

    match tokio::time::timeout(SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT, reply_rx).await {
        Ok(Ok(Ok(RoomScopedAttachmentPermitResult::Granted(grant)))) => {
            Ok(ScopedAttachmentPermitGrant {
                grant,
                provider_endpoint_id,
            })
        }
        Ok(Ok(Ok(RoomScopedAttachmentPermitResult::Refused(refusal)))) => {
            Err(ScopedAttachmentPermitRequestError::Refused(refusal))
        }
        Ok(Ok(Err(local_error))) => Err(local_error),
        Ok(Err(_recv_error)) => Err(ScopedAttachmentPermitRequestError::SessionEnded),
        Err(_elapsed) => {
            let _ = commands
                .send(AttachmentPermitCommand::Cancel { nonce })
                .await;
            Err(ScopedAttachmentPermitRequestError::TimedOut)
        }
    }
}

/// A running sync session's handle (see the module doc's "Session
/// shutdown"). Dropping this without calling [`Self::stop`] leaves the
/// session running detached; callers that need a clean shutdown call
/// `stop`.
#[derive(Debug)]
pub struct ScopedSyncHandle {
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<Result<(), ScopedSyncError>>,
    /// ADR 0055 plan slice S23c2a: this session's own attachment-permit
    /// request channel -- see [`Self::request_attachment_permit`] and
    /// [`Self::attachment_permit_requester`].
    permit_requests: mpsc::Sender<AttachmentPermitCommand>,
    /// ADR 0055 plan slice S37d: the device, and its generation, the S11a
    /// handshake authenticated as this session's peer -- see
    /// [`Self::peer_device_id`].
    peer_device: (DeviceId, u32),
    /// This session's own authenticated peer endpoint, computed once here
    /// from the same [`hub_net::ScopedLink::remote`] call
    /// `run_scoped_sync_loop_body`'s own identically-named local derives
    /// from, so a granted permit's own
    /// [`ScopedAttachmentPermitGrant::provider_endpoint_id`] can never
    /// disagree with what this session actually authenticated.
    peer_endpoint_id: IrohEndpointId,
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

    /// ADR 0055 plan slice S23c2a, owner decision 21: sends an
    /// `AttachmentPermitRequest` for `origin_operation_id` on this live
    /// session and awaits the matching grant or refusal -- see
    /// [`send_attachment_permit_request`] for the correlation, timeout and
    /// cleanup this performs. The direct entry point this module's own
    /// tests drive a session with; `session_runtime.rs`'s own
    /// runtime-forwarded callers use [`Self::attachment_permit_requester`]
    /// instead, since they cannot hold (or clone) this handle itself across
    /// their own spawned forwarding task. Test-only for exactly that
    /// reason: production never holds a `ScopedSyncHandle` across the task
    /// that waits, so only this module's tests call it directly.
    #[cfg(test)]
    pub(super) async fn request_attachment_permit(
        &self,
        origin_operation_id: RoomOperationId,
    ) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
        send_attachment_permit_request(
            &self.permit_requests,
            self.peer_endpoint_id,
            origin_operation_id,
        )
        .await
    }

    /// ADR 0055 plan slice S37d: the peer's device, which tells the session
    /// runtime's same-pair double-dial rule the two ends of a session with
    /// another device of the local account apart.
    pub(super) fn peer_device_id(&self) -> DeviceId {
        self.peer_device.0
    }

    /// ADR 0055 plan slice S37d: the peer device's generation, which the
    /// session runtime checks is still active.
    pub(super) fn peer_device_generation(&self) -> u32 {
        self.peer_device.1
    }

    /// A cheap, cloneable [`AttachmentPermitRequester`] onto this exact
    /// session -- see that type's own doc for why `session_runtime.rs`
    /// needs this rather than the handle itself.
    pub(super) fn attachment_permit_requester(&self) -> AttachmentPermitRequester {
        AttachmentPermitRequester {
            commands: self.permit_requests.clone(),
            provider_endpoint_id: self.peer_endpoint_id,
        }
    }
}

/// Spawns the sync loop for one already-established session (see the module
/// doc). `link` must be the same link `session`'s handshake ran over; this
/// opens (or accepts) a *second* bidirectional stream on it. `device` --
/// ADR 0055 plan slice S23c2a -- is this session's own copy of the runtime's
/// `Arc<DeviceKeyBundle>` (`DeviceKeyBundle` has no `Clone`, so every
/// session sharing one device shares the same `Arc`): threaded all the way
/// down to [`serve_attachment_permit_request`], whose own doc explains what
/// it is for.
#[must_use]
pub fn spawn_scoped_sync(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
    device: Arc<DeviceKeyBundle>,
) -> ScopedSyncHandle {
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    // ADR 0055 plan slice S23c2a: this session's own authenticated peer
    // endpoint, resolved here -- before the link is moved into the spawned
    // task below -- so it is available on the returned handle immediately,
    // for `ScopedAttachmentPermitGrant::provider_endpoint_id`, without
    // waiting for the loop itself to start. Pure and cheap (reads the
    // link's already-established identity; no I/O), and always equal to
    // `run_scoped_sync_loop_body`'s own identically-derived local -- see
    // `ScopedSyncHandle::peer_endpoint_id`'s own doc.
    let peer_endpoint_id = link.remote().endpoint_id();
    let peer_device = (session.peer_device_id, session.peer_device_generation);
    let (permit_tx, permit_rx) = mpsc::channel(SCOPED_SYNC_ATTACHMENT_PERMIT_COMMAND_CAPACITY);
    let task = tokio::spawn(async move {
        establish_and_drive(app, link, session, task_cancel, device, permit_rx).await
    });
    ScopedSyncHandle {
        cancel,
        task,
        permit_requests: permit_tx,
        peer_endpoint_id,
        peer_device,
    }
}

async fn establish_and_drive(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
    cancel: CancellationToken,
    device: Arc<DeviceKeyBundle>,
    permit_commands: mpsc::Receiver<AttachmentPermitCommand>,
) -> Result<(), ScopedSyncError> {
    let (send, recv) = establish_sync_stream(&link, &session).await?;
    run_scoped_sync_loop(
        &app,
        session.room_id,
        session.peer_account_id,
        send,
        recv,
        &link,
        &cancel,
        &device,
        permit_commands,
    )
    .await
}

/// Establishes this module's own second bidirectional stream over an
/// already-completed S11a handshake (see the module doc's "The protocol
/// loop"): the initiator opens it and the responder accepts it, with no
/// admission step of its own (see the module doc's "Inbound admission
/// control"). `pub(super)` so [`super::join`] (S11b2) can run its own
/// join-exchange frames over this exact stream before either side ever calls
/// [`run_scoped_sync_loop`]: the join exchange and the ordinary sync loop
/// share one stream, never a fresh one, so a joined invitee's session
/// really does continue "without reconnecting".
pub(super) async fn establish_sync_stream(
    link: &Arc<dyn ScopedLink>,
    session: &EstablishedScopedSession,
) -> Result<(ScopedSendStream, ScopedRecvStream), ScopedSyncError> {
    if session.local_role == RoomScopedSessionRole::RESPONDER {
        timeout_link(link.accept_bi()).await
    } else {
        timeout_link(link.open_bi()).await
    }
}

/// Spawns the ordinary sync loop ([`run_scoped_sync_loop`]) over a stream
/// [`establish_sync_stream`] already established -- used after a successful
/// S11b2 join exchange over that same stream by
/// [`super::join::establish_and_join_scoped_session`] and the join-link
/// paths beside it. `pub(super)` for the same reason as
/// `establish_sync_stream`. `device` -- ADR 0055 plan slice S23c2a -- is
/// [`spawn_scoped_sync`]'s own, for the same purpose; `peer_device` the
/// device the handshake authenticated as the peer (ADR 0055 plan slice S37d,
/// [`ScopedSyncHandle::peer_device_id`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_from_established_stream(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer_device: (DeviceId, u32),
    send: ScopedSendStream,
    recv: ScopedRecvStream,
    device: Arc<DeviceKeyBundle>,
) -> ScopedSyncHandle {
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    // See `spawn_scoped_sync`'s own identical computation for why this is
    // resolved here rather than only inside the loop.
    let peer_endpoint_id = link.remote().endpoint_id();
    let (permit_tx, permit_rx) = mpsc::channel(SCOPED_SYNC_ATTACHMENT_PERMIT_COMMAND_CAPACITY);
    let task = tokio::spawn(async move {
        run_scoped_sync_loop(
            &app,
            room_id,
            peer_account_id,
            send,
            recv,
            &link,
            &task_cancel,
            &device,
            permit_rx,
        )
        .await
    });
    ScopedSyncHandle {
        cancel,
        task,
        permit_requests: permit_tx,
        peer_endpoint_id,
        peer_device,
    }
}

/// Refuses an ordinary member over this room's inbound fan-out cap (ADR
/// 0055 plan slices S27 and S27c, owner decision 24:
/// `super::session_runtime::ScopedSessionFanout::inbound_limit_per_room`).
/// Accepts this module's own second bidirectional stream -- the peer, per
/// [`establish_sync_stream`]'s `INITIATOR` branch, already opens it right
/// after the S11a handshake regardless of what this side is about to decide
/// -- and writes a `BUSY` close carrying [`SCOPED_SYNC_BUSY_RETRY_AFTER_MS`]
/// on it.
///
/// Then it waits, bounded by [`SCOPED_SYNC_BUSY_LINGER_TIMEOUT`], for the
/// dialer to finish its own side of the stream, draining whatever the
/// dialer's loop already sent. Tearing the stream down at once could fail
/// one of the dialer's own writes before its loop reads the close, ending
/// its session with a write error instead of [`ScopedSyncError::ClosedByPeer`]
/// -- and the dialer's runtime honors `retry_after_ms` only from the latter
/// (see the module doc's "Inbound admission control").
///
/// Called from `session_runtime.rs`'s own `run_inbound_accept`, *before*
/// [`super::establish_and_join_scoped_session`] ever runs -- so this
/// function itself needs no visibility classification of its own: an
/// `Invitee` join or a join-link `Requester` exchange, neither ever refused
/// by this cap, simply never reaches this call at all. Best-effort, exactly
/// like every other close this module ever writes: a failure to get the
/// close frame onto the wire is reported to the caller (for logging only)
/// but never changes the outcome -- the session was already refused the
/// moment this function decided not to admit it.
pub(super) async fn refuse_inbound_member_busy(
    link: &Arc<dyn ScopedLink>,
) -> Result<(), ScopedSyncError> {
    refuse_inbound(
        link,
        RoomScopedCloseCode::BUSY,
        Some(SCOPED_SYNC_BUSY_RETRY_AFTER_MS),
    )
    .await
}

/// ADR 0055 plan slice S37c: refuses an inbound session of a Space the local
/// account's directory hides with an `UNAUTHORIZED` close, the way
/// [`refuse_inbound_member_busy`] refuses one over the cap, so its dialer
/// backs off rather than redialing at once.
pub(super) async fn refuse_inbound_unauthorized(
    link: &Arc<dyn ScopedLink>,
) -> Result<(), ScopedSyncError> {
    refuse_inbound(link, RoomScopedCloseCode::UNAUTHORIZED, None).await
}

/// Accepts the dialer's sync stream, writes the close `code`, and lingers
/// while the dialer reads it (see [`refuse_inbound_member_busy`]).
async fn refuse_inbound(
    link: &Arc<dyn ScopedLink>,
    code: RoomScopedCloseCode,
    retry_after_ms: Option<u32>,
) -> Result<(), ScopedSyncError> {
    let (mut send, mut recv) = timeout_link(link.accept_bi()).await?;
    write_close(
        &mut send,
        code,
        retry_after_ms,
        SCOPED_SYNC_FRAME_WRITE_TIMEOUT,
    )
    .await?;
    drop(send);
    // Neither how much this drains nor why it stops matters: the close is
    // already written, and every way this ends leaves the refusal exactly
    // as decided.
    let _ = tokio::time::timeout(
        SCOPED_SYNC_BUSY_LINGER_TIMEOUT,
        tokio::io::copy(&mut recv, &mut tokio::io::sink()),
    )
    .await;
    Ok(())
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
/// raw stream read itself -- against the anti-entropy interval and the
/// session's other events inside one `select!`. That distinction matters:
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
/// charged against one of its byte counters -- the shared
/// `outstanding_bytes`, or `control_bytes` for a gossip control frame (ADR
/// 0055 plan slice M11c) -- charged back off that same counter by that same
/// exact number once the writer task has written it (or given up trying),
/// so neither counter ever drifts. A close frame's own `encoded_len` is
/// always `0`: [`WriterQueue::enqueue_close`] bypasses every budget
/// outright, so it never charges anything in the first place.
pub(super) struct QueuedFrame {
    pub(super) frame: RoomScopedFrame,
    encoded_len: usize,
    /// Charged to `control_bytes` rather than `outstanding_bytes`.
    control: bool,
}

/// Feeds [`spawn_frame_writer`]'s dedicated task and tracks exactly how
/// many bytes are enqueued but not yet written (ADR 0055 plan slice S26) --
/// see the module doc's "Writer task: the loop never stops reading while it
/// writes" for why this exists and how its enqueue methods differ.
/// [`run_scoped_sync_loop`] owns the one instance for a session's whole
/// lifetime, lending it out by reference to
/// [`run_scoped_sync_loop_body`] and everything that call tree enqueues
/// through, so its own post-loop close-frame step can still reach it
/// after that call returns. The room's gossip driver (ADR 0055 plan slice
/// M11c) holds it only as a [`WeakWriterQueue`].
pub(super) struct WriterQueue {
    frames: mpsc::UnboundedSender<QueuedFrame>,
    outstanding_bytes: Arc<AtomicUsize>,
    /// ADR 0055 plan slice M11c: gossip control bytes enqueued but not yet
    /// written ([`Self::enqueue_control`]), counted apart from every other
    /// class.
    control_bytes: Arc<AtomicUsize>,
}

impl WriterQueue {
    /// A `WriterQueue` with nothing behind it but a plain channel -- no
    /// [`spawn_frame_writer`] task, no session at all -- so `sync_tests`
    /// can call a `queue`-taking function directly and inspect exactly
    /// which frames it enqueued via the returned receiver, without paying
    /// for a real writer task or network link.
    #[cfg(test)]
    pub(super) fn new_for_test() -> (Self, mpsc::UnboundedReceiver<QueuedFrame>) {
        let (frames, receiver) = mpsc::unbounded_channel();
        (
            Self {
                frames,
                outstanding_bytes: Arc::new(AtomicUsize::new(0)),
                control_bytes: Arc::new(AtomicUsize::new(0)),
            },
            receiver,
        )
    }

    fn encode(frame: RoomScopedFrame) -> Result<QueuedFrame, ScopedSyncError> {
        let encoded_len = encode_canonical_body(&frame)?.len();
        Ok(QueuedFrame {
            frame,
            encoded_len,
            control: false,
        })
    }

    /// Reserves `len` more bytes on `counter` against `budget`, atomically
    /// -- a compare-and-swap loop over the counter, not merely a
    /// load-then-add: [`spawn_frame_writer`]'s own concurrent `fetch_sub`
    /// as it drains the queue must never race this into an incorrect
    /// admission. `true` and the reservation is made; `false` and nothing
    /// changed. `.then(...)`, not `.then_some(...)`: the latter evaluates
    /// its argument unconditionally, and `current + len` (unlike the
    /// `saturating_add` used for the comparison itself) must never run when
    /// the budget check already failed.
    fn reserve(counter: &AtomicUsize, len: usize, budget: usize) -> bool {
        counter
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current.saturating_add(len) <= budget).then(|| current + len)
            })
            .is_ok()
    }

    /// Enqueues a droppable live push (module doc "Writer task"): silently
    /// dropped, never blocking and never growing past
    /// [`SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES`], if the peer is already
    /// behind enough that adding it would cross that budget. Returns
    /// whether it was actually enqueued, so the gossip driver (ADR 0055 plan
    /// slice M11c) announces what it could not push.
    pub(super) fn enqueue_live(&self, frame: RoomScopedFrame) -> Result<bool, ScopedSyncError> {
        let queued = Self::encode(frame)?;
        let budget = SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES;
        if !Self::reserve(&self.outstanding_bytes, queued.encoded_len, budget) {
            return Ok(false);
        }
        // The writer task is the only other holder of this channel's
        // receiver; a `send` failure here means it has already ended (its
        // own failure, if any, already on its way to `run_scoped_sync_loop`
        // over `failure_tx`), so there is nothing new for this call to
        // report -- the loop's own `select!` finds out independently.
        let _ = self.frames.send(queued);
        #[cfg(test)]
        observe_backlog(&self.outstanding_bytes, &self.control_bytes);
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
        let budget = SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES;
        if !Self::reserve(&self.outstanding_bytes, queued.encoded_len, budget) {
            return Err(ScopedSyncError::QueueLimitExceeded);
        }
        let _ = self.frames.send(queued);
        #[cfg(test)]
        observe_backlog(&self.outstanding_bytes, &self.control_bytes);
        Ok(())
    }

    /// ADR 0055 plan slice M11c: enqueues a gossip control frame -- an
    /// announcement, a graft, a prune, or the heads a nudge after a pull
    /// carries (plan slice M11d) -- on its own class (module doc "Writer
    /// task"): dropped like a live push once
    /// [`SCOPED_SYNC_CONTROL_QUEUE_BUDGET_BYTES`] of control frames already
    /// wait, and counted apart from every other class, so a backlog of live
    /// pushes never gets one dropped. Returns whether it was enqueued.
    pub(super) fn enqueue_control(&self, frame: RoomScopedFrame) -> Result<bool, ScopedSyncError> {
        let mut queued = Self::encode(frame)?;
        let budget = SCOPED_SYNC_CONTROL_QUEUE_BUDGET_BYTES;
        if !Self::reserve(&self.control_bytes, queued.encoded_len, budget) {
            return Ok(false);
        }
        queued.control = true;
        let _ = self.frames.send(queued);
        #[cfg(test)]
        observe_backlog(&self.outstanding_bytes, &self.control_bytes);
        Ok(true)
    }

    /// ADR 0055 plan slice M11d: whether every control frame enqueued so far
    /// has been written -- what tells the gossip driver a peer whose control
    /// frames were dropped has caught up after all.
    pub(super) fn is_control_drained(&self) -> bool {
        self.control_bytes.load(Ordering::Acquire) == 0
    }

    /// ADR 0055 plan slice M11d: whether every frame enqueued so far, of any
    /// class, has been written -- what returns a peer the gossip driver took
    /// out of its topics for being slow.
    pub(super) fn is_drained(&self) -> bool {
        self.is_control_drained() && self.outstanding_bytes.load(Ordering::Acquire) == 0
    }

    /// Test-only: what [`spawn_frame_writer`]'s task does with `queued`,
    /// minus the stream -- its charge comes off its class's counter, as once
    /// it is written -- for a test standing in for that task over a queue
    /// from [`Self::new_for_test`]. Returns the frame.
    #[cfg(test)]
    pub(super) fn written_for_test(&self, queued: QueuedFrame) -> RoomScopedFrame {
        let charged = if queued.control {
            &self.control_bytes
        } else {
            &self.outstanding_bytes
        };
        charged.fetch_sub(queued.encoded_len, Ordering::AcqRel);
        queued.frame
    }

    /// ADR 0055 plan slice M11c: this queue as the room's gossip driver holds
    /// it, without keeping the writer task alive.
    pub(super) fn downgrade(&self) -> WeakWriterQueue {
        WeakWriterQueue {
            frames: self.frames.downgrade(),
            outstanding_bytes: Arc::clone(&self.outstanding_bytes),
            control_bytes: Arc::clone(&self.control_bytes),
        }
    }

    /// Enqueues a close frame, this session's own last, bypassing every
    /// budget above (module doc "Writer task"): fixed, small, and every
    /// shutdown path needs it to actually reach the writer task regardless
    /// of how full the queue already is. Best-effort, like every close
    /// write this module has ever made: a failure here only means the
    /// writer task has already ended on its own, nothing new to report.
    /// Never carries a `retry_after_ms`: only a `BUSY` close does, and this
    /// loop never sends one (see the module doc's "Inbound admission
    /// control").
    fn enqueue_close(&self, code: RoomScopedCloseCode) {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::Close {
                code,
                retry_after_ms: None,
            },
        };
        let _ = self.frames.send(QueuedFrame {
            frame,
            encoded_len: 0,
            control: false,
        });
    }
}

/// ADR 0055 plan slice M11c: a [`WriterQueue`] held without keeping its
/// session's writer task alive -- what a session registers with its room's
/// gossip driver. Once the session drops its own queue, the writer task
/// drains and ends, and [`Self::upgrade`] fails from then on. Cloning it
/// keeps nothing alive either, so the presence book's pending sends (plan
/// slice S44e) hold these and upgrade each only as they enqueue.
#[derive(Clone)]
pub(super) struct WeakWriterQueue {
    frames: mpsc::WeakUnboundedSender<QueuedFrame>,
    outstanding_bytes: Arc<AtomicUsize>,
    control_bytes: Arc<AtomicUsize>,
}

impl WeakWriterQueue {
    /// The queue, while its session still holds it.
    pub(super) fn upgrade(&self) -> Option<WriterQueue> {
        Some(WriterQueue {
            frames: self.frames.upgrade()?,
            outstanding_bytes: Arc::clone(&self.outstanding_bytes),
            control_bytes: Arc::clone(&self.control_bytes),
        })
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
    control_bytes: Arc<AtomicUsize>,
    failure_tx: mpsc::UnboundedSender<ScopedSyncError>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(queued) = queue_rx.recv().await {
            let result =
                write_frame(&mut send, &queued.frame, SCOPED_SYNC_FRAME_WRITE_TIMEOUT).await;
            #[cfg(test)]
            count_written(&queued.frame.kind, result.is_ok());
            let charged = if queued.control {
                &control_bytes
            } else {
                &outstanding_bytes
            };
            charged.fetch_sub(queued.encoded_len, Ordering::AcqRel);
            #[cfg(test)]
            observe_backlog(&outstanding_bytes, &control_bytes);
            if let Err(error) = result {
                let _ = failure_tx.send(error);
                return;
            }
        }
    })
}

/// Test-only (ADR 0055 plan slice M11g): tells the B1 writer-queue watch
/// ([`super::metrics::observe_writer_backlog`]) the backlog of the queue
/// whose counters these are, and whether its live and must-deliver bytes
/// exceed [`SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES`].
#[cfg(test)]
fn observe_backlog(outstanding_bytes: &Arc<AtomicUsize>, control_bytes: &AtomicUsize) {
    let outstanding = outstanding_bytes.load(Ordering::Acquire);
    super::metrics::observe_writer_backlog(
        Arc::as_ptr(outstanding_bytes).addr(),
        outstanding + control_bytes.load(Ordering::Acquire),
        outstanding > SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES,
    );
}

/// Test-only (ADR 0055 plan slice M11e): the frames every writer task on
/// this thread has written, by kind, since the last [`take_written_frames`].
/// A paused-clock test runs every task it spawns on its own thread, so this
/// counts exactly that test's sessions, every device of it included.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct WrittenFrames {
    pub(super) total: u64,
    pub(super) heads: u64,
    pub(super) digests: u64,
    /// Of `digests`, those with `request` set.
    pub(super) digest_requests: u64,
    /// Plan slice M07e1: `OpsAdmitted` frames.
    pub(super) ops_admitted: u64,
    /// Plan slices S44e and S45b: `PresenceState`, `PresenceRequest` and
    /// `Typing` frames.
    pub(super) presence: u64,
}

#[cfg(test)]
thread_local! {
    static WRITTEN_FRAMES: std::cell::Cell<WrittenFrames> =
        std::cell::Cell::new(WrittenFrames::default());
}

/// Test-only: counts one frame of `kind` a writer task wrote, when `written`.
#[cfg(test)]
fn count_written(kind: &RoomScopedFrameKind, written: bool) {
    if !written {
        return;
    }
    let mut frames = WRITTEN_FRAMES.get();
    frames.total += 1;
    match kind {
        RoomScopedFrameKind::Heads { .. } => frames.heads += 1,
        RoomScopedFrameKind::HeadsDigest { request, .. } => {
            frames.digests += 1;
            frames.digest_requests += u64::from(*request);
        }
        RoomScopedFrameKind::OpsAdmitted { .. } => frames.ops_admitted += 1,
        RoomScopedFrameKind::PresenceState { .. }
        | RoomScopedFrameKind::PresenceRequest { .. }
        | RoomScopedFrameKind::Typing { .. } => frames.presence += 1,
        _ => {}
    }
    WRITTEN_FRAMES.set(frames);
}

/// Test-only: what [`WrittenFrames`] counted on this thread since the last
/// call, starting the count afresh.
#[cfg(test)]
pub(super) fn take_written_frames() -> WrittenFrames {
    WRITTEN_FRAMES.take()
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
    Frame(Option<Result<RoomScopedFrame, ScopedSyncError>>),
    /// ADR 0055 plan slice S23c2a: one command from this session's own
    /// `permit_commands` channel; `None` once every sender (every
    /// [`ScopedSyncHandle`]/[`AttachmentPermitRequester`] this session's
    /// handle was ever cloned into) has been dropped.
    PermitCommand(Option<AttachmentPermitCommand>),
    /// Plan slice S44e: topics the peer may read now and could not before
    /// (`gossip::PeerTopicsWatch`).
    TopicsGained(BTreeSet<RoomScopeId>),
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
/// peer. The session registers with its room's gossip driver (ADR 0055 plan
/// slices M11c and M11d) before the body runs -- before the loop reads a
/// frame, so the topics its peer may read are known first -- and leaves it
/// once its queue is gone.
async fn run_scoped_sync_loop(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    send: ScopedSendStream,
    recv: ScopedRecvStream,
    link: &Arc<dyn ScopedLink>,
    cancel: &CancellationToken,
    device: &Arc<DeviceKeyBundle>,
    permit_commands: mpsc::Receiver<AttachmentPermitCommand>,
) -> Result<(), ScopedSyncError> {
    let (frame_tx, frame_rx) = mpsc::unbounded_channel();
    let (failure_tx, failure_rx) = mpsc::unbounded_channel();
    let outstanding_bytes = Arc::new(AtomicUsize::new(0));
    let control_bytes = Arc::new(AtomicUsize::new(0));
    let writer_task = spawn_frame_writer(
        send,
        frame_rx,
        Arc::clone(&outstanding_bytes),
        Arc::clone(&control_bytes),
        failure_tx,
    );
    let queue = WriterQueue {
        frames: frame_tx,
        outstanding_bytes,
        control_bytes,
    };

    let joined =
        gossip::SessionGossip::join(app, room_id, peer_account_id, &queue).and_then(|gossip| {
            let voice = voice_presence::SessionVoice::join(
                app,
                room_id,
                peer_account_id,
                link,
                &queue,
                &gossip,
                device,
            )?;
            let presence = space_presence::SessionPresence::join(
                app,
                room_id,
                peer_account_id,
                &gossip,
                device,
            )?;
            let profiles = member_profiles::SessionMemberProfiles::join(
                app,
                room_id,
                peer_account_id,
                &gossip,
                device,
            )?;
            Ok((gossip, voice, presence, profiles))
        });
    let (registrations, result) = match joined {
        Ok((gossip, voice, presence, profiles)) => {
            let result = run_scoped_sync_loop_body(
                app,
                room_id,
                peer_account_id,
                &queue,
                recv,
                link,
                cancel,
                failure_rx,
                device,
                permit_commands,
                &gossip,
                &voice,
                &presence,
                &profiles,
            )
            .await;
            (Some((gossip, voice, presence, profiles)), result)
        }
        Err(error) => (None, Err(error)),
    };

    if let Err(ref error) = result {
        if let Some(code) = close_code_for(error) {
            queue.enqueue_close(code);
        }
    }
    // `run_scoped_sync_loop_body` and everything it called only ever
    // borrowed `queue`, never cloned it (there is nothing to clone: this
    // is its one and only owner, and the room's gossip driver holds it only
    // weakly, upgrading it for one send at a time), so dropping it here is
    // what lets `spawn_frame_writer`'s own `queue_rx.recv()` finally return
    // `None` once it has drained the close frame just enqueued, if any.
    drop(queue);
    // Unregisters this session from its room's gossip driver, voice
    // presence and online presence, if it registered at all.
    drop(registrations);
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
    device: &Arc<DeviceKeyBundle>,
    mut permit_commands: mpsc::Receiver<AttachmentPermitCommand>,
    gossip: &gossip::SessionGossip,
    voice: &voice_presence::SessionVoice,
    presence: &space_presence::SessionPresence,
    profiles: &member_profiles::SessionMemberProfiles,
) -> Result<(), ScopedSyncError> {
    // ADR 0055 plan slice S23c1: this session's own authenticated peer
    // endpoint, resolved once (the link's own identity never changes for
    // this session's lifetime) and threaded into `handle_inbound_frame` for
    // its `AttachmentPermitRequest` arm -- the endpoint a granted permit is
    // bound to (`hub_net::ScopedAttachmentPermitAuthority::requester_endpoint_id`),
    // the natural choice since it is exactly what this session's handshake
    // already authenticated the peer as (`session.rs`'s own module doc).
    let peer_endpoint_id = link.remote().endpoint_id();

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
    send_opening_heads(app, room_id, peer_account_id, queue).await?;
    // Plan slice S44e: the topics the peer comes to read from here on, for
    // which the voice and presence parts catch up on what they send as the
    // session starts -- a device joining a Space starts this session before
    // it holds the Space's state, so its peer reads nothing there yet.
    let mut peer_topics = gossip.watch_peer_topics();
    // Plan slice V4: the states of every voice channel both sides read.
    voice.request_channels(queue)?;
    // Plan slice S44e: this device's presence state, and a request for the
    // peer's while the Space's book is cold.
    presence.start(queue);
    // Plan slice S47b: this device's member profile card, and a request for
    // the cards it misses.
    profiles.start(queue);

    // The first anti-entropy round (ADR 0055 plan slice M11e: digests) is one
    // full interval from now: the heads round immediately above already
    // reconciles everything this side holds now. `interval_at`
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
    // ADR 0055 plan slice S23c2a: every attachment-permit request this
    // session's own `request_attachment_permit`/`AttachmentPermitRequester`
    // callers are currently awaiting an answer for, keyed by each request's
    // own nonce. A local variable, not a field: dropping it (on *any* exit
    // from this function, every `return`/`?` alike) drops every
    // `AttachmentPermitReply` oneshot sender still inside, which resolves
    // each waiting caller's own `reply_rx.await` to an immediate `Err` --
    // exactly "fail every pending waiter promptly" with no explicit
    // shutdown code of its own required. See the module doc's new
    // "Attachment permit requests" section.
    let mut pending_permit_requests: HashMap<
        RoomScopedAttachmentPermitNonce,
        AttachmentPermitReply,
    > = HashMap::new();
    // ADR 0055 plan slice S27a: this session's own account-authority relay
    // state -- see the module doc's "Account authority relay". A local
    // variable for the same reason `chase_budget`/`pending_permit_requests`
    // are: it lives for exactly this session's own lifetime, threaded
    // through `handle_inbound_frame`/`handle_ops_push` by reference.
    let mut authority_relay = AuthorityRelayState::default();
    // ADR 0055 plan slice M11e: the topics this session answered a digest
    // mismatch for with its heads since its own last anti-entropy round --
    // see `handle_heads_digest`. Cleared by every round.
    let mut answered_digests: BTreeSet<RoomScopeId> = BTreeSet::new();
    // Plan slice P1: what this session learns of its peer's operations and
    // heads rounds -- see `PeerKnowledge`.
    let mut peer = PeerKnowledge::default();
    // Plan slice M07e1: this session's delivery evidence -- see `delivery`.
    let local_account_id = app.scoped_rooms().local_account_id()?;
    let mut delivery = delivery::SessionDelivery::new(room_id, local_account_id, peer_account_id);
    // Set once every sender for `permit_commands` has been dropped, which
    // disables that arm below for the rest of this session. It must: a
    // closed `mpsc` channel's `recv()` resolves to `None` immediately on
    // every poll, so an arm left enabled would be ready on every iteration
    // and this loop would spin -- burning a core in production, and under
    // a paused test clock never letting the runtime go idle, so no timer
    // (anti-entropy, write timeouts, a test's own deadline) ever fires.
    // The same reason the runtime disables its own drained channels
    // (`session_runtime.rs`'s `commands_closed`/`listener_closed`).
    let mut permit_commands_closed = false;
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
                next = frame_rx.recv() => LoopStep::Frame(next),
                // Never ready once its watch's sender is gone, which the
                // watch itself keeps alive, so this arm cannot spin.
                gained = peer_topics.gained() => LoopStep::TopicsGained(gained),
                // ADR 0055 plan slice S23c2a: lowest priority among these
                // arms (last in this `biased` select) is exactly right for a
                // caller-initiated, non-time-critical command competing
                // against this session's own protocol traffic -- it never
                // starves outright, since `select!` still polls it, and
                // simply loses ties to the traffic that keeps the session
                // itself alive.
                command = permit_commands.recv(), if !permit_commands_closed => {
                    LoopStep::PermitCommand(command)
                }
            }
        })
        .await
        .map_err(|_elapsed| ScopedSyncError::Protocol("scoped sync loop step timed out"))?;

        match step {
            LoopStep::Cancelled => {
                queue.enqueue_close(RoomScopedCloseCode::DONE);
                return Ok(());
            }
            LoopStep::LinkClosed(closed) => return Err(ScopedSyncError::LinkClosed(closed)),
            LoopStep::WriterFailed(error) => return Err(error),
            LoopStep::Tick => {
                answered_digests.clear();
                send_all_digests(app, room_id, peer_account_id, queue, gossip, &mut peer)?;
                // ADR 0055 plan slice S27a: piggybacks on the existing
                // anti-entropy tick rather than a dedicated timer -- see
                // the module doc's "Account authority relay".
                retry_stale_authority_requests(app, room_id, queue, &mut authority_relay)?;
                release_parked_heads(app, queue, gossip, &mut peer).await?;
            }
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
                    device,
                    &mut pending_permit_requests,
                    &mut authority_relay,
                    &mut answered_digests,
                    &mut peer,
                    &mut delivery,
                    gossip,
                    voice,
                    presence,
                    profiles,
                )
                .await?;
                match outcome {
                    LoopControl::Continue => {}
                    LoopControl::Stop => return Ok(()),
                }
                release_parked_heads(app, queue, gossip, &mut peer).await?;
            }
            LoopStep::PermitCommand(command) => match command {
                Some(AttachmentPermitCommand::Request {
                    origin_operation_id,
                    nonce,
                    reply,
                }) => {
                    if pending_permit_requests.len()
                        >= SCOPED_SYNC_MAX_OUTSTANDING_ATTACHMENT_PERMIT_REQUESTS
                    {
                        let _ =
                            reply.send(Err(ScopedAttachmentPermitRequestError::TooManyOutstanding));
                    } else {
                        let frame = RoomScopedFrame {
                            version: WireVersion::new(),
                            kind: RoomScopedFrameKind::AttachmentPermitRequest {
                                origin_operation_id,
                                nonce,
                            },
                        };
                        // ADR 0055 plan slice S23c2a: a permit request is
                        // must-deliver, never a droppable live push -- see
                        // `WriterQueue::enqueue_required`'s own doc and the
                        // module doc's "Writer task": silently dropping
                        // this would strand this session's own caller
                        // waiting on a request the peer never actually saw.
                        // A failure here (the hard byte ceiling) ends this
                        // session via `?`; `reply` simply drops as part of
                        // that unwind, which is exactly this session's own
                        // documented "session ended" outcome for every
                        // other pending request too.
                        queue.enqueue_required(frame)?;
                        pending_permit_requests.insert(nonce, reply);
                    }
                }
                Some(AttachmentPermitCommand::Cancel { nonce }) => {
                    pending_permit_requests.remove(&nonce);
                }
                // Every sender this session's handle was ever cloned into
                // (`ScopedSyncHandle`/`AttachmentPermitRequester`) has been
                // dropped: nothing will ever ask this session for a permit
                // again. The session keeps running exactly as if the
                // channel had never been used, with this arm disabled from
                // here on -- see `permit_commands_closed` above for why
                // leaving it enabled would spin the loop.
                None => permit_commands_closed = true,
            },
            LoopStep::TopicsGained(gained) => {
                voice.topics_gained(&gained, queue)?;
                presence.topics_gained(&gained, queue);
                profiles.topics_gained(&gained, queue);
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
    device: &Arc<DeviceKeyBundle>,
    pending_permit_requests: &mut HashMap<RoomScopedAttachmentPermitNonce, AttachmentPermitReply>,
    authority_relay: &mut AuthorityRelayState,
    answered_digests: &mut BTreeSet<RoomScopeId>,
    peer: &mut PeerKnowledge,
    delivery: &mut delivery::SessionDelivery,
    gossip: &gossip::SessionGossip,
    voice: &voice_presence::SessionVoice,
    presence: &space_presence::SessionPresence,
    profiles: &member_profiles::SessionMemberProfiles,
) -> Result<LoopControl, ScopedSyncError> {
    match frame.kind {
        RoomScopedFrameKind::Heads {
            scope,
            heads,
            page,
            ..
        } => {
            handle_heads(
                app,
                queue,
                gossip,
                peer,
                delivery,
                scope,
                heads.as_slice(),
                page,
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::WantOps { operation_ids } => {
            serve_want_ops(
                app,
                room_id,
                peer_account_id,
                queue,
                peer,
                operation_ids.as_slice(),
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::OpsPush { ops, objects } => {
            handle_ops_push(
                app,
                room_id,
                peer_account_id,
                queue,
                ops.into_inner(),
                objects.into_inner(),
                chase_budget,
                authority_relay,
                peer,
                delivery,
                gossip,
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
                device,
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        // ADR 0055 plan slice S23c2a, owner decision 21: the answer to one
        // of this session's own outbound `AttachmentPermitRequest`s,
        // correlated by `nonce` alone (never `origin_operation_id`: see
        // `RoomScopedAttachmentPermitNonce`'s own doc on why the nonce is
        // what a requester actually waits on). `pending_permit_requests`
        // holds an entry only for a nonce this exact session generated and
        // is still waiting on; a response naming any other nonce -- late
        // (already timed out and cancelled), duplicate (the peer answered
        // twice), or entirely unsolicited (a peer sending something it was
        // never asked for, which this session must tolerate: a peer can
        // send anything) -- simply finds nothing to remove and is dropped,
        // never an error that would end this otherwise-healthy session.
        RoomScopedFrameKind::AttachmentPermitResponse {
            origin_operation_id: _,
            nonce,
            result,
        } => {
            if let Some(reply) = pending_permit_requests.remove(&nonce) {
                // A `send` failure here means the caller already gave up
                // (its own timeout fired and it stopped polling the
                // receiver) -- discarded, exactly like every other
                // best-effort reply in this module.
                let _ = reply.send(Ok(result));
            }
            Ok(LoopControl::Continue)
        }
        // ADR 0055 plan slice S27a: see the module doc's "Account
        // authority relay" for the full request/serve/validate picture.
        RoomScopedFrameKind::AuthorityRequest { account_id, nonce } => {
            serve_authority_request(app, room_id, peer_account_id, queue, account_id, nonce)
                .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::AuthorityResponsePage {
            account_id,
            nonce,
            page,
        } => {
            handle_authority_response_page(
                app,
                room_id,
                peer_account_id,
                account_id,
                nonce,
                page,
                authority_relay,
            )?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce } => {
            handle_authority_unavailable(account_id, nonce, authority_relay);
            Ok(LoopControl::Continue)
        }
        // ADR 0055 plan slices M11c and M11d: live fan-out frames (see the
        // module doc's step 6).
        RoomScopedFrameKind::GossipPush {
            topic,
            entries,
            objects,
        } => {
            let entries = entries.into_inner();
            peer.note_held(
                entries
                    .iter()
                    .map(|entry| entry.operation.unsigned.operation_id),
            );
            handle_gossip_push(
                app,
                room_id,
                peer_account_id,
                queue,
                gossip,
                delivery,
                topic,
                entries,
                objects.into_inner(),
                chase_budget,
                authority_relay,
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::GossipIHave {
            topic,
            announcements,
        } => {
            let announced = announcements.as_slice();
            peer.note_held(announced.iter().map(|announcement| announcement.operation_id));
            gossip.announced(topic, announced).await;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::GossipGraft {
            topic,
            operation_id,
            round,
        } => {
            gossip.grafted(topic, operation_id, round).await;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::GossipPrune { topic } => {
            gossip.pruned(topic).await;
            Ok(LoopControl::Continue)
        }
        // ADR 0055 plan slice M11e: digest anti-entropy (see the module
        // doc's step 5).
        RoomScopedFrameKind::HeadsDigest {
            topic,
            digest,
            request,
        } => {
            handle_heads_digest(
                app,
                room_id,
                peer_account_id,
                device,
                queue,
                gossip,
                answered_digests,
                peer,
                delivery,
                topic,
                digest,
                request,
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        // Plan slice V4: voice presence (see the module doc's step 7).
        RoomScopedFrameKind::VoiceState { topic, states } => {
            voice.received(topic, states.into_inner());
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::VoiceStateRequest { topic } => {
            voice.requested(topic, queue)?;
            Ok(LoopControl::Continue)
        }
        // Plan slice M07e1: delivery evidence (see the module doc's step 8).
        // An id that names nothing of the local account's is ignored, never
        // an error.
        RoomScopedFrameKind::OpsAdmitted {
            scope,
            operation_ids,
        } => {
            note_delivery_evidence(delivery.ops_admitted(app, scope, operation_ids.as_slice()));
            Ok(LoopControl::Continue)
        }
        // Plan slices S44e and S45b: online presence and typing (see the
        // module doc's step 9).
        RoomScopedFrameKind::PresenceState { topic, states } => {
            presence.received(topic, states.into_inner());
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::PresenceRequest {
            topic,
            with_last_seen,
        } => {
            presence.requested(topic, with_last_seen, queue)?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::Typing { topic, signal } => {
            presence.typing(topic, signal);
            Ok(LoopControl::Continue)
        }
        // Plan slice S47b: member names (see the module doc's step 10).
        RoomScopedFrameKind::MemberProfiles { topic, cards } => {
            profiles.received(topic, cards.into_inner());
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::MemberProfilesRequest { topic } => {
            profiles.requested(topic, queue)?;
            Ok(LoopControl::Continue)
        }
        // Plan slice S37f (ADR 0055 owner decision 68): a peer this side
        // holds for a member asks to join -- a device of the account
        // recovered from its seed, or holding no state of the Space,
        // redeeming a link. It is told so, and gets this side's heads again
        // after the answer, since it drops what came before it. A ticket
        // holder's acceptance follows its request unasked, and is dropped.
        RoomScopedFrameKind::JoinRequest(..) => {
            answer_join_from_member(app, room_id, peer_account_id, queue, true, peer).await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::JoinLinkRequest { .. } => {
            answer_join_from_member(app, room_id, peer_account_id, queue, false, peer).await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::JoinAccepted(_) if peer.join_acceptance_expected => {
            peer.join_acceptance_expected = false;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::SupportFetchRequest(_)
        | RoomScopedFrameKind::SupportFetchResponse(_)
        | RoomScopedFrameKind::ObjectFetch { .. }
        | RoomScopedFrameKind::Objects { .. }
        | RoomScopedFrameKind::JoinAccepted(_)
        | RoomScopedFrameKind::AuthorityPage { .. }
        // ADR 0055 plan slice S25b2: a join-link answer belongs only to the
        // join exchange phase that runs before this loop's own frame reader
        // is ever created (see `join.rs`'s module doc); one reaching here is
        // the same kind of genuine violation as any other join-phase frame
        // arriving late, and so is a `JoinAlreadyMember`, which only answers
        // a join this side asked for there.
        | RoomScopedFrameKind::JoinLinkResponse { .. }
        | RoomScopedFrameKind::JoinAlreadyMember => Err(ScopedSyncError::Protocol(
            "frame kind is not served by the S11b1 sync loop",
        )),
    }
}

/// Plan slice S37f (ADR 0055 owner decision 68): answers a `JoinRequest` or
/// `JoinLinkRequest` from this session's peer with `JoinAlreadyMember` while
/// this device holds the peer's account for a current member of the room,
/// then sends this side's heads again -- the joiner drops every frame before
/// the answer -- and, for a ticket holder's request (`acceptance_follows`),
/// notes that its acceptance follows. A peer no longer a member is a
/// protocol violation, as any join frame here was before, and so is a second
/// join frame in one session: a joiner sends one, and answering more would
/// let a member turn a small frame into a whole heads round again and again.
async fn answer_join_from_member(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    acceptance_follows: bool,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    if peer.join_answered {
        return Err(ScopedSyncError::Protocol(
            "a member asked to join twice in one session",
        ));
    }
    peer.join_answered = true;
    let state = authoring::fetch_state(app, room_id, &[authoring::space_scope(room_id)])?;
    if !state.is_member(peer_account_id) {
        return Err(ScopedSyncError::Protocol(
            "a peer that is no member asked to join inside the sync loop",
        ));
    }
    let answer = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinAlreadyMember,
    };
    queue.enqueue_required(answer)?;
    peer.join_acceptance_expected = acceptance_follows;
    send_all_heads(app, room_id, peer_account_id, queue).await
}

/// ADR 0055 plan slice S23c1, owner decision 21: answers one inbound
/// `AttachmentPermitRequest` -- this device's own provider duty; the
/// requesting side (sending a request, awaiting this response) is this same
/// module's [`ScopedSyncHandle::request_attachment_permit`] as of ADR 0055
/// plan slice S23c2a (fetching and pinning the blob itself is still S23c2b
/// and does not exist yet). The whole decision (four grant conditions) and,
/// on a grant, the permit book reservation live in
/// [`super::ScopedRoomUseCases::grant_scoped_attachment_permit`] -- this
/// function only resolves the session's own real wall-clock time, calls it
/// with this session's own `device` (ADR 0055 plan slice S23c2a: see that
/// method's own doc for what threading the device through this call closes),
/// and answers with the exact `origin_operation_id`/`nonce` the request
/// carried, so the peer can correlate the response.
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
    device: &Arc<DeviceKeyBundle>,
) -> Result<(), ScopedSyncError> {
    let now_ms = system_now_ms()?;
    let result = app.scoped_rooms().grant_scoped_attachment_permit(
        room_id,
        peer_account_id,
        peer_endpoint_id,
        origin_operation_id,
        device,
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

/// ADR 0055 plan slice S27a, owner decisions 17/19/24: answers one inbound
/// `AuthorityRequest` by relaying `account_id`'s accepted authority -- this
/// device's own local authority, or a durable/registered peer authority it
/// already holds ([`super::ScopedRoomUseCases::resolve_authority`]) -- as
/// paged `AuthorityResponsePage` frames, but *only* when this session's own
/// peer is a current member of this room's Space and the requested account
/// ever joined it (`authoring::space_joined_accounts`): the relay must
/// never disclose an unrelated account's authority to a peer with no
/// standing to ask about it, yet an account a kick, ban or leave removed
/// (ADR 0055 plan slice S31b) still authored the prefix its cutoff keeps,
/// which a member catching up can admit only with that authority. Every
/// other case -- the peer is not a member, the requested account never
/// joined, or this device simply does not hold that account's authority --
/// answers `AuthorityUnavailable` instead: the requester does not need to
/// tell "you may not ask" apart from "I cannot answer" (either way it falls
/// back to a bounded retry, another connected session, or gives up -- see
/// the module doc). `pub(super)` so `sync_tests` can exercise the
/// membership/availability decision directly.
pub(super) async fn serve_authority_request(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
) -> Result<(), ScopedSyncError> {
    let space_scope = authoring::space_scope(room_id);
    let space_state = authoring::fetch_state(app, room_id, &[space_scope])?;
    let joined = authoring::space_joined_accounts(app.store(), room_id)?;
    if !space_state.is_member(peer_account_id) || !joined.contains(&account_id) {
        return send_authority_unavailable(queue, account_id, nonce);
    }

    let authority = match app.scoped_rooms().resolve_authority(room_id, account_id) {
        Ok(authority) => authority,
        Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
            return send_authority_unavailable(queue, account_id, nonce);
        }
        Err(other) => return Err(ScopedSyncError::App(other)),
    };

    send_authority_response_pages(queue, account_id, nonce, &authority)
}

/// Answers `AuthorityUnavailable` for `account_id`/`nonce`. Must-deliver,
/// like every other permit/authority answer on this session (module doc
/// "Writer task"): silently dropping this would strand the requester
/// waiting for an answer that already happened.
fn send_authority_unavailable(
    queue: &WriterQueue,
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
) -> Result<(), ScopedSyncError> {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce },
    };
    queue.enqueue_required(frame)
}

/// Sends `authority`'s complete governance closure as paged
/// `AuthorityResponsePage` frames, chunked exactly like `session.rs`'s own
/// `write_authority_pages` chunks the S11a handshake's `AuthorityPage`
/// frames -- same per-page envelope bound
/// ([`ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES`]), same "every page
/// carries the full commitment" shape. Every page is must-deliver, never a
/// droppable live push.
fn send_authority_response_pages(
    queue: &WriterQueue,
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<(), ScopedSyncError> {
    for frame in authority_response_frames(account_id, nonce, authority)? {
        queue.enqueue_required(frame)?;
    }
    Ok(())
}

/// [`send_authority_response_pages`]'s frames: `authority`'s closure as
/// `AuthorityResponsePage` frames, or one `AuthorityUnavailable` for an
/// empty closure. `pub(super)` for the removal notice (`super::join`), which
/// writes them itself.
pub(super) fn authority_response_frames(
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<Vec<RoomScopedFrame>, ScopedSyncError> {
    let envelopes = authority.governance_envelopes();
    if envelopes.is_empty() {
        // Never actually reachable in practice: `AcceptedRoomAccountAuthority::new`
        // already requires a nonempty governance closure (the same
        // invariant `session.rs`'s own `write_authority_pages` asserts for
        // the handshake's identical exchange). Kept as a typed refusal
        // rather than sending an empty page, which the receiver's own
        // shape validation would reject as a protocol violation anyway.
        return Ok(vec![RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce },
        }]);
    }
    let chunks: Vec<&[RootGovernanceEnvelope]> = envelopes
        .chunks(ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES)
        .collect();
    let last_index = chunks.len().saturating_sub(1);
    let mut frames = Vec::with_capacity(chunks.len());
    for (index, chunk) in chunks.into_iter().enumerate() {
        let page_index = u32::try_from(index)
            .map_err(|_| ScopedSyncError::Protocol("authority response page index overflowed"))?;
        frames.push(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::AuthorityResponsePage {
                account_id,
                nonce,
                page: RoomScopedAuthorityResponsePage {
                    commitment: authority.commitment().clone(),
                    envelopes: RoomScopedAuthorityEnvelopes::new(chunk.to_vec())?,
                    page_index,
                    last: index == last_index,
                },
            },
        });
    }
    Ok(frames)
}

/// ADR 0055 plan slice S27a: issues a fresh `AuthorityRequest` for
/// `account_id` to this session's own peer, unless one is already
/// outstanding for it (at most one in flight per account per session) or
/// this session has already exhausted its bounded retry for it (module doc
/// "Account authority relay"). `pub(super)` so `sync_tests` can drive it
/// directly.
pub(super) fn request_authority_if_needed(
    queue: &WriterQueue,
    account_id: AccountId,
    authority_relay: &mut AuthorityRelayState,
) -> Result<(), ScopedSyncError> {
    if authority_relay.requests.contains_key(&account_id) {
        return Ok(());
    }
    let attempts = authority_relay.attempts.entry(account_id).or_insert(0);
    if *attempts >= SCOPED_SYNC_MAX_AUTHORITY_REQUEST_ATTEMPTS {
        return Ok(());
    }
    if authority_relay.requests.len() >= ROOM_SCOPED_SESSION_AUTHORITY_REQUESTS_PER_SESSION {
        // This session is already chasing as many accounts at once as it
        // ever will; a further account simply waits for a later round,
        // once one of the current requests resolves and frees a slot.
        return Ok(());
    }
    *attempts += 1;
    let nonce = fresh_authority_request_nonce()?;
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::AuthorityRequest { account_id, nonce },
    };
    queue.enqueue_required(frame)?;
    authority_relay
        .requests
        .insert(account_id, PendingAuthorityRequest::new(nonce));
    Ok(())
}

fn fresh_authority_request_nonce() -> Result<RoomScopedAuthorityRequestNonce, ScopedSyncError> {
    let mut bytes = [0_u8; 32];
    OsEntropy
        .fill(&mut bytes)
        .map_err(|_entropy_error| ScopedSyncError::Protocol("failed to generate a fresh nonce"))?;
    Ok(RoomScopedAuthorityRequestNonce::from_bytes(bytes))
}

/// ADR 0055 plan slice S27a: on every anti-entropy tick, any
/// `AuthorityRequest` still outstanding from the *previous* interval got no
/// answer in time -- retried (a fresh nonce, another attempt) up to the
/// same bounded retry an outright refusal uses, or dropped for good once
/// exhausted (module doc "Account authority relay"). Piggybacks on the
/// existing anti-entropy timer rather than a dedicated one: a request still
/// waiting after a full [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] is generously
/// overdue for an answer, and reusing this tick avoids adding a second
/// timer (and a second way for a `select!` arm to need disabling) to the
/// loop. `pub(super)` so `tests` can drive one round directly.
pub(super) fn retry_stale_authority_requests(
    app: &Arc<HubApp>,
    room_id: RoomId,
    queue: &WriterQueue,
    authority_relay: &mut AuthorityRelayState,
) -> Result<(), ScopedSyncError> {
    // ADR 0055 plan slice S37d: the authors operations of this room still
    // wait on a newer authority of -- whose older one resolves, so the
    // resolve below alone would forget them -- after one more authority
    // round, which drops every such operation past its bound.
    let stale = app.scoped_rooms().stale_authority_round(room_id)?;
    // Every account this session ever asked about is in `attempts`, the
    // outstanding ones included, and every stale author joins them. Each
    // tick gives every one still unresolved locally, or still waited on as
    // stale, a fresh round of attempts, so an authority this peer only
    // learns later (it met the author meanwhile) still arrives, and forgets
    // the ones learned meanwhile from anywhere.
    let mut asked: BTreeSet<AccountId> = authority_relay.attempts.keys().copied().collect();
    asked.extend(stale.iter().copied());
    for account_id in asked {
        authority_relay.requests.remove(&account_id);
        let unresolved = match app.scoped_rooms().resolve_authority(room_id, account_id) {
            Ok(_) => stale.contains(&account_id),
            Err(ScopedRoomError::AuthorityUnavailable { .. }) => true,
            Err(other) => return Err(ScopedSyncError::App(other)),
        };
        if unresolved {
            authority_relay.attempts.insert(account_id, 0);
            request_authority_if_needed(queue, account_id, authority_relay)?;
        } else {
            authority_relay.attempts.remove(&account_id);
        }
    }
    Ok(())
}

/// ADR 0055 plan slice S27a: the peer refused (module doc "Account
/// authority relay") -- the pending request for `account_id` ends here,
/// without closing the session; the operations that were waiting on it
/// stay pending in the room's own shared buffer for a later round (this
/// session's own bounded retry, another connected session, or the
/// account's authority simply arriving some other way). A refusal naming
/// an account this session is not (or no longer) waiting on, or whose
/// nonce does not match the outstanding request, is silently ignored --
/// the same tolerance every other unsolicited/duplicate reply in this
/// session extends. `pub(super)` so `sync_tests` can drive it directly.
pub(super) fn handle_authority_unavailable(
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
    authority_relay: &mut AuthorityRelayState,
) {
    let matches_outstanding = authority_relay
        .requests
        .get(&account_id)
        .is_some_and(|pending| pending.nonce == nonce);
    if matches_outstanding {
        authority_relay.requests.remove(&account_id);
    }
}

/// ADR 0055 plan slice S27a: accumulates one page of a relayed account
/// authority and, once the last page arrives, validates the complete
/// closure exactly as the S11a handshake validates a peer's own authority
/// (`AcceptedRoomAccountAuthority::new`) -- minus the handshake's extra
/// device-key binding check, which only makes sense for the session's own
/// peer, never a third account being relayed (see the module doc's
/// "Account authority relay"). On success, persists the authority durably
/// and re-runs admission for this room with no new operations, which
/// re-evaluates every still-pending operation against the room's own
/// shared pending buffer -- including whatever was blocked purely on this
/// account's now-resolved authority
/// (`super::ScopedRoomUseCases::admit_batch_from_peer`'s own pooling, see
/// `admission.rs`'s module doc). A page that does not match a currently
/// outstanding request (wrong account, or a stale/superseded nonce) is
/// silently ignored, the same tolerance every other unsolicited/duplicate
/// reply in this session extends. An invalid completed response is a
/// protocol violation: the caller closes the session over the propagated
/// error, and nothing about it is ever persisted. `pub(super)` so
/// `sync_tests` can exercise validation, persistence and re-admission
/// directly.
pub(super) fn handle_authority_response_page(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
    page: RoomScopedAuthorityResponsePage,
    authority_relay: &mut AuthorityRelayState,
) -> Result<(), ScopedSyncError> {
    // Takes the outstanding entry (if any) fully out of the map up front,
    // as one plain owned value: every branch below either explicitly puts
    // it back (a stray/wrong-nonce page, or "more pages still expected"),
    // or simply lets it drop (every error path, and the completed-response
    // path, which is done with it either way) -- never a borrow held
    // across a later, separate mutation of the same map.
    let Some(mut pending) = authority_relay.requests.remove(&account_id) else {
        return Ok(());
    };
    if pending.nonce != nonce {
        // Not (or no longer) this account's currently outstanding request
        // -- late, duplicate, or unsolicited. Put the real one back
        // untouched and ignore the stray page, the same tolerance every
        // other unsolicited/duplicate reply in this session extends.
        authority_relay.requests.insert(account_id, pending);
        return Ok(());
    }
    if page.page_index != pending.expected_page_index {
        return Err(ScopedSyncError::Protocol(
            "authority response page arrived out of order",
        ));
    }
    match &pending.accumulated_commitment {
        None => pending.accumulated_commitment = Some(page.commitment.clone()),
        Some(existing) => {
            if existing.account_id != page.commitment.account_id
                || existing.target_manifest_id != page.commitment.target_manifest_id
                || existing.operation_count != page.commitment.operation_count
            {
                return Err(ScopedSyncError::Protocol(
                    "authority response page commitment changed mid-transfer",
                ));
            }
        }
    }
    pending
        .accumulated_envelopes
        .extend(page.envelopes.into_inner());
    pending.expected_page_index =
        pending
            .expected_page_index
            .checked_add(1)
            .ok_or(ScopedSyncError::Protocol(
                "authority response page count overflowed",
            ))?;
    if !page.last {
        if pending.expected_page_index >= ROOM_SCOPED_SESSION_AUTHORITY_RELAY_PAGES {
            return Err(ScopedSyncError::Protocol(
                "authority response page count exceeded this session's bound",
            ));
        }
        authority_relay.requests.insert(account_id, pending);
        return Ok(());
    }

    // Every page has arrived. `pending` (and its own accumulated state) is
    // never put back from here on, error or success: a forged or invalid
    // response must not leave a half-built entry a later, legitimately
    // different response for the same account could get confused with.
    let commitment = pending
        .accumulated_commitment
        .expect("set on the first page above, which this call always reaches before `last`");

    let authority = AcceptedRoomAccountAuthority::new(
        room_id,
        account_id,
        commitment,
        pending.accumulated_envelopes,
        Vec::new(),
    )
    .map_err(|_invalid| ScopedSyncError::Protocol("relayed account authority failed validation"))?;

    app.scoped_rooms()
        .persist_peer_account_authority(&authority)
        .map_err(ScopedSyncError::App)?;

    // ADR 0055 plan slice S27a: re-run admission with no new operations --
    // `admit_batch_from_peer`'s own pooling re-evaluates the room's whole
    // pending buffer, including whatever was blocked purely on this
    // account's authority. Attributed to this session's own peer, which is
    // exactly who delivered the now-unblockable operations in the first
    // place (module doc).
    app.scoped_rooms()
        .admit_batch_from_peer(room_id, Vec::new(), Vec::new(), peer_account_id)
        .map_err(ScopedSyncError::App)?;

    Ok(())
}

/// Real wall-clock milliseconds since the Unix epoch -- the one place this
/// module touches wall-clock time at all (every other admission here works
/// from the operations' own signed `created_at_ms`, never an observer's
/// clock), needed only for [`serve_attachment_permit_request`]'s own permit
/// reservation TTL and the device losses a caught-up device owes
/// ([`handle_heads_digest`]). Every module in this crate that needs this same small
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
/// all, which a kick, ban or leave ends (ADR 0055 plan slice S31b). A
/// channel the peer holds current access to shows with every writer lane
/// [`authoring::channel_writer_scopes`] names, a removed member's included:
/// what that member wrote at or below its lane's cutoff is still the
/// channel's history, which a member that has not caught up on it yet must
/// still be able to fetch. A deleted channel shows with its authority scope
/// alone, and a deleted Space with its Space scope alone (ADR 0055 plan
/// slice S41c): the deletion still spreads, its content no more.
/// `pub(super)` so `sync_tests` can assert the filter directly.
///
/// Every path that sends a peer anything of a channel -- heads rounds,
/// `WantOps` answers, attachment permits, and the gossip driver's topics,
/// pushes, announcements, graft answers and pull nudges -- decides by this
/// filter, read at the moment it sends (ADR 0055 plan slice S34e). The room's
/// registry of known scopes is read once per call, whatever the number of
/// channels.
pub(super) fn visible_scopes_for_peer(
    app: &HubApp,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    let space_scope = authoring::space_scope(room_id);
    let space_state = authoring::fetch_state(app, room_id, &[space_scope])?;
    if !space_state.is_member(peer_account_id) {
        return Ok(Vec::new());
    }
    // ADR 0055 plan slice S41c, owner decision 72: a deleted Space serves its
    // Space scope alone, which carries the deletion itself.
    if space_state.is_archived() {
        return Ok(vec![space_scope]);
    }

    let known = app.store().room_scoped_known_scopes(room_id)?;
    let channel_ids = known
        .iter()
        .filter(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
        .filter_map(|scope| scope.channel_id);
    let mut scopes = vec![space_scope];
    for channel_id in channel_ids {
        let channel_scope = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(app, room_id, &[space_scope, channel_scope])?;
        if state
            .channel_lane_basis(channel_id, peer_account_id)
            .is_none()
        {
            continue;
        }
        scopes.push(channel_scope);
        // ADR 0055 plan slice S41c, owner decision 71: a deleted channel
        // serves its authority scope alone, so the deletion still spreads,
        // and none of its content.
        if state.is_channel_archived(channel_id) {
            continue;
        }
        scopes.extend(authoring::channel_writer_scopes_in(&known, channel_id));
    }
    Ok(scopes)
}

/// Sends one full heads round (module doc step 1) for every scope the peer
/// may see.
async fn send_all_heads(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    let scopes = visible_scopes_for_peer(app, room_id, peer_account_id)?;
    send_heads_for_scopes(app.store(), &scopes, queue).await
}

/// The heads round a session opens with (module doc step 1): every scope the
/// peer may see, as [`send_all_heads`] -- or, when it may see none here, one
/// empty heads page of the Space scope, which shows it nothing (ADR 0055
/// plan slice S37d). A stream becomes visible to the peer only on its
/// opener's first write, so an initiator holding nothing the peer may see
/// -- a device fetching a Space it holds nothing of, from a sibling or a
/// hinted member, or one whose state does not show its own account a member
/// -- would otherwise never write, and the peer would never see the session
/// start, its accept timing out while this side waits for frames.
async fn send_opening_heads(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    let scopes = visible_scopes_for_peer(app, room_id, peer_account_id)?;
    if scopes.is_empty() {
        return queue.enqueue_required(empty_heads_frame(authoring::space_scope(room_id))?);
    }
    send_heads_for_scopes(app.store(), &scopes, queue).await
}

/// ADR 0055 plan slice M11e: one anti-entropy round (module doc step 5) --
/// one `HeadsDigest`, `request` unset, per topic of the scopes the peer may
/// see, each digest from the room's cache ([`gossip::SessionGossip::heads_digest`]).
/// On the control class: a digest the class drops only waits for the next
/// round. Each digest sent is noted in `peer`, so the heads answering it are
/// never taken for a nudge (plan slice P1).
fn send_all_digests(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    gossip: &gossip::SessionGossip,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    let visible = visible_scopes_for_peer(app, room_id, peer_account_id)?;
    let mut topics = BTreeSet::new();
    for scope in &visible {
        topics.extend(derive_room_scoped_gossip_topic(scope)?);
    }
    for topic in topics {
        let digest = gossip.heads_digest(app.store(), room_id, topic)?;
        if queue.enqueue_control(heads_digest_frame(topic, digest, false))? {
            peer.digest_sent(topic);
        }
    }
    Ok(())
}

/// ADR 0055 plan slice M11e: answers one inbound `HeadsDigest` (module doc
/// step 5). Nothing when this session's peer may not read `topic` by this
/// device's state -- which covers a topic this device does not know -- so
/// the answer never shows that a topic exists; nothing when `digest` equals
/// this device's own digest of `topic`, or when this session already
/// answered `topic` since its own last round (`answered_digests`: the peer
/// then has this side's heads, and has sent or is sending its own). Else
/// this side's per-scope heads for the scopes of `topic` the peer may see,
/// read afresh (ADR 0055 plan slice S34e), must-deliver like every heads
/// round, and, when `digest` was no request itself, this side's digest with
/// `request` set, which the peer answers with its own heads -- noted in
/// `peer`, so those heads are never taken for a nudge (plan slice P1). An
/// equal digest is delivery evidence for the local account's writer lanes of
/// `topic` (plan slice M07e1), read only the first time the session finds it
/// equal ([`delivery::SessionDelivery::awaits_digest`]). ADR 0055 plan
/// slice S37g: a digest of a peer of another account, equal or not, is
/// noted as this device's last exchange on `topic`
/// ([`super::registry::ScopedRoomRuntime::note_digest_exchange`]), and an
/// equal one states, as `device`, what its account's revoked devices owe the
/// room once it caught up on every topic a loss waits for
/// ([`super::ScopedRoomUseCases::complete_caught_up_device_losses`]), a
/// failure logged, never ending the session.
async fn handle_heads_digest(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    device: &DeviceKeyBundle,
    queue: &WriterQueue,
    gossip: &gossip::SessionGossip,
    answered_digests: &mut BTreeSet<RoomScopeId>,
    peer: &mut PeerKnowledge,
    delivery: &mut delivery::SessionDelivery,
    topic: RoomScopeId,
    digest: RoomScopedHeadsDigest,
    request: bool,
) -> Result<(), ScopedSyncError> {
    if !gossip.peer_may_read(&topic) || answered_digests.contains(&topic) {
        return Ok(());
    }
    let own = gossip.heads_digest(app.store(), room_id, topic)?;
    let other_account = app.scoped_rooms().local_account_id().ok() != Some(peer_account_id);
    if other_account {
        app.scoped_room_runtime
            .note_digest_exchange(room_id, topic, own == digest);
    }
    if own == digest {
        if delivery.awaits_digest(topic, own) {
            let scopes = known_topic_scopes(app.store(), room_id, topic)?;
            note_delivery_evidence(delivery.digest_matched(app, topic, own, &scopes));
        }
        if other_account
            && let Ok(now_ms) = system_now_ms()
            && let Err(error) = app
                .scoped_rooms()
                .complete_caught_up_device_losses(device, room_id, now_ms)
        {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped sync: stating the account's device losses failed; the next equal digest \
                 retries"
            );
        }
        return Ok(());
    }
    let visible = visible_scopes_for_peer(app, room_id, peer_account_id)?;
    let mut scopes = Vec::new();
    for scope in visible {
        if derive_room_scoped_gossip_topic(&scope)? == Some(topic) {
            scopes.push(scope);
        }
    }
    if scopes.is_empty() {
        return Ok(());
    }
    answered_digests.insert(topic);
    send_heads_for_scopes(app.store(), &scopes, queue).await?;
    if !request && queue.enqueue_control(heads_digest_frame(topic, own, true))? {
        peer.digest_sent(topic);
    }
    Ok(())
}

fn heads_digest_frame(
    topic: RoomScopeId,
    digest: RoomScopedHeadsDigest,
    request: bool,
) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::HeadsDigest {
            topic,
            digest,
            request,
        },
    }
}

/// ADR 0055 plan slice M11e: `topic`'s heads digest in `room_id`
/// ([`derive_room_scoped_heads_digest`]) over the heads this device's store
/// indexes for the topic's scopes -- the Space's governance scope, or a
/// channel's authority scope and every writer lane this device knows in it
/// -- without reading a single operation. A topic this device does not know
/// digests as one without heads. The same for every peer that may read the
/// topic, since a peer reads a topic whole (see
/// [`visible_scopes_for_peer`]), and a scope without heads adds nothing, so
/// both sides of a session agree once they hold the same heads.
/// `pub(super)` for the room's digest cache ([`gossip`]'s "Heads digests"),
/// which calls it on a miss.
pub(super) fn topic_heads_digest(
    store: &Store,
    room_id: RoomId,
    topic: RoomScopeId,
) -> Result<RoomScopedHeadsDigest, ScopedSyncError> {
    let mut scope_heads = Vec::new();
    for scope in known_topic_scopes(store, room_id, topic)? {
        let scope_id = derive_room_scope_id(&scope)?;
        let generation_id = authoring::genesis_generation_id(scope_id)?;
        let heads = store
            .room_scoped_heads(scope_id, generation_id)
            .map_err(ScopedRoomError::from)?;
        scope_heads.push((scope_id, heads));
    }
    let pairs = scope_heads
        .iter()
        .map(|(scope_id, heads)| (*scope_id, heads.as_slice()));
    Ok(derive_room_scoped_heads_digest(topic, pairs))
}

/// The scopes of `topic` this device knows in `room_id`: the Space's
/// governance scope for the Space's topic, or a channel's authority scope
/// with every writer lane known in the channel; none for a topic it does not
/// know. Hashes the Space scope and the channel authority scopes only, never
/// a writer lane.
fn known_topic_scopes(
    store: &Store,
    room_id: RoomId,
    topic: RoomScopeId,
) -> Result<Vec<RoomScopeIdBody>, ScopedSyncError> {
    let space_scope = authoring::space_scope(room_id);
    if derive_room_scope_id(&space_scope)? == topic {
        return Ok(vec![space_scope]);
    }
    let known = store
        .room_scoped_known_scopes(room_id)
        .map_err(ScopedRoomError::from)?;
    let channel_ids = known
        .iter()
        .filter(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
        .filter_map(|scope| scope.channel_id);
    for channel_id in channel_ids {
        let channel_scope = authoring::channel_scope(room_id, channel_id);
        if derive_room_scope_id(&channel_scope)? == topic {
            let mut scopes = vec![channel_scope];
            scopes.extend(authoring::channel_writer_scopes_in(&known, channel_id));
            return Ok(scopes);
        }
    }
    Ok(Vec::new())
}

/// Sends one [`RoomScopedFrameKind::Heads`] round for exactly `scopes`,
/// already resolved by the caller -- the shared primitive behind
/// [`send_all_heads`] and the gossip driver's plan slice S16 round for a
/// peer whose visible scopes grew (ADR 0055 plan slice M11c).
pub(super) async fn send_heads_for_scopes(
    store: &Store,
    scopes: &[RoomScopeIdBody],
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    for scope in scopes {
        for frame in heads_frames(store, *scope)? {
            queue.enqueue_required(frame)?;
        }
    }
    Ok(())
}

/// `scope`'s current heads as [`RoomScopedFrameKind::Heads`] frames, one per
/// page, or one empty page when it has none. `pub(super)` for the gossip
/// driver's nudge after a pull (ADR 0055 plan slice M11d), which sends them
/// on the control class instead.
pub(super) fn heads_frames(
    store: &Store,
    scope: RoomScopeIdBody,
) -> Result<Vec<RoomScopedFrame>, ScopedSyncError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let generation = authoring::genesis_scope_proof(scope)?.generation;
    let generation_id = authoring::genesis_generation_id(scope_id)?;
    let heads = store
        .room_scoped_heads(scope_id, generation_id)
        .map_err(ScopedRoomError::from)?;

    if heads.is_empty() {
        return Ok(vec![empty_heads_frame(scope)?]);
    }

    let mut frames = Vec::new();
    for (index, chunk) in heads.chunks(ROOM_SCOPED_SESSION_HEADS_PER_PAGE).enumerate() {
        let page = u16::try_from(index)
            .map_err(|_| ScopedSyncError::Protocol("scoped sync heads page count overflowed"))?;
        frames.push(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::Heads {
                scope,
                generation,
                heads: RoomScopedHeadsList::new(chunk.to_vec())?,
                page,
            },
        });
    }
    Ok(frames)
}

/// `scope`'s heads page naming no head: what a side holding nothing of it
/// sends.
fn empty_heads_frame(scope: RoomScopeIdBody) -> Result<RoomScopedFrame, ScopedSyncError> {
    Ok(RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Heads {
            scope,
            generation: authoring::genesis_scope_proof(scope)?.generation,
            heads: RoomScopedHeadsList::new(Vec::new())?,
            page: 0,
        },
    })
}

/// Answers one page of the peer's heads of `scope` (module doc step 2): asks
/// with `WantOps` for every head this device does not hold, bar those
/// gossip is bringing it ([`gossip::SessionGossip::is_arriving`], plan slice
/// P1), which the grafts of the announcements behind them fetch; once an
/// announcement's grace has passed, a later round asks for it. Every head is
/// noted in `peer` as held there, and what is asked for on heads the peer
/// sent unprompted -- a nudge ([`PeerKnowledge::unprompted_heads`]) -- is
/// noted as a nudge's pull, which nudges nobody in turn (see [`gossip`]'s
/// "Pulled operations"). Plan slice M07e1: heads of one of the local
/// account's writer lanes this device holds are delivery evidence
/// ([`delivery::SessionDelivery::counts_lane`]), found by the same lookups.
async fn handle_heads(
    app: &Arc<HubApp>,
    queue: &WriterQueue,
    gossip: &gossip::SessionGossip,
    peer: &mut PeerKnowledge,
    delivery: &mut delivery::SessionDelivery,
    scope: RoomScopeIdBody,
    heads: &[RoomOperationId],
    page: u16,
) -> Result<(), ScopedSyncError> {
    let store = app.store();
    let scope_id = derive_room_scope_id(&scope)?;
    let topic = derive_room_scoped_gossip_topic(&scope)?;
    let unprompted = peer.unprompted_heads(scope_id, topic, page);
    peer.note_held(heads.iter().copied());
    peer.note_scope_heads(scope_id, page, heads);
    let delivery_evidence = delivery.counts_lane(&scope);
    let mut held = Vec::new();
    let mut unknown = Vec::new();
    for head in heads {
        match store
            .room_scoped_durable_operation(scope_id, *head)
            .map_err(ScopedRoomError::from)?
        {
            Some(operation) if delivery_evidence => held.push(operation),
            Some(_) => {}
            None if !gossip.is_arriving(head) => unknown.push(*head),
            None => {}
        }
    }
    note_delivery_evidence(delivery.held_by_peer(app, held));
    if unknown.is_empty() {
        return Ok(());
    }
    unknown.sort_unstable();
    unknown.dedup();
    if unprompted {
        gossip.note_nudge_pulls(&unknown);
    }
    // ADR 0055 plan slice S37d: a scope is pulled only once what it rests on
    // arrived -- see `PeerKnowledge::pull_blocked`.
    if peer.pull_blocked(store, &scope, &mut BTreeMap::new())? {
        peer.park(scope_id, page, scope, heads.to_vec());
        return Ok(());
    }
    want_heads(queue, peer, scope_id, page, &unknown).await
}

/// Asks the peer for `unknown`, heads of `scope_id` this device does not
/// hold from `page` of a heads round, and notes them wanted
/// ([`PeerKnowledge::note_wanted`]).
async fn want_heads(
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    scope_id: RoomScopeId,
    page: u16,
    unknown: &[RoomOperationId],
) -> Result<(), ScopedSyncError> {
    if unknown.is_empty() {
        return Ok(());
    }
    peer.note_wanted(scope_id, page, unknown);
    for chunk in unknown.chunks(ROOM_SCOPED_SESSION_WANT_OPERATIONS) {
        send_want_ops(queue, chunk).await?;
    }
    Ok(())
}

/// ADR 0055 plan slice S37d: asks for the heads [`handle_heads`] parked while
/// what their scopes rest on was still arriving, for every scope no longer
/// blocked -- after each frame, and on each anti-entropy tick, since a
/// wanted head that never arrives stops blocking after
/// [`SCOPED_SYNC_WANT_PATIENCE`]. Heads this device came to hold meanwhile,
/// or gossip is bringing, are not asked for.
async fn release_parked_heads(
    app: &Arc<HubApp>,
    queue: &WriterQueue,
    gossip: &gossip::SessionGossip,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    if peer.parked.is_empty() {
        return Ok(());
    }
    let store = app.store();
    let parked = std::mem::take(&mut peer.parked);
    let mut checked = BTreeMap::new();
    for ((scope_id, page), (scope, heads)) in parked {
        if peer.pull_blocked(store, &scope, &mut checked)? {
            peer.park(scope_id, page, scope, heads);
            continue;
        }
        let mut unknown = Vec::new();
        for head in heads {
            let held = store
                .room_scoped_durable_operation(scope_id, head)
                .map_err(ScopedRoomError::from)?
                .is_some();
            if !held && !gossip.is_arriving(&head) {
                unknown.push(head);
            }
        }
        want_heads(queue, peer, scope_id, page, &unknown).await?;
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

/// Answers one `WantOps` (module doc step 3). Every requested id is resolved
/// against the scopes the peer may see; then each one's same-scope ancestors
/// the peer has not shown it holds -- named in its heads or pushes, or below
/// the heads of its latest heads round of the scope
/// ([`PeerKnowledge::heads_closure`]) -- nor was sent in this session, are walked
/// -- `previous_operation_id` and `causal_parents`, transitively -- and the
/// whole missing part of the scope is sent **oldest first**, ancestors
/// before what names them, up to [`SCOPED_SYNC_WANT_ANSWER_OPERATIONS`].
/// Ancestors are only ever looked up in the scope of the operation naming
/// them (the S3 reducer's own model: `causal_parents`/`previous_operation_id`
/// are same-scope only), so this never has to re-check scope visibility.
///
/// ADR 0055 plan slice S37d: every answer so admits whole at the peer, from
/// its frontier up, however far behind it is -- a device with no state of a
/// Space's scope pulls it from the genesis on. Before this, the answer was
/// the newest thirty-two operations walking back from the heads, none of
/// which a cold peer could admit until the chain's base arrived: it
/// buffered them, chased the next thirty-two, and ran out of its pending
/// buffer or its chase rounds past about 256 operations. When more remains
/// than one answer carries, the scopes' heads follow it, and the peer asks
/// again for what it still lacks; the next answer goes on from what this
/// one sent. The walk reads the scope's operations one by one up to
/// [`SCOPED_SYNC_WANT_POINT_READS`], and the scope's whole history past
/// that, so its cost stays bounded by the scope's own size.
async fn serve_want_ops(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    operation_ids: &[RoomOperationId],
) -> Result<(), ScopedSyncError> {
    let store = app.store();
    let visible = visible_scopes_for_peer(app, room_id, peer_account_id)?;
    let mut scopes = Vec::with_capacity(visible.len());
    for scope in visible {
        scopes.push((derive_room_scope_id(&scope)?, scope));
    }
    // An operation asked for again did not stay with the peer -- it waited,
    // or was dropped there -- so nothing sent is taken for held any more.
    if operation_ids
        .iter()
        .any(|operation_id| peer.sent.contains(operation_id))
    {
        peer.forget_sent();
    }

    // The requested operations, by the scope that holds them.
    let mut seeds: BTreeMap<RoomScopeId, Vec<SignedRoomScopedOperation>> = BTreeMap::new();
    let mut seen: BTreeSet<RoomOperationId> = BTreeSet::new();
    for operation_id in operation_ids {
        if !seen.insert(*operation_id) {
            continue;
        }
        for (scope_id, _) in &scopes {
            if let Some(operation) = store
                .room_scoped_durable_operation(*scope_id, *operation_id)
                .map_err(ScopedRoomError::from)?
            {
                seeds.entry(*scope_id).or_default().push(operation);
                break;
            }
        }
    }

    let mut answer: Vec<SignedRoomScopedOperation> = Vec::new();
    let mut unfinished: Vec<RoomScopeIdBody> = Vec::new();
    for (scope_id, scope) in &scopes {
        let Some(scope_seeds) = seeds.remove(scope_id) else {
            continue;
        };
        let room = SCOPED_SYNC_WANT_ANSWER_OPERATIONS.saturating_sub(answer.len());
        // The peer holds the scope's history up to the heads it showed.
        let held = peer.heads_closure(store, *scope_id, *scope)?;
        let mut missing = missing_closure(store, *scope_id, *scope, scope_seeds, peer, &held)?;
        let order = oldest_first(&missing.operations, &missing.seeds);
        if order.len() > room {
            unfinished.push(*scope);
        }
        answer.extend(
            order
                .into_iter()
                .take(room)
                .filter_map(|operation_id| missing.operations.remove(&operation_id)),
        );
    }

    if answer.is_empty() {
        return Ok(());
    }
    peer.note_sent(
        answer
            .iter()
            .map(|operation| operation.unsigned.operation_id),
    );
    send_ops_push_batches(store, queue, answer).await?;
    // More of these scopes remains: their heads have the peer ask again.
    send_heads_for_scopes(store, &unfinished, queue).await
}

/// Test-only (ADR 0055 plan slice S37d): [`serve_want_ops`] for a peer that
/// showed `peer_heads`, each scope's heads, and nothing else yet.
#[cfg(test)]
pub(super) async fn serve_want_ops_for_test(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    peer_heads: &[(RoomScopeIdBody, Vec<RoomOperationId>)],
    operation_ids: &[RoomOperationId],
) -> Result<(), ScopedSyncError> {
    let mut peer = PeerKnowledge::default();
    for (scope, heads) in peer_heads {
        peer.note_held(heads.iter().copied());
        peer.note_scope_heads(derive_room_scope_id(scope)?, 0, heads);
    }
    serve_want_ops(
        app,
        room_id,
        peer_account_id,
        queue,
        &mut peer,
        operation_ids,
    )
    .await
}

/// ADR 0055 plan slice S37d: one scope's operations one `WantOps` answer
/// owes its peer ([`missing_closure`]), and the requested ones among them.
struct MissingClosure {
    operations: BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    seeds: Vec<RoomOperationId>,
}

/// `seeds`, requested operations of `scope`, with every same-scope ancestor
/// of theirs this device holds that `peer` neither showed it holds, nor was
/// sent, nor holds below the heads it showed of the scope (`held`, see
/// [`PeerKnowledge::heads_closure`]).
fn missing_closure(
    store: &Store,
    scope_id: RoomScopeId,
    scope: RoomScopeIdBody,
    seeds: Vec<SignedRoomScopedOperation>,
    peer: &PeerKnowledge,
    held: &BTreeSet<RoomOperationId>,
) -> Result<MissingClosure, ScopedSyncError> {
    let mut operations: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
    let mut seed_ids = Vec::with_capacity(seeds.len());
    let mut walk: Vec<RoomOperationId> = Vec::new();
    for seed in seeds {
        let operation_id = seed.unsigned.operation_id;
        seed_ids.push(operation_id);
        walk.extend(same_scope_parents(&seed));
        operations.insert(operation_id, seed);
    }
    let mut whole: Option<BTreeMap<RoomOperationId, SignedRoomScopedOperation>> = None;
    let mut reads = 0_usize;
    while let Some(operation_id) = walk.pop() {
        if operations.contains_key(&operation_id)
            || peer.knows(&operation_id)
            || held.contains(&operation_id)
        {
            continue;
        }
        let found = match whole.as_mut() {
            Some(whole) => whole.remove(&operation_id),
            None if reads < SCOPED_SYNC_WANT_POINT_READS => {
                reads += 1;
                store
                    .room_scoped_durable_operation(scope_id, operation_id)
                    .map_err(ScopedRoomError::from)?
            }
            None => {
                let mut history: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
                    authoring::fetch_scope_operations(store, scope)?
                        .into_iter()
                        .map(|operation| (operation.unsigned.operation_id, operation))
                        .collect();
                let found = history.remove(&operation_id);
                whole = Some(history);
                found
            }
        };
        let Some(operation) = found else {
            continue;
        };
        walk.extend(same_scope_parents(&operation));
        operations.insert(operation_id, operation);
    }
    Ok(MissingClosure {
        operations,
        seeds: seed_ids,
    })
}

/// ADR 0055 plan slice S37d: one scope's [`PeerKnowledge::heads_closure`]:
/// what it was walked from, when, the heads it could not walk below then,
/// and what it found.
struct HeldClosure {
    built_at: tokio::time::Instant,
    heads: BTreeSet<RoomOperationId>,
    provisional: BTreeSet<RoomOperationId>,
    held: Arc<BTreeSet<RoomOperationId>>,
}

/// Whether this device holds any of `operations` in `scope_id` now.
fn any_held(
    store: &Store,
    scope_id: RoomScopeId,
    operations: &BTreeSet<RoomOperationId>,
) -> Result<bool, ScopedSyncError> {
    for operation_id in operations {
        let held = store
            .room_scoped_durable_operation(scope_id, *operation_id)
            .map_err(ScopedRoomError::from)?
            .is_some();
        if held {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Every operation of `scope` this device holds that is one of `roots` or an
/// ancestor of one, read one by one up to [`SCOPED_SYNC_WANT_POINT_READS`],
/// then from the scope's whole history.
fn scope_ancestors(
    store: &Store,
    scope_id: RoomScopeId,
    scope: RoomScopeIdBody,
    roots: Vec<RoomOperationId>,
) -> Result<BTreeSet<RoomOperationId>, ScopedSyncError> {
    let mut reached = BTreeSet::new();
    let mut walk = roots;
    let mut whole: Option<BTreeMap<RoomOperationId, SignedRoomScopedOperation>> = None;
    let mut reads = 0_usize;
    while let Some(operation_id) = walk.pop() {
        if reached.contains(&operation_id) {
            continue;
        }
        let found = match whole.as_ref() {
            Some(whole) => whole.get(&operation_id).map(same_scope_parents),
            None if reads < SCOPED_SYNC_WANT_POINT_READS => {
                reads += 1;
                store
                    .room_scoped_durable_operation(scope_id, operation_id)
                    .map_err(ScopedRoomError::from)?
                    .map(|operation| same_scope_parents(&operation))
            }
            None => {
                let history: BTreeMap<RoomOperationId, SignedRoomScopedOperation> =
                    authoring::fetch_scope_operations(store, scope)?
                        .into_iter()
                        .map(|operation| (operation.unsigned.operation_id, operation))
                        .collect();
                let found = history.get(&operation_id).map(same_scope_parents);
                whole = Some(history);
                found
            }
        };
        let Some(parents) = found else {
            continue;
        };
        reached.insert(operation_id);
        walk.extend(parents);
    }
    Ok(reached)
}

/// `operation`'s same-scope parents: its causal parents and its predecessor
/// in its author's chain.
fn same_scope_parents(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let body = &operation.unsigned.id_body;
    let mut parents = body.causal_parents.as_slice().to_vec();
    parents.extend(body.previous_operation_id);
    parents
}

/// The ids of `operations`, every one reachable from `seeds` through its
/// same-scope parents within `operations`, ancestors before what names them:
/// a depth-first walk from each seed in turn, emitting each operation once
/// all its parents are, with an explicit stack however long the chain.
/// `pub(super)` for the removal notice (`super::join`), which pushes the
/// part of a denial's past its peer lacks the same way.
pub(super) fn oldest_first(
    operations: &BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    seeds: &[RoomOperationId],
) -> Vec<RoomOperationId> {
    let mut ordered = Vec::with_capacity(operations.len());
    let mut emitted: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut stack: Vec<(RoomOperationId, bool)> =
        seeds.iter().rev().map(|seed| (*seed, false)).collect();
    while let Some((operation_id, parents_done)) = stack.pop() {
        if emitted.contains(&operation_id) {
            continue;
        }
        if parents_done {
            emitted.insert(operation_id);
            ordered.push(operation_id);
            continue;
        }
        let Some(operation) = operations.get(&operation_id) else {
            continue;
        };
        stack.push((operation_id, true));
        let mut parents = same_scope_parents(operation);
        parents.sort_unstable();
        for parent in parents.into_iter().rev() {
            if operations.contains_key(&parent) && !emitted.contains(&parent) {
                stack.push((parent, false));
            }
        }
    }
    ordered
}

/// Serves one `OpsPush` (module doc step 4). Plan slice P1: every operation
/// of it is noted in `peer` as held there, and every one this device already
/// holds or is admitting is dropped before admission, while one still
/// pending here is kept ([`gossip::SessionGossip::unknown_operations`]); a
/// push left with nothing reaches no admission at all. What a nudge's pull still misses is noted as
/// a nudge's pull too, so it nudges nobody either. What the admission newly
/// admitted of the peer's own is acknowledged to it (plan slice M07e1,
/// [`send_ops_admitted`]).
async fn handle_ops_push(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    ops: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedObjectPush>,
    chase_budget: &mut ChaseBudget,
    authority_relay: &mut AuthorityRelayState,
    peer: &mut PeerKnowledge,
    delivery: &delivery::SessionDelivery,
    gossip: &gossip::SessionGossip,
) -> Result<(), ScopedSyncError> {
    peer.note_held(ops.iter().map(|operation| operation.unsigned.operation_id));
    let answers_nudge = gossip.answers_nudge(&ops);
    let supplied = !ops.is_empty();
    let ops = gossip.unknown_operations(app.store(), ops)?;
    if supplied && ops.is_empty() {
        return Ok(());
    }
    if answers_nudge {
        // Every operation the answer brings, ancestors included, so the
        // room's gossip driver knows it for one whatever was dropped above.
        let brought: Vec<RoomOperationId> = ops
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        gossip.note_nudge_pulls(&brought);
    }
    let outcome = process_inbound_ops_push(
        app,
        room_id,
        peer_account_id,
        ops,
        objects,
        chase_budget,
        |scope| gossip.peer_may_read_scope(scope),
        |operation| gossip.is_arriving(operation),
    )?;
    // ADR 0055 plan slice M11c: the room's duplicate table records these
    // verdicts too, so a later push or announcement of an operation left
    // pending or rejected here goes no further.
    gossip.settle(&[], Some(&outcome.report));
    send_ops_admitted(queue, delivery, &outcome.report)?;
    if !outcome.missing.is_empty() {
        if answers_nudge {
            gossip.note_nudge_pulls(&outcome.missing);
        }
        send_want_ops(queue, &outcome.missing).await?;
    }
    // ADR 0055 plan slice S27a: this session's own peer is exactly who
    // delivered the operations that just landed on `unknown_author_authorities`
    // -- see the module doc's "Account authority relay" for why that makes
    // it the right (and only) peer this round asks.
    for account_id in outcome.unknown_author_authorities {
        request_authority_if_needed(queue, account_id, authority_relay)?;
    }
    Ok(())
}

/// ADR 0055 plan slice M11c: serves one `GossipPush` (see the module doc's
/// step 6). A push on a topic this session's peer may not
/// read is dropped silently. [`gossip::SessionGossip::triage`] keeps every
/// operation this device already knows away from admission; the rest are
/// admitted as an eager push from the peer -- step 4's chase and authority
/// relay included -- with their verdicts recorded, and the push's
/// duplicates go to the room's driver, which prunes the peer from the
/// topic's tree for them. What the admission newly admitted of the peer's own
/// is acknowledged to it (plan slice M07e1, [`send_ops_admitted`]).
async fn handle_gossip_push(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    gossip: &gossip::SessionGossip,
    delivery: &delivery::SessionDelivery,
    topic: RoomScopeId,
    entries: Vec<RoomScopedGossipPushEntry>,
    objects: Vec<RoomScopedObjectPush>,
    chase_budget: &mut ChaseBudget,
    authority_relay: &mut AuthorityRelayState,
) -> Result<(), ScopedSyncError> {
    if !gossip.peer_may_read(&topic) {
        return Ok(());
    }
    let mut triage = gossip.triage(app.store(), entries)?;
    let fresh = std::mem::take(&mut triage.fresh);
    if !fresh.is_empty() {
        let in_flight: Vec<RoomOperationId> = fresh
            .iter()
            .map(|entry| entry.operation.unsigned.operation_id)
            .collect();
        let rounds = fresh
            .iter()
            .map(|entry| (entry.operation.unsigned.operation_id, entry.round))
            .collect();
        let ops = fresh.into_iter().map(|entry| entry.operation).collect();
        let arrival = admission::ScopedArrival::Pushed {
            from: peer_account_id,
            rounds,
        };
        let result = process_inbound_push(
            app,
            room_id,
            ops,
            objects,
            arrival,
            chase_budget,
            |scope| gossip.peer_may_read_scope(scope),
            |operation| gossip.is_arriving(operation),
        );
        let report = result.as_ref().ok().map(|outcome| &outcome.report);
        gossip.settle(&in_flight, report);
        let outcome = result?;
        send_ops_admitted(queue, delivery, &outcome.report)?;
        if !outcome.missing.is_empty() {
            send_want_ops(queue, &outcome.missing).await?;
        }
        // As in `handle_ops_push`: the peer that pushed them is the one to ask.
        for account_id in outcome.unknown_author_authorities {
            request_authority_if_needed(queue, account_id, authority_relay)?;
        }
    }
    gossip.report_duplicates(topic, triage).await;
    Ok(())
}

/// Plan slice M07e1: delivery evidence is best-effort. A failure to record
/// it (a full watermark table, a store error) only leaves ticks at sent
/// until later evidence, and must never end the session that carried it.
fn note_delivery_evidence(result: Result<(), ScopedRoomError>) {
    if let Err(error) = result {
        tracing::warn!(?error, "scoped sync: delivery evidence was not recorded");
    }
}

/// Plan slice M07e1 (ADR 0055 owner decision 57): acknowledges to this
/// session's peer what admitting one of its pushes newly admitted of the
/// peer's own operations in its writer lanes -- `report`'s commit has
/// returned, so never a pending, rejected or duplicate operation -- as
/// `OpsAdmitted` frames on the control class (module doc step 8). Nothing
/// when the peer is the local account itself.
fn send_ops_admitted(
    queue: &WriterQueue,
    delivery: &delivery::SessionDelivery,
    report: &admission::ScopedAdmissionReport,
) -> Result<(), ScopedSyncError> {
    for frame in delivery.ops_admitted_frames(&report.newly_admitted)? {
        queue.enqueue_control(frame)?;
    }
    Ok(())
}

/// Tracks the two bounds described in the module doc's "Unknown-reference
/// rounds": consecutive chase rounds that admitted nothing
/// (`rounds_without_progress`, reset on any progress) and the total number
/// of chase rounds this session has ever run (`total_rounds`, never
/// reset), plus which still-pending operations this session's peer pushed
/// (`pushed_pending`), the only ones whose missing references are charged
/// to it. One instance lives for a whole session, threaded through every
/// `handle_ops_push` call by [`run_scoped_sync_loop`].
#[derive(Default)]
pub(super) struct ChaseBudget {
    rounds_without_progress: u32,
    total_rounds: u32,
    /// Operations this peer pushed that the room's pending buffer still
    /// holds; pruned to that buffer on every push, so never larger than it.
    pushed_pending: BTreeSet<RoomOperationId>,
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

/// ADR 0055 plan slice S27a: one still-outstanding `AuthorityRequest`
/// this session sent, accumulating its answer's `AuthorityResponsePage`s by
/// strictly increasing page index until `last` -- see the module doc's
/// "Account authority relay". `pub(super)` (struct and fields) so
/// `sync_tests` can construct one directly to exercise
/// [`handle_authority_response_page`] without needing a real peer.
#[derive(Debug, Clone)]
pub(super) struct PendingAuthorityRequest {
    pub(super) nonce: RoomScopedAuthorityRequestNonce,
    pub(super) accumulated_commitment: Option<ManifestAuthorityCommitment>,
    pub(super) accumulated_envelopes: Vec<RootGovernanceEnvelope>,
    pub(super) expected_page_index: u32,
}

impl PendingAuthorityRequest {
    /// `pub(super)` (unlike most of this module's private helpers) so
    /// `sync_tests` can build one directly to drive
    /// [`handle_authority_response_page`]/[`handle_authority_unavailable`]
    /// without a real outstanding request.
    pub(super) fn new(nonce: RoomScopedAuthorityRequestNonce) -> Self {
        Self {
            nonce,
            accumulated_commitment: None,
            accumulated_envelopes: Vec::new(),
            expected_page_index: 0,
        }
    }
}

/// ADR 0055 plan slice S27a: this session's own account-authority relay
/// state, bundled into one struct (see the module doc's "Account authority
/// relay") so [`handle_inbound_frame`]/[`handle_ops_push`] each take one
/// extra parameter instead of two. `pub(super)` (struct and fields) so
/// `sync_tests` can construct and inspect one directly.
#[derive(Debug, Default)]
pub(super) struct AuthorityRelayState {
    /// At most one outstanding request per account, keyed by account id.
    pub(super) requests: BTreeMap<AccountId, PendingAuthorityRequest>,
    /// Persists across a request's own lifetime (unlike `requests`, which
    /// is cleared the moment a request resolves, refuses, or is retried):
    /// this is what actually bounds the retry count across repeated
    /// refusal/timeout cycles for the same account, per
    /// [`SCOPED_SYNC_MAX_AUTHORITY_REQUEST_ATTEMPTS`].
    pub(super) attempts: BTreeMap<AccountId, u32>,
}

/// Plan slice P1: what one session learned of its peer -- the operations the
/// peer showed it holds, which trim this side's `WantOps` answers
/// ([`serve_want_ops`]), and which of the peer's heads rounds this side
/// prompted, which tells a nudge apart ([`Self::unprompted_heads`]). Lives
/// for the session, like [`ChaseBudget`].
#[derive(Default)]
struct PeerKnowledge {
    /// Operations the peer named in its heads or announcements or sent in
    /// its pushes -- all of them admitted there, so their ancestors too --
    /// at most [`SCOPED_SYNC_PEER_HELD_CAPACITY`], the oldest leaving first.
    held: HashSet<RoomOperationId>,
    /// `held` by when each was first noted, oldest first.
    held_order: VecDeque<RoomOperationId>,
    /// Every scope the peer sent heads for in this session, with whether its
    /// latest round of them was unprompted.
    heads_rounds: BTreeMap<RoomScopeId, bool>,
    /// When this side last sent the peer a heads digest of each topic.
    digests_sent: BTreeMap<RoomScopeId, tokio::time::Instant>,
    /// Plan slice S37f: the peer, a member asking to join with a ticket,
    /// was answered `JoinAlreadyMember`, and the acceptance it sends right
    /// after its request is still to come ([`answer_join_from_member`]).
    join_acceptance_expected: bool,
    /// Plan slice S37f: the peer's one join request of the session was
    /// answered already; another ends the session.
    join_answered: bool,
    /// ADR 0055 plan slice S37d: operations this side sent the peer in its
    /// `WantOps` answers, at most [`SCOPED_SYNC_PEER_SENT_CAPACITY`], the
    /// oldest leaving first.
    sent: HashSet<RoomOperationId>,
    /// `sent` by when each was first sent, oldest first.
    sent_order: VecDeque<RoomOperationId>,
    /// ADR 0055 plan slice S37d: per scope, the heads of its latest heads
    /// round the peer sent: it holds the scope's history up to them.
    scope_heads: BTreeMap<RoomScopeId, BTreeSet<RoomOperationId>>,
    /// ADR 0055 plan slice S37d: per scope, what this device holds of the
    /// scope's history up to `scope_heads`, walked once per heads round
    /// ([`Self::heads_closure`]).
    held_closures: BTreeMap<RoomScopeId, HeldClosure>,
    /// ADR 0055 plan slice S37d: per scope, the heads this side asked the
    /// peer for and does not hold yet, and when it last asked.
    wanted: BTreeMap<RoomScopeId, (tokio::time::Instant, BTreeSet<RoomOperationId>)>,
    /// ADR 0055 plan slice S37d: heads pages not asked for yet, by scope and
    /// page, while what their scope rests on still arrives
    /// ([`Self::pull_blocked`], [`release_parked_heads`]); at most
    /// [`SCOPED_SYNC_MAX_PARKED_HEADS`].
    parked: BTreeMap<(RoomScopeId, u16), (RoomScopeIdBody, Vec<RoomOperationId>)>,
}

impl PeerKnowledge {
    /// Notes that the peer holds `operations`.
    fn note_held(&mut self, operations: impl IntoIterator<Item = RoomOperationId>) {
        for operation in operations {
            if self.held.insert(operation) {
                self.held_order.push_back(operation);
            }
        }
        while self.held.len() > SCOPED_SYNC_PEER_HELD_CAPACITY
            && let Some(oldest) = self.held_order.pop_front()
        {
            self.held.remove(&oldest);
        }
    }

    /// ADR 0055 plan slice S37d: notes that this side sent the peer
    /// `operations` in a `WantOps` answer.
    fn note_sent(&mut self, operations: impl IntoIterator<Item = RoomOperationId>) {
        for operation in operations {
            if self.sent.insert(operation) {
                self.sent_order.push_back(operation);
            }
        }
        while self.sent.len() > SCOPED_SYNC_PEER_SENT_CAPACITY
            && let Some(oldest) = self.sent_order.pop_front()
        {
            self.sent.remove(&oldest);
        }
    }

    /// Whether the peer showed it holds `operation`, or this side sent it
    /// in a `WantOps` answer already.
    fn knows(&self, operation: &RoomOperationId) -> bool {
        self.held.contains(operation) || self.sent.contains(operation)
    }

    /// ADR 0055 plan slice S37d: notes `heads`, page `page` of the peer's
    /// heads round of `scope_id`: the first page starts the round afresh.
    /// At most [`SCOPED_SYNC_MAX_TRACKED_HEADS`] heads a scope, and as many
    /// scopes, are kept.
    fn note_scope_heads(&mut self, scope_id: RoomScopeId, page: u16, heads: &[RoomOperationId]) {
        if !self.scope_heads.contains_key(&scope_id)
            && self.scope_heads.len() >= SCOPED_SYNC_MAX_TRACKED_HEADS
        {
            return;
        }
        let round = self.scope_heads.entry(scope_id).or_default();
        if page == 0 {
            round.clear();
        }
        for head in heads {
            if round.len() >= SCOPED_SYNC_MAX_TRACKED_HEADS {
                break;
            }
            round.insert(*head);
        }
    }

    /// ADR 0055 plan slice S37d (B1): every operation of `scope` this device
    /// holds that is an ancestor of, or one of, the heads the peer showed of
    /// it -- what the peer holds, so an answer skips it however deep the
    /// scope; empty while the peer showed no head of the scope. Walked again
    /// at most once per [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`], and only when
    /// the scope's heads changed or a head this device did not hold at the
    /// last walk -- provisional, the walk stopping above it -- has been
    /// admitted since: a peer alternating heads and `WantOps` frames costs
    /// no walk each. Slice S46's streaming topic pull (decision 93) replaces
    /// this path.
    fn heads_closure(
        &mut self,
        store: &Store,
        scope_id: RoomScopeId,
        scope: RoomScopeIdBody,
    ) -> Result<Arc<BTreeSet<RoomOperationId>>, ScopedSyncError> {
        let heads = self.scope_heads.get(&scope_id).cloned().unwrap_or_default();
        if let Some(cached) = self.held_closures.get(&scope_id) {
            let fresh = cached.built_at.elapsed() < SCOPED_SYNC_ANTI_ENTROPY_INTERVAL;
            if fresh || (cached.heads == heads && !any_held(store, scope_id, &cached.provisional)?)
            {
                return Ok(Arc::clone(&cached.held));
            }
        }
        let held = scope_ancestors(store, scope_id, scope, heads.iter().copied().collect())?;
        let provisional = heads
            .iter()
            .filter(|head| !held.contains(*head))
            .copied()
            .collect();
        let held = Arc::new(held);
        self.held_closures.insert(
            scope_id,
            HeldClosure {
                built_at: tokio::time::Instant::now(),
                heads,
                provisional,
                held: Arc::clone(&held),
            },
        );
        Ok(held)
    }

    /// ADR 0055 plan slice S37d: forgets everything sent in `WantOps`
    /// answers, once the peer asked again for something sent.
    fn forget_sent(&mut self) {
        self.sent.clear();
        self.sent_order.clear();
    }

    /// ADR 0055 plan slice S37d: notes that this side asked the peer for
    /// `heads` of `scope_id` now.
    /// `page` of the scope's heads round: the first page replaces what an
    /// earlier round asked for. At most [`SCOPED_SYNC_MAX_TRACKED_HEADS`]
    /// heads in all are kept.
    fn note_wanted(&mut self, scope_id: RoomScopeId, page: u16, heads: &[RoomOperationId]) {
        if page == 0 {
            self.wanted.remove(&scope_id);
        }
        let mut room: usize = SCOPED_SYNC_MAX_TRACKED_HEADS.saturating_sub(
            self.wanted
                .values()
                .map(|(_, wanted)| wanted.len())
                .sum::<usize>(),
        );
        let entry = self
            .wanted
            .entry(scope_id)
            .or_insert_with(|| (tokio::time::Instant::now(), BTreeSet::new()));
        entry.0 = tokio::time::Instant::now();
        for head in heads {
            if room == 0 {
                break;
            }
            if entry.1.insert(*head) {
                room -= 1;
            }
        }
    }

    /// ADR 0055 plan slice S37d: whether a head of `scope_id` this side asked
    /// the peer for within [`SCOPED_SYNC_WANT_PATIENCE`] has not arrived.
    /// What arrived, and an ask older than that, are forgotten.
    fn outstanding(
        &mut self,
        store: &Store,
        scope_id: RoomScopeId,
    ) -> Result<bool, ScopedSyncError> {
        let Some((asked, heads)) = self.wanted.get(&scope_id) else {
            return Ok(false);
        };
        let mut missing = BTreeSet::new();
        if asked.elapsed() < SCOPED_SYNC_WANT_PATIENCE {
            for head in heads {
                let held = store
                    .room_scoped_durable_operation(scope_id, *head)
                    .map_err(ScopedRoomError::from)?
                    .is_some();
                if !held {
                    missing.insert(*head);
                }
            }
        }
        if missing.is_empty() {
            self.wanted.remove(&scope_id);
            return Ok(false);
        }
        if let Some(entry) = self.wanted.get_mut(&scope_id) {
            entry.1 = missing;
        }
        Ok(true)
    }

    /// ADR 0055 plan slice S37d (M1): whether pulling `scope` now would bring
    /// operations that rest on others still arriving: a channel's authority
    /// scope waits for the Space scope's heads this side asked for, and a
    /// writer lane for those and its channel's. Pulled at once, each would
    /// sit pending, the chase rounds and the pending buffer running out
    /// before their base arrived.
    /// `checked` holds what this pass already found of each prerequisite
    /// scope, so each is read once however many pages wait on it.
    fn pull_blocked(
        &mut self,
        store: &Store,
        scope: &RoomScopeIdBody,
        checked: &mut BTreeMap<RoomScopeId, bool>,
    ) -> Result<bool, ScopedSyncError> {
        let space = authoring::space_scope(scope.room_id);
        let prerequisites = match (scope.kind, scope.channel_id) {
            (RoomScopeKind::CHANNEL_AUTHORITY, _) => vec![space],
            (RoomScopeKind::WRITER_LANE, Some(channel_id)) => {
                vec![space, authoring::channel_scope(scope.room_id, channel_id)]
            }
            _ => Vec::new(),
        };
        for prerequisite in prerequisites {
            let prerequisite_id = derive_room_scope_id(&prerequisite)?;
            let outstanding = match checked.get(&prerequisite_id) {
                Some(outstanding) => *outstanding,
                None => {
                    let outstanding = self.outstanding(store, prerequisite_id)?;
                    checked.insert(prerequisite_id, outstanding);
                    outstanding
                }
            };
            if outstanding {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// ADR 0055 plan slice S37d: keeps a heads page of `scope_id` to ask for
    /// once [`Self::pull_blocked`] clears; past
    /// [`SCOPED_SYNC_MAX_PARKED_HEADS`] pages it is dropped, and a later heads
    /// round brings it again. A round's first page replaces every page of the
    /// scope parked from an earlier round.
    fn park(
        &mut self,
        scope_id: RoomScopeId,
        page: u16,
        scope: RoomScopeIdBody,
        heads: Vec<RoomOperationId>,
    ) {
        if page == 0 {
            self.parked
                .retain(|(parked_scope_id, _), _| *parked_scope_id != scope_id);
        }
        if self.parked.len() < SCOPED_SYNC_MAX_PARKED_HEADS
            || self.parked.contains_key(&(scope_id, page))
        {
            self.parked.insert((scope_id, page), (scope, heads));
        }
    }

    /// Notes that this side sent the peer a heads digest of `topic` now.
    fn digest_sent(&mut self, topic: RoomScopeId) {
        self.digests_sent.insert(topic, tokio::time::Instant::now());
    }

    /// Whether the peer's heads of `scope_id`, a scope of `topic`, at `page`
    /// are unprompted -- taken for a nudge (see [`gossip`]'s "Pulled
    /// operations"): not the peer's first heads of the scope in this
    /// session, as its opening round or a newly visible scope sends, and not
    /// an answer to a digest of the topic this side sent within
    /// [`SCOPED_SYNC_DIGEST_ANSWER_WINDOW`]. A later page belongs to its
    /// round's first.
    fn unprompted_heads(
        &mut self,
        scope_id: RoomScopeId,
        topic: Option<RoomScopeId>,
        page: u16,
    ) -> bool {
        if page > 0
            && let Some(unprompted) = self.heads_rounds.get(&scope_id)
        {
            return *unprompted;
        }
        let answers_digest = topic
            .and_then(|topic| self.digests_sent.get(&topic))
            .is_some_and(|sent| sent.elapsed() < SCOPED_SYNC_DIGEST_ANSWER_WINDOW);
        let unprompted = self.heads_rounds.contains_key(&scope_id) && !answers_digest;
        self.heads_rounds.insert(scope_id, unprompted);
        unprompted
    }
}

/// Outcome of one [`process_inbound_ops_push`] call. `missing` names which
/// operation ids should be chased with another `WantOps` (module doc
/// "Unknown-reference rounds"); `unknown_author_authorities` names which
/// author accounts this exact round left pending purely on an unregistered
/// or stale authority (module doc "Account authority relay", ADR 0055 plan
/// slices S27a and S37b). Never both for the same underlying pending
/// operation: admission's own steps 1-2 classify each candidate by exactly one
/// [`admission::ScopedAdmissionPendingReason`] variant. `pub(super)`
/// (struct and fields) so `sync_tests` can inspect both directly. `report`
/// is the admission's own (ADR 0055 plan slice M11c): the verdicts a gossip
/// session records in its room's duplicate table.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct InboundOpsPushOutcome {
    pub(super) missing: Vec<RoomOperationId>,
    pub(super) unknown_author_authorities: BTreeSet<AccountId>,
    pub(super) report: admission::ScopedAdmissionReport,
}

/// Admits one inbound `OpsPush` batch and reports the outcome
/// [`handle_ops_push`] acts on: [`process_inbound_push`] for a batch pulled
/// from this session's peer, `peer_reads` saying which scopes that peer may
/// read and `arriving` which operations gossip is bringing. `pub(super)` so
/// `sync_tests` can drive the round bounds directly without a full network
/// round trip per round.
pub(super) fn process_inbound_ops_push(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    ops: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedObjectPush>,
    chase_budget: &mut ChaseBudget,
    peer_reads: impl Fn(&RoomScopeIdBody) -> bool,
    arriving: impl Fn(&RoomOperationId) -> bool,
) -> Result<InboundOpsPushOutcome, ScopedSyncError> {
    let arrival = admission::ScopedArrival::Pulled {
        origin: Some(peer_account_id),
    };
    process_inbound_push(
        app,
        room_id,
        ops,
        objects,
        arrival,
        chase_budget,
        peer_reads,
        arriving,
    )
}

/// Admits one batch this session's peer sent -- an `OpsPush`, or the
/// operations of a `GossipPush` this device did not know (ADR 0055 plan
/// slice M11c), as `arrival` says -- and reports the outcome (see
/// [`InboundOpsPushOutcome`]), enforcing both [`ChaseBudget`] bounds (see
/// the module doc's "Unknown-reference rounds").
///
/// Admission re-evaluates the room's whole pending buffer with every batch,
/// so its report also names operations other peers pushed. Only the
/// references of operations this peer pushed, in this batch or an earlier
/// one of this session, that are still pending are charged to this
/// session's [`ChaseBudget`]: this peer admitted those operations before
/// pushing them, so it holds their references. The others are asked for
/// too, after this peer's own, but never charged: this peer may not hold
/// them, or may not be allowed to show them to this side, and charging it
/// for them let one unobtainable reference end every session that pushed
/// anything here. They are asked for only in a scope this peer may read by
/// this device's state (`peer_reads`, ADR 0055 plan slice S34e): the buffer
/// may hold a private channel's operations another reader pushed, and a
/// `WantOps` naming their references would show a peer outside the channel
/// operation ids of it. No reference gossip is bringing (`arriving`, plan
/// slice P1: a push of it being admitted, or a fresh announcement the core
/// grafts) is asked for or charged: admitting it re-evaluates the buffer,
/// and should it not come, the next admission or heads round asks for it.
fn process_inbound_push(
    app: &Arc<HubApp>,
    room_id: RoomId,
    ops: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedObjectPush>,
    arrival: admission::ScopedArrival,
    chase_budget: &mut ChaseBudget,
    peer_reads: impl Fn(&RoomScopeIdBody) -> bool,
    arriving: impl Fn(&RoomOperationId) -> bool,
) -> Result<InboundOpsPushOutcome, ScopedSyncError> {
    chase_budget
        .pushed_pending
        .extend(ops.iter().map(|operation| operation.unsigned.operation_id));
    let store_objects: Vec<RoomScopedAdmissionObject> = objects
        .into_iter()
        .map(|object| RoomScopedAdmissionObject {
            commitment: object.commitment,
            ciphertext: object.ciphertext.into_inner(),
        })
        .collect();

    // ADR 0055 plan slice S26: this batch's own origin is exactly this
    // session's own authenticated peer -- who pushed it -- which `arrival`
    // names, never the origin-less arrival of the plain `admit_batch`. See
    // `super::registry::ScopedLiveAdmission::origin`'s own doc for what the
    // gossip driver does with it.
    let use_cases = app.scoped_rooms();
    let report = use_cases
        .admit_batch_with_arrival(room_id, ops, store_objects, arrival)
        .map_err(ScopedSyncError::App)?;
    let local_account_id = use_cases.local_account_id().map_err(ScopedSyncError::App)?;

    let still_pending: BTreeSet<RoomOperationId> = report
        .pending
        .iter()
        .map(|pending| pending.operation_id)
        .collect();
    chase_budget
        .pushed_pending
        .retain(|operation_id| still_pending.contains(operation_id));

    let mut missing_ids: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut earlier_missing_ids: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut unknown_author_authorities: BTreeSet<AccountId> = BTreeSet::new();
    for pending in &report.pending {
        match &pending.reason {
            admission::ScopedAdmissionPendingReason::MissingReference { missing } => {
                let pushed_here = chase_budget.pushed_pending.contains(&pending.operation_id);
                let target = if pushed_here {
                    &mut missing_ids
                } else {
                    &mut earlier_missing_ids
                };
                // A reference the pending buffer already holds is not
                // missing, only waiting on its own references: asking for
                // it again would spend the peer's bounded reply on
                // operations this side has, pass after pass, and never
                // reach the ones it lacks. One of an operation another peer
                // pushed stays unasked in a scope this peer may not read.
                for (scope, operation_id) in missing {
                    let askable = pushed_here || peer_reads(scope);
                    let lacking = !still_pending.contains(operation_id) && !arriving(operation_id);
                    if askable && lacking {
                        target.insert(*operation_id);
                    }
                }
            }
            // ADR 0055 plan slice S27a: this is the trigger
            // `handle_ops_push` acts on to request the account's authority
            // from this session's own peer -- see the module doc's
            // "Account authority relay".
            admission::ScopedAdmissionPendingReason::UnknownAuthorAuthority { account_id } => {
                unknown_author_authorities.insert(*account_id);
            }
            // ADR 0055 plan slice S37b: the same request, for a newer
            // authority holding the operation's manifest. The local
            // account's own authority lags only until account sync brings
            // its governance, which no peer relays.
            admission::ScopedAdmissionPendingReason::StaleAuthorAuthority { account_id } => {
                if *account_id != local_account_id {
                    unknown_author_authorities.insert(*account_id);
                }
            }
            // ADR 0055 plan slice S42c's fix: a staged operation its fold
            // has no room for waits in the mailbox intake; no peer holds
            // anything that would make room.
            admission::ScopedAdmissionPendingReason::FoldCeiling { .. } => {}
            // ADR 0055 plan slice S37g: a revoked device's loss is an
            // ordinary Space-scope operation the scope's heads bring, and
            // another device's operation naming this one releases it; no
            // peer holds anything else that would.
            admission::ScopedAdmissionPendingReason::RevokedDeviceUncut { .. } => {}
        }
    }
    if !missing_ids.is_empty() {
        chase_budget.record_round(!report.admitted.is_empty())?;
    }
    // This peer's own references first, then the others while the
    // selector has room; a `WantOps` selector must be ascending, so the
    // chosen set is sorted only once chosen.
    let mut wanted: BTreeSet<RoomOperationId> = missing_ids
        .iter()
        .copied()
        .take(ROOM_SCOPED_SESSION_WANT_OPERATIONS)
        .collect();
    let room_left = ROOM_SCOPED_SESSION_WANT_OPERATIONS - wanted.len();
    wanted.extend(
        earlier_missing_ids
            .difference(&missing_ids)
            .copied()
            .take(room_left),
    );

    Ok(InboundOpsPushOutcome {
        missing: wanted.into_iter().collect(),
        unknown_author_authorities,
        report,
    })
}

/// One operation's companion channel object, if it is a `MESSAGE` whose
/// object this device holds. `pub(super)` for the gossip driver's pushes
/// (ADR 0055 plan slice M11c).
pub(super) fn resolve_object_for_operation(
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

/// Packs `ops`, a `WantOps` response ([`serve_want_ops`]), into as few
/// [`RoomScopedFrameKind::OpsPush`] frames as possible while respecting
/// every per-kind bound (`ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS`,
/// `ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH`), starting a fresh frame whenever
/// the next operation (and its own object) would overflow either of them.
/// Every frame is must-deliver (ADR 0055 plan slice S26; see
/// [`WriterQueue::enqueue_required`]'s own doc and the module doc's "Writer
/// task").
async fn send_ops_push_batches(
    store: &Store,
    queue: &WriterQueue,
    ops: Vec<SignedRoomScopedOperation>,
) -> Result<(), ScopedSyncError> {
    for frame in ops_push_frames(store, ops)? {
        queue.enqueue_required(frame)?;
    }
    Ok(())
}

/// [`send_ops_push_batches`]'s frames, each within the frame's own bounds.
/// `pub(super)` for the removal notice (`super::join`), which writes them
/// itself.
pub(super) fn ops_push_frames(
    store: &Store,
    ops: Vec<SignedRoomScopedOperation>,
) -> Result<Vec<RoomScopedFrame>, ScopedSyncError> {
    let mut frames = Vec::new();
    let mut current_ops: Vec<SignedRoomScopedOperation> = Vec::new();
    let mut current_objects: Vec<RoomScopedObjectPush> = Vec::new();

    for operation in ops {
        let object = resolve_object_for_operation(store, &operation)?;
        let added_objects = usize::from(object.is_some());
        if !current_ops.is_empty()
            && (current_ops.len() + 1 > ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS
                || current_objects.len() + added_objects > ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH)
        {
            frames.push(ops_push_frame(&mut current_ops, &mut current_objects)?);
        }
        current_ops.push(operation);
        if let Some(object) = object {
            current_objects.push(object);
        }
    }
    if !current_ops.is_empty() {
        frames.push(ops_push_frame(&mut current_ops, &mut current_objects)?);
    }
    Ok(frames)
}

fn ops_push_frame(
    ops: &mut Vec<SignedRoomScopedOperation>,
    objects: &mut Vec<RoomScopedObjectPush>,
) -> Result<RoomScopedFrame, ScopedSyncError> {
    Ok(RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(std::mem::take(ops))?,
            objects: RoomScopedObjectBatch::new(std::mem::take(objects))?,
        },
    })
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

fn close_code_for(error: &ScopedSyncError) -> Option<RoomScopedCloseCode> {
    match error {
        ScopedSyncError::UnknownReferenceRoundsExceeded | ScopedSyncError::Protocol(_) => {
            Some(RoomScopedCloseCode::PROTOCOL)
        }
        ScopedSyncError::Canonical(_) => Some(RoomScopedCloseCode::PROTOCOL),
        // ADR 0055 plan slice S26: a misbehaving peer's own problem (see
        // `WriterQueue::enqueue_required`'s own doc), not a transient one
        // -- `LIMIT`, never `BUSY`.
        ScopedSyncError::QueueLimitExceeded => Some(RoomScopedCloseCode::LIMIT),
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
