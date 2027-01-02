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
//! SYNC-ROBUST's principle, which this loop serves:
//!
//! > Live delivery is best-effort; completeness is guaranteed by
//! > receiver-paced, resumable pull over per-chain positions; no amount of
//! > load ever closes a session.
//!
//! Every `WantOps` this side sends comes from its room's repairs
//! (`super::repair`, SR-A1), shared by every session of the room: a gap the
//! loop finds below -- a head it lacks (step 2), a reference a pending
//! operation waits for (step 4), a pushed operation lying far past its
//! chain's tip -- becomes one repair, asked for of one peer at a time, this
//! session's own first when its peer showed it holds what is wanted. A
//! writer-lane chain's gap is asked for as a range from this device's tip of
//! the chain, which the peer answers a page at a time (step 3). A topic pull
//! runs on one session of the room at a time (see "Topic pulls").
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
//! 1. **On start (ADR 0055 plan slice S46g):** send one
//!    [`RoomScopedFrameKind::HeadsDigest`], `request` unset and
//!    must-deliver, for every topic of the scopes this side currently judges
//!    the peer may see ([`visible_scopes_for_peer`], G12) -- the Space, and
//!    each channel with its writer lanes -- which step 5 answers; or, when it
//!    judges the peer may see none, one empty `Heads` page of the Space
//!    scope, so the peer sees the stream open ([`send_opening`]). A topic the
//!    peer comes to read while the session runs is opened the same way
//!    ([`open_gained_topics`]).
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
//!    [`gossip`]'s "Pulled operations"). A topic this side lacks more than
//!    [`SCOPED_SYNC_PULL_UNKNOWN_HEADS`] heads of since its last digest is
//!    pulled instead (step 12), and the heads of a topic under pull wait
//!    for the pull's end.
//! 3. **On an incoming `WantOps`:** resolve every requested id with one
//!    point read against the *same* visible-scope set this side would send
//!    heads for (never a scope the peer may not see), then answer with
//!    [`RoomScopedFrameKind::OpsPush`] batches, at most
//!    [`SCOPED_SYNC_WANT_ANSWER_OPERATIONS`] operations, followed by the
//!    scopes' heads while more remains ([`serve_want_ops`]): a writer-lane
//!    operation per chain, from the peer's position on its chain up (ADR
//!    0055 plan slice S46g), a governance one with its same-scope ancestors
//!    the peer has not shown it holds nor was sent, oldest first (ADR 0055
//!    plan slice S37d) -- and each `MESSAGE` operation's channel object the
//!    peer reads (O3, see "Channel objects by entitlement" below), chunked to
//!    respect the frame's per-kind bounds. A sealed channel epoch key travels
//!    as an ordinary writer-lane `KEYS_SEALED` operation (ADR 0055 plan slice
//!    S46a), so it needs no separate resolution here; see "Channel epoch key
//!    grants" below.
//! 4. **On an incoming `OpsPush`:** drop every operation this device already
//!    holds or is admitting from a push, but not one waiting in its pending
//!    buffer, before any signature is verified and before the room lock is taken
//!    (plan slice P1, as a gossip push is sorted), then feed the rest and
//!    the objects into [`super::ScopedRoomUseCases::admit_batch`] in one
//!    call. A publication this device holds without its channel object that
//!    the push carries the object of is kept, so admission stores the
//!    object (ADR 0055 plan slice S46g). Operations still `Pending` on a
//!    named missing reference are chased with one more `WantOps` naming
//!    exactly those ids, bar what gossip is bringing, and so is, once a
//!    session, a create a newly stored edit, reaction or tombstone names
//!    and this device lacks ([`missing_touch_targets`]); see
//!    "Unknown-reference rounds" below for the bound on this. SR-A1: the
//!    room's repairs send those `WantOps` ([`want_missing`]) -- a writer-lane
//!    operation's missing predecessor as a range of its chain from this
//!    device's tip, what gossip is bringing once its grace passed -- and an
//!    operation a peer brought lying more than `super::repair`'s live window
//!    past its chain's tip, its signature verified, is left out of the
//!    pending buffer by admission, its chain's range bringing it in order
//!    (`super::repair::Repairs::far_ahead`). P-FORWARD-COMPAT: an operation
//!    this build does not know never reaches admission: the frame's read
//!    leaves it out ([`read_next_frame`]), its repairs close, and the session
//!    asks its peer for it no more ([`PeerKnowledge::note_not_understood`]).
//! 5. **Anti-entropy by digest (ADR 0055 plan slice M11e, decisions
//!    37 and 39):** every [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] (a
//!    [`tokio::time::interval`], so a paused-clock test can drive it), send
//!    one [`RoomScopedFrameKind::HeadsDigest`] with `request` unset per topic
//!    -- the Space's governance scope, or one channel with its writer lanes
//!    -- the peer may see by step 1's filter ([`send_all_digests`]). A
//!    receiver compares a digest with its own of the same topic
//!    ([`handle_heads_digest`]): equal, nothing; different, it sends its
//!    per-scope heads for the topic and, unless the digest was itself a
//!    request, its own digest with `request` set, which the other side
//!    answers with its per-scope heads; steps 2-4 then converge both. A
//!    receiver that holds nothing of the topic pulls it instead (step 12),
//!    whether or not it can judge that its peer may read it. A digest for a
//!    topic the receiver does not know, or judges its peer may not read,
//!    gets no answer, so it never shows that the topic exists. Each side
//!    answers one topic at most once per interval of its own. The digests of
//!    a round travel on the control class, the opening round's and the heads
//!    answering them are must-deliver (see "Writer task" below); a topic's
//!    digest comes from the heads the store indexes, cached per room by the
//!    gossip driver until an admission in the topic ([`gossip`]'s "Heads
//!    digests"). The driver's heads nudge after a pull and plan slice S16's
//!    round for grown visibility (step 6) stay per-scope heads.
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
//! 7. **Voice presence (plan slice V4, decisions 37 and 45):** every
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
//! 8. **Delivery evidence (plan slice M07e1, ADR 0055 decision 57):**
//!    once admitting a push of step 4 or 6 has committed, this side sends
//!    its peer one [`RoomScopedFrameKind::OpsAdmitted`] per writer lane of
//!    the peer's that the admission newly filled, naming what it newly
//!    admitted there, on the control class: a dropped one only waits for the
//!    next heads or digest round. A received `OpsAdmitted`, the peer's
//!    `Heads` of the local account's writer lanes (step 2) and an equal
//!    digest (step 5) raise the local account's delivery watermarks, which
//!    turn its messages' ticks from sent to delivered -- only when the peer
//!    is another account. See [`delivery`]'s module doc.
//! 9. **Online presence, viewing and typing (plan slices S44e and S45b, ADR
//!    0055 decisions 77 to 83, P-PRESENCE-SCALE D1 and D2):** every
//!    session also registers with its Space's presence book
//!    ([`space_presence::SessionPresence`]) and viewing book
//!    ([`viewing::SessionViewing`]) before its loop reads a frame and greets
//!    its peer once the peer reads the Space topic -- right after the voice
//!    requests of step 7, or once the peer's topics grow to it, as they do
//!    for the first session of a device joining the Space -- with this
//!    device's current presence state and, when the book was cold as the
//!    session started, a paged `PresenceRequest`, and tells it the channel
//!    this device views. A `PresenceState` or `PresencePush` goes to the
//!    book, which validates each state before holding it and passing it on
//!    along the Space's presence gossip tree, whose `PresenceIHave`,
//!    `PresenceGraft` and `PresencePrune` go to the book too; a
//!    `PresenceRequest` is answered page by page, its first page at most
//!    once a minute per peer, and a `PresenceQuery` from the book. A
//!    `Viewing` notice, `ViewersQuery` and `Viewers` answer go to the
//!    viewing book; a `Typing` signal goes to the typing book
//!    (`super::typing`), which validates it before showing it or passing it
//!    to the viewers of its channel. All travel on the droppable ephemeral
//!    class, never the gossip control class (see `space_presence`'s and
//!    `viewing`'s module docs).
//! 10. **Member names (plan slice S47b, ADR 0039, P-PRESENCE-SCALE section
//!     3):** every session also greets its peer, once the peer reads the
//!     Space topic, with this device's signed member profile card
//!     ([`member_profiles::SessionMemberProfiles`]). A `MemberProfiles` card
//!     is verified and stored before it is forwarded; a `MemberCardsRequest`
//!     is answered with the newer cards held. Both travel on the repair
//!     class (see `member_profiles`'s module doc).
//! 11. **Mention notices (P-PRESENCE-SCALE D4):** a `MentionNotice` the peer
//!     may send on a channel it reads has this device fetch the message by
//!     id when it does not hold it ([`mention_notice::received`]); the
//!     notices waiting for the peer go out as the session starts.
//! 12. **Topic pulls (ADR 0055 plan slice S46g, the S46 design's section
//!     6.1):** see "Topic pulls" below.
//! 13. **Holder notices (P-ATTACHMENT-SWARM):** an `ObjectHave` the peer
//!     may send on a channel it reads is kept, for a few minutes and this
//!     session only, as the attachments the peer holds
//!     ([`attachment_holders::SessionHolders`]); a fetch asks such peers
//!     first. A `SoundHave` a member peer sends on the Space's topic is kept
//!     the same way for the Space sound clips it names, and the session
//!     starts with this device's own.
//! 14. **Join requests (6e E1, R-SPACE-3):** when both accounts hold
//!     `invite`, the session starts with this device's pending join requests
//!     sent to the peer, and a `JoinRequestRelay` the peer sends is kept
//!     ([`join_request_relay`]).
//!
//! ## Topic pulls
//!
//! A device that holds nothing of a topic, or lacks many of its heads, pulls
//! it in windows rather than asking head by head: a
//! [`RoomScopedFrameKind::TopicPull`] names the topic, the part -- its
//! governance scope, its writer lanes, both, or objects alone -- and this
//! side's tips, one per chain with its operation id ([`own_pull_tips`]), and
//! asks for a window of at most
//! [`hub_core::limits::ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW`] operations,
//! never more than the room's pending buffer still takes. The responder
//! ([`serve_topic_pull`]) sends the window above the tips in `OpsPush`
//! frames -- the governance scope's records in the order this side stored
//! them, read off its governance positions (plan slice S46m), the lanes'
//! merged by creation time -- then a [`RoomScopedFrameKind::TopicPullEnd`]
//! saying whether anything remains, and keeps its merge -- where each chain
//! goes on, the governance order -- for the next window, reading only what
//! it sends. A pull it does not serve, or a topic its peer may not read,
//! ends at once, empty and not complete. The requester keeps at most
//! [`SCOPED_SYNC_PULL_WINDOWS_IN_FLIGHT`] windows in flight and
//! [`SCOPED_SYNC_MAX_PULLS`] pulls, one per topic, starting the Space's
//! before any channel's ([`advance_pulls`]); the heads of a topic under pull
//! wait for its end. SR-A1: a topic's operations are pulled on one session
//! of the room at a time, and a room runs a bounded number of pulls across
//! its sessions (`super::repair`); the heads of a topic another session
//! pulls wait for that pull's end too. A pull that ends complete from a peer of another
//! account is a catch-up on its topic, as an equal digest is, only when
//! nothing of the topic waits in the pending buffer and the buffer dropped
//! nothing while it ran ([`handle_topic_pull_end`]); else the next equal
//! digest decides. A window that ends empty and not complete gives the pull
//! up at once, and one that makes no progress for
//! [`SCOPED_SYNC_PULL_PATIENCE`] is given up too; heads take over.
//!
//! ## Channel objects by entitlement (O3)
//!
//! A reader whose history of a channel starts at a grant anchor is never
//! sent the channel object of a publication created before it -- not in a
//! `WantOps` answer, a pull's window or a gossip push -- since the sender
//! knows its entitlement from governance ([`objects::ObjectEntitlement`]);
//! it stores such a publication without its object. When its history
//! widens, the publications it then reads without their objects are pulled
//! for their objects alone ([`want_objects`], `super::objects`).
//!
//! ## Writer task: the loop never stops reading while it writes
//!
//! ADR 0055 plan slice S26 fixed a bidirectional flow-control deadlock (see
//! that slice's own paragraph in
//! `docs/mvp-implementation-plans/10-scoped-vertical-slice.md`): every
//! step's own write used to run inline, right inside this loop's `select!`
//! arm, so a peer slow to read could hold one of *this* side's writes, and
//! for exactly that long this side's own [`spawn_frame_reader`] (whose
//! one-slot channel only ever buffers a single frame ahead) had nobody
//! draining it, so it stopped reading too. Once *both* sides hit that at
//! once, neither could ever get back to reading.
//!
//! The fix establishes one invariant: **this loop never stops draining
//! `frame_rx`, no matter how long any one write is taking.** A
//! [`WriterQueue`] (`super::writer`) owns the send stream for the rest of
//! the session through its own writer task, and every write this module
//! makes is one of the queue's enqueue methods, none of which ever awaits
//! the network. SYNC-ROBUST (research recommendation 1) gave the queue
//! bounded classes, each with a declared overflow action, and none of them
//! closes the session: control frames coalesce, requested replies and
//! requests are never dropped once queued, live pushes are dropped past
//! their deadline and announced instead, and ephemeral frames are shed
//! first -- see `super::writer`'s module doc. The writer takes a peer that
//! accepts no byte for `super::writer::SCOPED_SYNC_WRITE_STALL_LIMIT` for
//! dead and ends the session, reported back to this loop's own `select!`,
//! which races the writer task's failure precisely so a truly dead peer is
//! still caught promptly; a *slow* one never is.
//!
//! ## Unknown-reference rounds (bounded, G14-adjacent hardening)
//!
//! Every "chase" `WantOps` sent in step 4 above (a missing reference
//! discovered while admitting an `OpsPush` -- the initial, ordinary
//! `WantOps` a `Heads` frame provokes in step 2 does not count) advances
//! two counters: consecutive rounds with no progress, reset to zero the
//! moment a round admits at least one operation and bounded by
//! [`SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS`]; and a total, bounded by
//! the much larger [`SCOPED_SYNC_MAX_TOTAL_CHASE_ROUNDS`]; both start afresh
//! with each [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`]. Past either bound the
//! session's own chase stops until the next interval (SYNC-ROBUST: it used
//! to end the session, and under load that turned a slow peer into a dial
//! storm). What it would have asked still goes to the room's repairs at once
//! ([`want_missing`], [`InboundOpsPushOutcome::parked_references`]): a
//! parked operation never waits for the next digest round for a reference
//! a peer can bring, and the repairs' single flight per operation and their
//! in-flight bounds per session pace it. The
//! split matters: a cold peer's very first sync
//! legitimately walks a whole causal chain (Space genesis, invite,
//! acceptance, channel creation, every channel-access grant, a writer
//! lane's own `OPENED`, and only then its messages) one bounded part at a
//! time, oldest first (see [`serve_want_ops`]),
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
//! ## Inbound admission control (G14, decisions 12 and 24)
//!
//! Nothing in this module limits how many sessions a room serves: a session
//! holds no budget permit, and [`establish_sync_stream`] simply accepts the
//! responder's stream. Admission is decided before this module runs, by
//! `session_runtime.rs`'s own `run_inbound_accept`, right after the S11a
//! handshake classifies the peer: an ordinary `Member` beyond decision
//! 24's per-room inbound cap
//! (`super::session_runtime::ScopedSessionFanout::inbound_limit_per_room`)
//! is refused by [`refuse_inbound_member_busy`] with
//! `Close { BUSY, retry_after_ms: Some(SCOPED_SYNC_BUSY_RETRY_AFTER_MS) }`
//! (bounded `250..=5_000` by the carrier itself); an `Invitee` join or a
//! join-link `Requester` is never refused by the cap. A device of an
//! account the local account blocked never gets this far: its handshake is
//! refused as a stranger's to the Space is (plan slice S40). ADR 0055 plan
//! slice S27c took the legacy M03 recovery budget out of this path: each
//! responder session used to hold one of its room's two inbound permits for
//! its whole life, which capped a device at two member sessions per room.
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
//! Any other termination --a protocol violation, a dead peer, or the peer's
//! own `Close`-- maps through `close_code_for` to the closest typed close
//! code,
//! enqueued the same best-effort way (a failure to actually get it onto the
//! wire is not itself reported) before the loop's error propagates to the
//! spawned task's own result, which `stop` (or simply awaiting the task)
//! surfaces. [`run_scoped_sync_loop`] does not return until the writer task
//! itself has drained and finished (bounded by
//! [`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`]), so by the time a caller observes
//! this session as stopped, any close frame it enqueued has already had its
//! chance to actually reach the peer. Test round 1, N2: a writer the peer
//! still holds past that bound is aborted, and so is a loop still running
//! once [`ScopedSyncHandle::stop`]'s own bound passes, so nothing a session
//! queued reaches the peer after it ended. A peer that lost its authority --
//! removed from the Space, or its device revoked -- is stopped with
//! [`ScopedSyncHandle::stop_revoked`] instead, which first cuts every frame
//! the writer still holds, and a topic the peer may no longer read is
//! withheld from its queue at once (`super::writer`'s module doc, "Authority
//! loss"). Every network await in this module
//! carries an explicit timeout, and the loop's own per-iteration `select!`
//! (whose `frame_rx.recv()` branch is otherwise unbounded on its own, since
//! it waits on real work rather than a timer) is additionally wrapped
//! end-to-end in
//! [`SCOPED_SYNC_LOOP_STEP_TIMEOUT`], so a step that fails to resolve for
//! any reason ends the session with a typed error at that exact step
//! rather than hanging.
//!
//! Frame kinds this slice does not serve at all (`JoinRequest`/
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
//! 0055 decision 68) it is a peer this side holds for a member asking
//! to join all the same -- a device of the account recovered from its seed,
//! or holding no state of the Space, redeeming a link -- and is answered
//! `JoinAlreadyMember`, followed by this side's heads, while the session goes
//! on (`answer_join_from_member`); the ticket holder's acceptance that
//! follows its request unasked is dropped. From a peer no longer a member it
//! is a violation.
//!
//! ## Channel epoch key grants (ADR 0055 plan slices S27b2 and S46a)
//!
//! A channel's sealed epoch keys are ordinary writer-lane `KEYS_SEALED`
//! operations in their sealer's own lane of the channel, not a separate
//! detached carrier this loop resolves or serves -- they replicate exactly
//! like any other writer-lane operation, through steps 1-4
//! above, deduplicated by operation id and caught up by anti-entropy after
//! time offline. Nothing in this loop opens a grant with a live device key:
//! that stays a read-time concern
//! (`super::ScopedRoomUseCases::resolve_channel_epoch_key`, via
//! `send_text`/`messages`), which lazily opens and process-locally caches a
//! device's own grant the first time it is actually needed.
//!
//! ## Attachment permit requests (ADR 0055 plan slice S23c2a, decision 21)
//!
//! The requester-side counterpart to [`serve_attachment_permit_request`]'s
//! own provider duty (S23c1): [`ScopedSyncHandle::request_attachment_permit`]
//! (or, for `session_runtime.rs`'s own runtime-forwarded callers,
//! [`AttachmentPermitRequester::request`]) sends a fresh
//! `AttachmentPermitRequest` -- naming the chunk ranges of the Blob GET the
//! requester is about to send, so the provider reserves the permit for
//! exactly that GET -- on this exact live session and awaits the
//! matching `AttachmentPermitResponse`, correlated by a nonce the requester
//! itself generates (several requests for the same origin can be
//! outstanding on one session at once -- see
//! [`hub_core::wire::RoomScopedAttachmentPermitNonce`]'s own doc). The
//! caller and the loop never touch each other directly: an
//! `mpsc::Sender<SessionRequestCommand>` carries a `Request` (a fresh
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
//! ## Member invite requests (R-FRIEND-1)
//!
//! Member cards carry no friend code (decision R-FRIEND-1,
//! 2026-10-06), so a member asks another for its account's friend invite
//! over their session: [`MemberInviteRequester::request`] sends a
//! `MemberInviteRequest` through the same command channel as a permit
//! request and awaits the `MemberInviteResponse` of its nonce, bounded by
//! the timeout its caller names, with at most one pending
//! per session ([`ScopedMemberInviteError::TooManyOutstanding`]).
//! [`serve_member_invite_request`] answers an inbound request with
//! what `member_profiles`'s `member_invite_for` decides: the invite only
//! for a current member of the Space past its newcomer probation while
//! this account lets members of Spaces it shares send it requests, `None`
//! for every refusal alike, so the answer never tells the setting.
//!
//! ## Account authority relay (ADR 0055 plan slice S27a, decisions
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
//! ([`hub_room::GovernanceState::is_member`]) and the requested account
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
//! ([`readmit_after_authority`], PB-A: queued in the room's admission queue
//! like any batch, off the async workers): an admission of the room's whole
//! pending buffer, which re-evaluates every operation still sitting there,
//! including whatever was blocked purely on this account's now-resolved
//! authority, without this module needing any dedicated "retry admission"
//! entry point of its own. The re-admission is attributed to this
//! session's own peer, exactly as step 4's ordinary inbound-push admission
//! already is, and its outcome acted on as that one's is; what it releases
//! from the pending buffer the gossip driver forwards or nudges like any
//! other released operation. Since PB-A every inbound batch's admission
//! also names every author the room's pending buffer waits on the
//! authority of, whatever its report names, so every session receiving
//! anything asks its own peer, as every admission of the whole buffer did
//! before. An invalid completed response (a forged commitment account --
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
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    bounded::{BoundedBytes, LimitError},
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, ChainRef, ChannelObjectCommitmentDigest, DeviceId, IrohEndpointId,
        RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    limits::{
        ROOM_SCOPED_SESSION_AUTHORITY_REQUESTS_PER_SESSION, ROOM_SCOPED_SESSION_HEADS_PER_PAGE,
        ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS, ROOM_SCOPED_SESSION_NOT_HELD_CHAINS,
        ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH, ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS,
        ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS, ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW,
        ROOM_SCOPED_SESSION_WANT_OPERATIONS,
    },
    message::MessageType,
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_authority::{RoomScopedAuthorityAssembly, authority_pages},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        OpsPushExt, RoomScopedAttachmentPermitGrant, RoomScopedAttachmentPermitRefusal,
        RoomScopedAttachmentPermitResult, RoomScopedAuthorityEnvelopes,
        RoomScopedAuthorityRequestNonce, RoomScopedAuthorityResponsePage,
        RoomScopedCheckpointAttestations, RoomScopedCloseCode, RoomScopedFrame,
        RoomScopedFrameKind, RoomScopedFrameRead, RoomScopedGossipPushEntry, RoomScopedHeadsDigest,
        RoomScopedHeadsList, RoomScopedKeyBundlePartBytes, RoomScopedMemberInviteCard,
        RoomScopedNotHeld, RoomScopedNotHeldChains, RoomScopedObjectBatch, RoomScopedObjectPush,
        RoomScopedOpsList, RoomScopedSessionRole, RoomScopedTopicPull, RoomScopedTopicPullPart,
        RoomScopedTopicPullTip, RoomScopedTopicPullTips, RoomScopedWantOpsList,
        decode_room_scoped_frame, derive_room_scoped_gossip_topic, derive_room_scoped_heads_digest,
    },
    space_blob_get::SpaceBlobChunkRanges,
    wire::{RoomScopedAttachmentPermitNonce, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    GenericFrameIoError, ScopedLink, ScopedLinkClosed, ScopedLinkError, ScopedRecvStream,
    ScopedSendStream,
};
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState};
use hub_store::{
    LANE_CHAIN_KEY_BYTES, RoomScopedAdmissionObject, RoomScopedIndexTable, Store,
    gov_positions_key, lane_chain_key,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::HubApp;
mod opening;
#[cfg(test)]
mod want_walk_tests;
use opening::Opening;
pub(crate) use opening::OpeningStatus;

use super::{
    EstablishedScopedSession, ScopedRoomError, admission, app_live, attachment_holders, authoring,
    delivery, gossip, governance, index, join_request_relay, member_profiles, mention_notice,
    objects, registry,
    repair::{PullClaim, RepairSession},
    space_presence, viewing, voice_presence,
    writer::{SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES, WriterCut},
};

#[cfg(test)]
pub(super) use super::writer::{QueuedFrame, WrittenFrames, take_written_frames};
pub(super) use super::writer::{WeakWriterQueue, WriterQueue};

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
/// a message), as long as each one makes progress. Past it the session
/// stops chasing until its next anti-entropy interval rather than chasing a
/// stuck peer forever; SYNC-ROBUST: it no longer ends the session.
pub const SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS: u32 = 8;
/// Hard ceiling on the number of chase rounds one session runs in one
/// anti-entropy interval, win or lose. Generous relative to
/// [`SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS`] so it never bounds a
/// genuinely converging cold peer, but it stops a peer that oscillates
/// between "admits something trivial" and "still missing something else"
/// -- which would otherwise keep resetting the no-progress counter above
/// forever -- from spinning indefinitely.
pub const SCOPED_SYNC_MAX_TOTAL_CHASE_ROUNDS: u32 = 256;
/// `retry_after_ms` [`refuse_inbound_member_busy`] issues on a `BUSY` close
/// (gap G14 / decisions 12 and 24), bounded well inside the carrier's
/// own `250..=5_000` range. A refused dialer waits at least this long before
/// dialing the refusing device again (see the module doc's "Inbound
/// admission control").
pub const SCOPED_SYNC_BUSY_RETRY_AFTER_MS: u32 = 1_000;
/// Bound on reading the next post-handshake frame. Generous, since the
/// anti-entropy interval and any live push both race the same read inside
/// one `select!`, so this is a dead-peer backstop rather than the loop's
/// normal cadence.
const SCOPED_SYNC_FRAME_READ_TIMEOUT: Duration = Duration::from_secs(300);
/// Bound on writing a refusal's close frame ([`refuse_inbound`]), and on a
/// session's writer draining its last frames once the loop ended. The
/// writer's own writes are bounded by progress instead
/// (`super::writer::SCOPED_SYNC_WRITE_STALL_LIMIT`).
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
/// ADR 0055 plan slice S23c2a, decision 21: bound on one requester-side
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
/// SW-18: how long one attachment permit this device granted keeps its
/// session in use for the transfer it admits ([`ServingWindow`]): the
/// permit's own lifetime, for the requester's GET to start in
/// ([`hub_net::SCOPED_ATTACHMENT_PERMIT_TTL_MS`]), then
/// [`SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`] for that one range to
/// travel; the requester gives a range up well before that. A transfer of
/// many ranges asks one permit per range over this same session, so a
/// running transfer keeps its session in use, and a stalled one lets it go
/// this long after its last grant.
pub(super) const SCOPED_SYNC_SERVING_HOLD: Duration =
    Duration::from_millis(hub_net::SCOPED_ATTACHMENT_PERMIT_TTL_MS)
        .saturating_add(SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT);

/// SW-18: the longest one run of granted permits keeps a session in use. A
/// member asking a permit every few seconds would otherwise hold its session
/// out of the budget, rotation and a full room's eviction forever. A run
/// ends once the session has been out of use for a whole
/// [`SCOPED_SYNC_SERVING_HOLD`]; past this ceiling no grant keeps it in use
/// until then, so the budget may end it. Ten minutes covers a long transfer
/// at a relay's per-client rate.
pub(super) const SCOPED_SYNC_SERVING_RUN: Duration = Duration::from_secs(600);

/// SW-18: until when a session serves its peer content -- the end of the
/// latest [`SCOPED_SYNC_SERVING_HOLD`] after an attachment permit it
/// granted, within its run's [`SCOPED_SYNC_SERVING_RUN`]. The session's own
/// loop marks it; the session runtime reads it and never ends a session for
/// another one's sake while it is in use.
#[derive(Clone, Debug, Default)]
pub(super) struct ServingWindow(Arc<std::sync::Mutex<Option<ServingRun>>>);

/// One run of granted permits: when it began and until when it holds.
#[derive(Clone, Copy, Debug)]
struct ServingRun {
    since: tokio::time::Instant,
    until: tokio::time::Instant,
}

impl ServingWindow {
    /// Marks the session in use for one more granted permit, from `now`.
    pub(super) fn note_grant(&self, now: tokio::time::Instant) {
        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let fresh = ServingRun {
            since: now,
            until: now + SCOPED_SYNC_SERVING_HOLD,
        };
        *held = Some(match *held {
            // Out of use for a whole hold: a new run begins.
            Some(run) if now < run.until + SCOPED_SYNC_SERVING_HOLD => ServingRun {
                since: run.since,
                until: run
                    .until
                    .max(fresh.until.min(run.since + SCOPED_SYNC_SERVING_RUN)),
            },
            _ => fresh,
        });
    }

    /// Whether the session still serves content at `now`.
    pub(super) fn in_use(&self, now: tokio::time::Instant) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some_and(|run| run.until > now)
    }
}
/// ADR 0055 plan slice S23c2a: hard ceiling on how many attachment-permit
/// requests one session will hold answers pending for at once. P6-S1: the
/// peer's permit request burst
/// ([`super::attachment_permit::PERMIT_REQUEST_BURST`]) -- generous enough
/// that a fetch running several GETs on each of several files from the same
/// peer never trips it, while still bounded: nothing here lets a caller (or
/// a bug) grow this session's own pending-reply table without limit. A request past this
/// bound is refused locally, before anything is even sent to the peer --
/// see [`ScopedAttachmentPermitRequestError::TooManyOutstanding`].
pub(super) const SCOPED_SYNC_MAX_OUTSTANDING_ATTACHMENT_PERMIT_REQUESTS: usize = 32;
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
/// authority even when this one's own peer does not (decision 24's
/// bounded fan-out means a device can have several sessions open at once),
/// so this bound only ever stops one session from asking the *same* peer
/// the *same* question forever, never the room's overall chance of
/// eventually resolving it.
pub(super) const SCOPED_SYNC_MAX_AUTHORITY_REQUEST_ATTEMPTS: u32 = 3;
/// Plan slice P1: how many operation ids one session remembers its peer
/// showing it holds ([`PeerKnowledge`]) -- about a hundred seconds of a busy
/// channel.
const SCOPED_SYNC_PEER_HELD_CAPACITY: usize = 1_024;
/// P-FORWARD-COMPAT: how many operation ids one session remembers its peer
/// sending that this build does not know ([`PeerKnowledge::note_not_understood`]),
/// so it asks the peer for none of them again.
const SCOPED_SYNC_PEER_NOT_UNDERSTOOD_CAPACITY: usize = 1_024;
/// ADR 0055 plan slice S37d: how many operation ids one session remembers
/// sending its peer in `WantOps` answers ([`PeerKnowledge::note_sent`]), so a
/// peer pulling a long history is sent each part once: a Space's scope folds
/// at most `hub_room::MAX_SCOPED_LOG_ACTIONS` operations.
const SCOPED_SYNC_PEER_SENT_CAPACITY: usize = 16_384;
/// ADR 0055 plan slice S37d: the most operations one `WantOps` answer sends
/// ([`serve_want_ops`]), two full `OpsPush` frames -- far inside the writer
/// queue's hard ceiling however large each operation is: one page of a range
/// repair (`super::repair`).
pub(super) const SCOPED_SYNC_WANT_ANSWER_OPERATIONS: usize =
    2 * ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS;
/// How many of a scope's operations one `WantOps` answer, or one
/// [`PeerKnowledge::heads_closure`], reads at most while it walks the
/// scope's history: sixteen answers' worth, so a long history (a
/// 5,000-member Space's governance passes 10,000 records) is walked over
/// several answers, each bounded, and never more than a reducer folds.
const SCOPED_SYNC_WANT_WALK_READS: usize = {
    let reads = 16 * SCOPED_SYNC_WANT_ANSWER_OPERATIONS;
    if reads < hub_room::MAX_SCOPED_LOG_ACTIONS {
        reads
    } else {
        hub_room::MAX_SCOPED_LOG_ACTIONS
    }
};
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
/// ADR 0055 plan slice S46g: the most topic pulls one session runs at once
/// as the requester, and the most it serves at once (design section 6.1).
const SCOPED_SYNC_MAX_PULLS: usize = 4;
/// ADR 0055 plan slice S46g: the most windows of one topic pull asked for
/// and not ended yet.
const SCOPED_SYNC_PULL_WINDOWS_IN_FLIGHT: usize = 2;
/// ADR 0055 plan slice S46g: how many heads of one topic this side may lack
/// from one exchange before it pulls the topic rather than ask for them.
const SCOPED_SYNC_PULL_UNKNOWN_HEADS: usize = 256;
/// ADR 0055 plan slice S46g: the most topics one session keeps waiting to
/// be pulled.
const SCOPED_SYNC_MAX_WANTED_PULLS: usize = 64;
/// ADR 0055 plan slice S46g: how long a topic pull, or one waiting to
/// start, may make no progress before this side gives it up; its parked
/// heads are asked for then.
const SCOPED_SYNC_PULL_PATIENCE: Duration = SCOPED_SYNC_ANTI_ENTROPY_INTERVAL;
/// ADR 0055 plan slice S46g: the most tips pages one served pull takes,
/// 32,768 chains.
pub(super) const SCOPED_SYNC_MAX_PULL_TIP_PAGES: u16 = 64;
/// ADR 0055 plan slice S46g: how many positions of one chain a pull's
/// responder reads ahead from the index at once while merging; it reads the
/// operation of the next alone.
const SCOPED_SYNC_PULL_CHAIN_READ: usize = 16;
/// ADR 0055 plan slice S46g: the most bytes of operations and channel
/// objects one served window carries past its first operation: half the
/// writer queue's hard ceiling, shared by every window a peer may have in
/// flight at once, so answering them all never closes the session
/// ([`WindowBudget`]).
const SCOPED_SYNC_PULL_WINDOW_BYTES: usize = SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES
    / 2
    / (SCOPED_SYNC_MAX_PULLS * SCOPED_SYNC_PULL_WINDOWS_IN_FLIGHT);
/// ADR 0055 plan slice S46g: what one operation takes in a push beside its
/// body, reckoned for a window's bytes: its header, authority and
/// signature, generously.
const SCOPED_SYNC_OPERATION_OVERHEAD_BYTES: usize = 2 * 1_024;
/// ADR 0055 plan slice S46g: how far below a requester's tip a responder
/// starts a chain whose operation there differs from the tip -- the store
/// bound, past which the branches never both keep operations.
const SCOPED_SYNC_PULL_FORK_BACKTRACK: u64 = 256;
/// ADR 0055 plan slice S46g: the most lane chains whose positions one
/// session remembers its peer showing, and sending it, the least recently
/// used leaving first ([`ChainPositions`]).
pub(super) const SCOPED_SYNC_MAX_TRACKED_CHAINS: usize = 4_096;
/// ADR 0055 plan slice S46g (the S46d review's minor 5): the most creates
/// one session asks its peer for that a stored edit, reaction or tombstone
/// names.
const SCOPED_SYNC_MAX_TOUCH_TARGETS: usize = 1_024;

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
    /// SW-16: this device's store opened its database again in place after
    /// an I/O error since the session started, losing the relayed commits
    /// not on disk then. The writer cut the session's queue, its delivery
    /// evidence with it, and wrote the `DONE` close (`super::writer`); the
    /// next session states afresh what the database holds.
    #[error("the store opened its database again since the scoped sync session started")]
    StoreReopened,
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

    /// Dormancy format reservation: the peer closed this Space's session `DORMANT`, asking not
    /// to be dialed until a wake. A build that does not know the code already fails naturally;
    /// this build knows it now so the later feature is additive.
    pub(super) fn closed_dormant(&self) -> bool {
        matches!(
            self,
            Self::ClosedByPeer { code, .. } if *code == RoomScopedCloseCode::DORMANT.code()
        )
    }
}

/// ADR 0055 plan slice S23c2a, decision 21: what a successful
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

/// R-FRIEND-1: every way a [`MemberInviteRequester::request`] can end
/// without the member's friend invite (see the module doc's "Member invite
/// requests").
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ScopedMemberInviteError {
    /// No live session with the member, even after a dial.
    #[error("no live scoped sync session with that member")]
    NoLiveSession,
    /// The member's device handed out no invite, or knows no such request.
    #[error("the member's device handed out no friend invite")]
    Refused,
    /// The caller's timeout elapsed with no answer.
    #[error("the member invite request timed out")]
    TimedOut,
    /// A member invite request was already pending on this session.
    #[error("a member invite request is already outstanding on this session")]
    TooManyOutstanding,
    /// The session ended before answering.
    #[error("the scoped sync session ended before answering the member invite request")]
    SessionEnded,
}

/// The channel a member invite request is answered on: the invite's bytes,
/// `None` for the member's refusal, or a reason the loop decided locally.
type MemberInviteReply =
    oneshot::Sender<Result<Option<RoomScopedMemberInviteCard>, ScopedMemberInviteError>>;

/// One command sent from [`ScopedSyncHandle::request_attachment_permit`] (or
/// [`AttachmentPermitRequester::request`], or R-FRIEND-1's
/// [`MemberInviteRequester::request`]) into this exact session's own
/// loop -- ADR 0055 plan slice S23c2a. Never constructed or matched outside
/// this module: `session_runtime.rs` reaches a session's own request
/// channel only through the cloneable [`AttachmentPermitRequester`], never
/// by naming this type.
enum SessionRequestCommand {
    /// Send a fresh `AttachmentPermitRequest` for `origin_operation_id` and
    /// the `chunk_ranges` of the Blob GET the caller is about to send,
    /// correlated by `nonce` (requester-generated, per
    /// [`RoomScopedAttachmentPermitNonce`]'s own doc), and register `reply`
    /// to receive the matching `AttachmentPermitResponse`.
    Request {
        origin_operation_id: RoomOperationId,
        chunk_ranges: SpaceBlobChunkRanges,
        nonce: RoomScopedAttachmentPermitNonce,
        reply: AttachmentPermitReply,
        deadline: tokio::time::Instant,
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
    /// R-FRIEND-1: send a `MemberInviteRequest` correlated by `nonce` and
    /// register `reply` to receive its answer.
    MemberInvite {
        nonce: [u8; 16],
        reply: MemberInviteReply,
        deadline: tokio::time::Instant,
    },
    /// The caller waiting on the member invite of `nonce` gave up.
    CancelMemberInvite { nonce: [u8; 16] },
    /// #170: send one sealed Space wake registration to this session's peer,
    /// correlated by the member's revision, and await its `WakeRegistered`.
    SpaceWake {
        revision: u32,
        registration: hub_core::space_wake::SealedSpaceWakeRegistration,
        reply: oneshot::Sender<Option<super::space_wake::SpaceWakeAck>>,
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
    commands: mpsc::Sender<SessionRequestCommand>,
    provider_endpoint_id: IrohEndpointId,
}

impl AttachmentPermitRequester {
    /// See [`ScopedSyncHandle::request_attachment_permit`]; identical
    /// behaviour, reached through a clone of the session's own request
    /// channel instead of the handle itself.
    pub(super) async fn request(
        &self,
        origin_operation_id: RoomOperationId,
        chunk_ranges: SpaceBlobChunkRanges,
    ) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
        send_attachment_permit_request(
            &self.commands,
            self.provider_endpoint_id,
            origin_operation_id,
            chunk_ranges,
        )
        .await
    }
}

/// R-FRIEND-1: a cheap, cloneable capability to ask one specific live
/// session's peer for its account's friend invite, the way
/// [`AttachmentPermitRequester`] asks it for a permit.
#[derive(Clone)]
pub(super) struct MemberInviteRequester {
    commands: mpsc::Sender<SessionRequestCommand>,
}

impl MemberInviteRequester {
    /// Sends one `MemberInviteRequest` and awaits its answer, bounded by
    /// `timeout` ([`ScopedMemberInviteError::TimedOut`] once it passes): the
    /// canonical bytes of the peer account's HubCard as its friend invite
    /// carries it, unchecked. The peer answers from its own state alone, so
    /// a caller names a bound well below a permit's.
    pub(super) async fn request(
        &self,
        timeout: Duration,
    ) -> Result<RoomScopedMemberInviteCard, ScopedMemberInviteError> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut nonce = [0_u8; 16];
        OsEntropy
            .fill(&mut nonce)
            .map_err(|_entropy_error| ScopedMemberInviteError::SessionEnded)?;
        let (reply, reply_rx) = oneshot::channel();
        let mut cancellation = RequestCancellation {
            commands: self.commands.clone(),
            cancel: Some(SessionRequestCommand::CancelMemberInvite { nonce }),
        };
        let result = tokio::time::timeout_at(deadline, async {
            self.commands
                .send(SessionRequestCommand::MemberInvite {
                    nonce,
                    reply,
                    deadline,
                })
                .await
                .map_err(|_send_error| ScopedMemberInviteError::SessionEnded)?;
            reply_rx
                .await
                .map_err(|_| ScopedMemberInviteError::SessionEnded)?
        })
        .await;
        if result.is_ok() {
            cancellation.cancel = None;
        }
        match result {
            Ok(Ok(Some(invite))) => Ok(invite),
            Ok(Ok(None)) => Err(ScopedMemberInviteError::Refused),
            Ok(Err(local_error)) => Err(local_error),
            Err(_elapsed) => Err(ScopedMemberInviteError::TimedOut),
        }
    }
}

/// Sends one `AttachmentPermitRequest` for `origin_operation_id` and the
/// `chunk_ranges` of the Blob GET the caller is about to send on the session
/// `commands` belongs to, and awaits its matching `AttachmentPermitResponse`,
/// bounded by [`SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`] -- the shared
/// implementation behind [`ScopedSyncHandle::request_attachment_permit`]
/// and [`AttachmentPermitRequester::request`]. Generates this request's own
/// nonce itself: the requester is exactly who decision 21 makes
/// responsible for it (see [`RoomScopedAttachmentPermitNonce`]'s own doc),
/// and nothing above this function has any other use for one. On a
/// timeout, best-effort sends [`SessionRequestCommand::Cancel`] so the
/// loop's own pending table frees this slot promptly rather than only once
/// the session itself eventually ends; a failure to deliver that cancel
/// (the loop is already gone) is not itself reported, since
/// [`ScopedAttachmentPermitRequestError::TimedOut`] already tells the
/// caller everything it needs to know.
async fn send_attachment_permit_request(
    commands: &mpsc::Sender<SessionRequestCommand>,
    provider_endpoint_id: IrohEndpointId,
    origin_operation_id: RoomOperationId,
    chunk_ranges: SpaceBlobChunkRanges,
) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
    let deadline = tokio::time::Instant::now() + SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT;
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
    let mut cancellation = RequestCancellation {
        commands: commands.clone(),
        cancel: Some(SessionRequestCommand::Cancel { nonce }),
    };
    let result = tokio::time::timeout_at(deadline, async {
        commands
            .send(SessionRequestCommand::Request {
                origin_operation_id,
                chunk_ranges,
                nonce,
                reply,
                deadline,
            })
            .await
            .map_err(|_send_error| ScopedAttachmentPermitRequestError::SessionEnded)?;

        reply_rx
            .await
            .map_err(|_| ScopedAttachmentPermitRequestError::SessionEnded)?
    })
    .await;
    if result.is_ok() {
        cancellation.cancel = None;
    }
    match result {
        Ok(Ok(RoomScopedAttachmentPermitResult::Granted(grant))) => {
            Ok(ScopedAttachmentPermitGrant {
                grant,
                provider_endpoint_id,
            })
        }
        Ok(Ok(RoomScopedAttachmentPermitResult::Refused(refusal))) => {
            Err(ScopedAttachmentPermitRequestError::Refused(refusal))
        }
        Ok(Err(local_error)) => Err(local_error),
        Err(_elapsed) => Err(ScopedAttachmentPermitRequestError::TimedOut),
    }
}

/// Cancellation never waits behind a saturated command channel. A closed reply
/// also invalidates a queued request and is pruned from the bounded pending
/// state. `cancel` is the command a dropped wait sends, `None` once answered.
struct RequestCancellation {
    commands: mpsc::Sender<SessionRequestCommand>,
    cancel: Option<SessionRequestCommand>,
}
impl Drop for RequestCancellation {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = self.commands.try_send(cancel);
        }
    }
}

struct ScopedCompletion {
    app: std::sync::Weak<HubApp>,
    room_id: RoomId,
    task_id: tokio::task::Id,
}
impl ScopedCompletion {
    fn new(app: &Arc<HubApp>, room_id: RoomId) -> Self {
        Self {
            app: Arc::downgrade(app),
            room_id,
            task_id: tokio::task::id(),
        }
    }
}
impl Drop for ScopedCompletion {
    fn drop(&mut self) {
        if let Some(app) = self.app.upgrade() {
            app.scoped_room_runtime.runtime_events().publish(
                super::registry::ScopedRuntimeEvent::SessionFinished {
                    room_id: self.room_id,
                    task_id: self.task_id,
                },
            );
        }
    }
}

/// A running sync session's handle (see the module doc's "Session
/// shutdown"). Dropping this without calling [`Self::stop`] leaves the
/// session running detached; callers that need a clean shutdown call
/// `stop`.
#[derive(Debug)]
pub struct ScopedSyncHandle {
    opening: Opening,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<Result<(), ScopedSyncError>>,
    /// Test round 1, N2: this session's writer queue, to cut should its peer
    /// lose its authority -- see [`Self::stop_revoked`].
    writer: WriterCut,
    /// ADR 0055 plan slice S23c2a: this session's own attachment-permit
    /// request channel -- see [`Self::request_attachment_permit`] and
    /// [`Self::attachment_permit_requester`].
    permit_requests: mpsc::Sender<SessionRequestCommand>,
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
    /// SW-18: until when this session serves its peer content -- see
    /// [`Self::serving_window`].
    serving: ServingWindow,
    /// Whether a join exchange just ran over this session, on either side: see
    /// [`Self::mark_joined`].
    joined: bool,
    /// Multi-account Seeder: the shared session permit this session holds while it lives.
    seeder_permit: Option<tokio::sync::OwnedSemaphorePermit>,
}

/// Local close accounting only; this does not grant transport authority.
pub(super) struct OpeningCompletionGuard {
    opening: Opening,
}
impl OpeningCompletionGuard {
    pub(super) fn exchanged(&self) -> bool {
        exchange_status(&self.opening) == OpeningStatus::Complete
    }
}

/// A visit's view of its opening: complete once the session exchanged what
/// its opening set out to ([`Opening::exchanged`]) -- or its current round
/// did -- however the heads moved since. What was authored or admitted after
/// a round is the live path's -- this session's own gossip and the room's
/// persistent sessions -- and an activity revision the next maintenance
/// round covers, never a reason to hold a visit open until a round matches
/// heads that keep moving.
fn exchange_status(opening: &Opening) -> OpeningStatus {
    if opening.exchanged() {
        OpeningStatus::Complete
    } else {
        opening.status()
    }
}

impl ScopedSyncHandle {
    /// Multi-account Seeder: keeps `permit` until this session is dropped.
    pub(super) fn hold_seeder_permit(&mut self, permit: Option<tokio::sync::OwnedSemaphorePermit>) {
        self.seeder_permit = permit;
    }

    /// Marks this session as the one a join exchange just ran over -- the joiner's, or the
    /// issuer's that admitted it -- which the joiner's history still has to cross: a double
    /// dial does not end it for a while (`super::session_runtime`'s `install_session`).
    pub(super) fn mark_joined(mut self) -> Self {
        self.joined = true;
        self
    }

    /// Whether [`Self::mark_joined`] marked this session.
    pub(super) fn joined(&self) -> bool {
        self.joined
    }

    /// Test only: this handle, as one with `device` of the same peer.
    #[cfg(test)]
    pub(super) fn with_device(mut self, device: DeviceId) -> Self {
        self.peer_device.0 = device;
        self
    }

    pub(crate) fn opening_status(&self) -> OpeningStatus {
        self.opening.status()
    }
    /// The opening as a visit counts it ([`exchange_status`]).
    pub(crate) fn exchange_status(&self) -> OpeningStatus {
        exchange_status(&self.opening)
    }

    /// Retains the live opening state across the consuming `stop` await.
    pub(super) fn opening_completion_guard(&self) -> OpeningCompletionGuard {
        OpeningCompletionGuard {
            opening: self.opening.clone(),
        }
    }
    #[cfg(test)]
    pub(super) fn pause_opening_refresh_emission_for_test(
        &self,
    ) -> Option<hub_core::room_scoped_session::RoomScopedAuthorityRequestNonce> {
        self.opening.pause_refresh_emission_for_test()
    }
    #[cfg(test)]
    pub(super) fn opening_debug_for_test(&self) -> String {
        self.opening.debug_for_test()
    }
    pub(super) fn task_id(&self) -> tokio::task::Id {
        self.task.id()
    }
    /// Signals the loop to stop, waits (bounded by [`SCOPED_SYNC_STOP_TIMEOUT`])
    /// for it to write its clean close and return, and surfaces the loop's
    /// own result. A session that had already ended (for any reason) before
    /// this call simply returns that same result. One still running past the
    /// bound is aborted, and its writer task with it, so nothing it still
    /// holds reaches the peer later.
    pub(super) fn begin_stop(&self, revoked: bool) {
        if revoked {
            self.writer.cut();
        }
        self.cancel.cancel();
    }
    /// Cuts this session for its peer's removal from the Space, writing
    /// `last` -- the denials that removed it -- before the close (see
    /// [`super::writer::WriterCut::cut_after`]); [`Self::begin_stop`] or
    /// [`Self::stop`] then ends the loop.
    pub(super) fn cut_for_removal(&self, last: Vec<RoomScopedFrame>) {
        self.writer.cut_after(last);
    }
    pub(super) fn abort(self) {
        self.begin_stop(true);
        self.task.abort();
    }

    pub async fn stop(mut self) -> Result<(), ScopedSyncError> {
        struct AbortOnDrop(tokio::task::AbortHandle);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let _abort = AbortOnDrop(self.task.abort_handle());
        self.cancel.cancel();
        match tokio::time::timeout(SCOPED_SYNC_STOP_TIMEOUT, &mut self.task).await {
            Ok(Ok(result)) => result,
            Ok(Err(_join_error)) => Err(ScopedSyncError::TaskPanicked),
            Err(_elapsed) => {
                self.task.abort();
                Err(ScopedSyncError::StopTimedOut)
            }
        }
    }

    /// Test round 1, N2: stops the session of a peer that lost its authority
    /// -- its account removed from the Space, or its device revoked -- as
    /// [`Self::stop`] does, but first cuts every frame its writer queue still
    /// holds, whatever its class, so the close is the next frame the peer
    /// reads after the one being written (`super::writer`'s module doc,
    /// "Authority loss").
    #[cfg(test)]
    pub(super) async fn stop_revoked(self) -> Result<(), ScopedSyncError> {
        self.writer.cut();
        self.stop().await
    }

    /// Whether the session has already ended, for any reason.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// ADR 0055 plan slice S23c2a, decision 21: sends an
    /// `AttachmentPermitRequest` for `origin_operation_id` and the
    /// `chunk_ranges` of the Blob GET the caller is about to send on this
    /// live session and awaits the matching grant or refusal -- see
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
        chunk_ranges: SpaceBlobChunkRanges,
    ) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
        send_attachment_permit_request(
            &self.permit_requests,
            self.peer_endpoint_id,
            origin_operation_id,
            chunk_ranges,
        )
        .await
    }

    /// SW-18: until when this session serves its peer content, marked by
    /// every attachment permit its loop grants ([`SCOPED_SYNC_SERVING_HOLD`]).
    pub(super) fn serving_window(&self) -> &ServingWindow {
        &self.serving
    }

    /// ADR 0055 plan slice S37d: the peer's device, which tells the session
    /// runtime's same-pair double-dial rule the two ends of a session with
    /// another device of the local account apart.
    pub(super) fn peer_device_id(&self) -> DeviceId {
        self.peer_device.0
    }

    /// The endpoint this session authenticated as its peer's, the same value
    /// a granted attachment permit names as `provider_endpoint_id`.
    pub(super) fn peer_endpoint_id(&self) -> IrohEndpointId {
        self.peer_endpoint_id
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

    /// R-FRIEND-1: a cheap, cloneable [`MemberInviteRequester`] onto this
    /// exact session, for the same reason as
    /// [`Self::attachment_permit_requester`].
    pub(super) fn member_invite_requester(&self) -> MemberInviteRequester {
        MemberInviteRequester {
            commands: self.permit_requests.clone(),
        }
    }

    /// #170: a cheap, cloneable [`SpaceWakeSender`] onto this exact session.
    pub(super) fn space_wake_sender(&self) -> SpaceWakeSender {
        SpaceWakeSender {
            commands: self.permit_requests.clone(),
        }
    }
}

/// #170: sends one sealed Space wake registration into this exact session's
/// writer queue; the answer reports whether the writer took it.
#[derive(Clone)]
pub(super) struct SpaceWakeSender {
    commands: mpsc::Sender<SessionRequestCommand>,
}

impl SpaceWakeSender {
    pub(super) async fn send(
        &self,
        revision: u32,
        registration: hub_core::space_wake::SealedSpaceWakeRegistration,
    ) -> Option<super::space_wake::SpaceWakeAck> {
        let (reply, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(SessionRequestCommand::SpaceWake {
                revision,
                registration,
                reply,
            })
            .await
            .is_err()
        {
            return None;
        }
        reply_rx.await.ok().flatten()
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
    let opening = Opening::default();
    let task_opening = opening.clone();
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
    // Local-only display purpose, attached once the handshake authenticated
    // this peer. A join requester is not yet a member; a current mirror is
    // named as one; every other session names its Space member.
    let purpose = if session.visibility == super::session::ScopedSessionVisibility::Requester {
        hub_net::ConnectionPurpose::join_request()
    } else if app
        .scoped_rooms()
        .mirrored_peers(session.room_id)
        .contains(&session.peer_account_id)
    {
        hub_net::ConnectionPurpose::mirror(session.room_id)
    } else {
        hub_net::ConnectionPurpose::space_member(
            session.room_id,
            session.peer_account_id,
            session.peer_device_id,
            session.peer_device_generation,
        )
    };
    if let Ok(remote) = iroh::EndpointId::from_bytes(peer_endpoint_id.as_bytes()) {
        hub_net::tag_endpoint_purpose(remote, purpose);
    }
    let (permit_tx, permit_rx) = mpsc::channel(SCOPED_SYNC_ATTACHMENT_PERMIT_COMMAND_CAPACITY);
    let queue = WriterQueue::with_cancellation(cancel.child_token());
    let writer = queue.cut_handle();
    let serving = ServingWindow::default();
    let task_serving = serving.clone();
    let task = tokio::spawn(async move {
        let _completion = ScopedCompletion::new(&app, session.room_id);
        establish_and_drive(
            app,
            link,
            session,
            queue,
            task_cancel,
            device,
            permit_rx,
            task_opening,
            task_serving,
        )
        .await
    });
    ScopedSyncHandle {
        opening,
        cancel,
        task,
        writer,
        permit_requests: permit_tx,
        peer_endpoint_id,
        peer_device,
        serving,
        joined: false,
        seeder_permit: None,
    }
}

#[allow(clippy::too_many_arguments)]
async fn establish_and_drive(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
    queue: WriterQueue,
    cancel: CancellationToken,
    device: Arc<DeviceKeyBundle>,
    permit_commands: mpsc::Receiver<SessionRequestCommand>,
    opening: Opening,
    serving: ServingWindow,
) -> Result<(), ScopedSyncError> {
    let (send, recv) = establish_sync_stream(&link, &session).await?;
    run_scoped_sync_loop(
        &app,
        session.room_id,
        session.peer_account_id,
        (session.peer_device_id, session.peer_device_generation),
        queue,
        send,
        recv,
        &link,
        &cancel,
        &device,
        permit_commands,
        opening,
        serving,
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
    let opening = Opening::default();
    let task_opening = opening.clone();
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    // See `spawn_scoped_sync`'s own identical computation for why this is
    // resolved here rather than only inside the loop.
    let peer_endpoint_id = link.remote().endpoint_id();
    let (permit_tx, permit_rx) = mpsc::channel(SCOPED_SYNC_ATTACHMENT_PERMIT_COMMAND_CAPACITY);
    let queue = WriterQueue::with_cancellation(cancel.child_token());
    let writer = queue.cut_handle();
    let serving = ServingWindow::default();
    let task_serving = serving.clone();
    let task = tokio::spawn(async move {
        let _completion = ScopedCompletion::new(&app, room_id);
        run_scoped_sync_loop(
            &app,
            room_id,
            peer_account_id,
            peer_device,
            queue,
            send,
            recv,
            &link,
            &task_cancel,
            &device,
            permit_rx,
            task_opening,
            task_serving,
        )
        .await
    });
    ScopedSyncHandle {
        opening,
        cancel,
        task,
        writer,
        permit_requests: permit_tx,
        peer_endpoint_id,
        peer_device,
        serving,
        joined: false,
        seeder_permit: None,
    }
}

/// Refuses an ordinary member over this room's inbound fan-out cap (ADR
/// 0055 plan slices S27 and S27c, decision 24:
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
/// by this cap, reaches this call only on a serving-only app (multi-account
/// Seeder), which never acts as a join issuer. Best-effort, exactly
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

/// How long after a step met this device's own unfinished work the session's
/// timed steps are due again ([`LocalWait`]).
const SCOPED_SYNC_LOCAL_WAIT: Duration = Duration::from_secs(1);

/// Whether `error` says only that this device's own work is not done yet --
/// permission or index work of the room waits, another writer changed what a
/// step had read -- which no peer caused and time settles. A peer's protocol
/// violation, a link's end and a store's failure are none of these.
fn waits_locally(error: &ScopedSyncError) -> bool {
    use hub_store::PeerGovernanceStoreError;
    matches!(
        error,
        ScopedSyncError::App(
            ScopedRoomError::Pending { .. }
                | ScopedRoomError::ActionAdmissionUnavailable
                | ScopedRoomError::PeerGovernance(
                    PeerGovernanceStoreError::FrontierChanged
                        | PeerGovernanceStoreError::RefreshInProgress,
                )
        )
    )
}

/// SYNC-ROBUST: no local wait ends a session. A step of the loop that meets
/// one ([`waits_locally`]) is left undone: its own timer, the repairs, the
/// next anti-entropy round or the sweep that follows the room's permission
/// work does it again. The timed steps hold off for
/// [`SCOPED_SYNC_LOCAL_WAIT`] meanwhile, so one still due never spins the
/// loop.
#[derive(Default)]
struct LocalWait(Option<tokio::time::Instant>);

impl LocalWait {
    /// What `step` came to, `None` when it waits locally.
    fn keep<T>(
        &mut self,
        step: &'static str,
        result: Result<T, ScopedSyncError>,
    ) -> Result<Option<T>, ScopedSyncError> {
        match result {
            Ok(done) => Ok(Some(done)),
            Err(error) if waits_locally(&error) => {
                tracing::debug!(
                    step,
                    ?error,
                    "scoped sync: a step waits on this device's own work; the session goes on"
                );
                self.0 = Some(tokio::time::Instant::now() + SCOPED_SYNC_LOCAL_WAIT);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Until when the timed steps hold off, while they do at `now`.
    fn until(&self, now: tokio::time::Instant) -> Option<tokio::time::Instant> {
        self.0.filter(|until| *until > now)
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
/// `reader.abort()` at each one -- and, test round 1 N2, so the session's
/// writer task ends with it once the loop no longer waits for it, rather
/// than writing on, detached, what it still holds.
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
    #[cfg(feature = "swarm-hooks")] trace_context: Option<super::sync_trace::Context>,
) -> (
    mpsc::Receiver<Result<RoomScopedFrameRead, ScopedSyncError>>,
    AbortOnDrop,
) {
    let (frame_tx, frame_rx) = mpsc::channel(1);
    let task = tokio::spawn(async move {
        let mut recv = recv;
        loop {
            let outcome = read_next_frame(&mut recv, SCOPED_SYNC_FRAME_READ_TIMEOUT).await;
            #[cfg(feature = "swarm-hooks")]
            if let Some(context) = trace_context {
                match &outcome {
                    Ok(read) => {
                        if let Some(metadata) =
                            read.frame.as_ref().and_then(super::sync_trace::metadata)
                        {
                            super::sync_trace::frame(context, "read_decoded", &metadata, &());
                        }
                    }
                    Err(error) => super::sync_trace::state(
                        Some(context.room),
                        None,
                        "read_error",
                        &(context.queue, error),
                    ),
                }
            }
            let stop = outcome.is_err();
            if frame_tx.send(outcome).await.is_err() || stop {
                return;
            }
        }
    });
    (frame_rx, AbortOnDrop(task))
}

/// One `run_scoped_sync_loop_body` iteration's outcome, produced *inside*
/// the [`SCOPED_SYNC_LOOP_STEP_TIMEOUT`]-bounded `select!` and matched on
/// *outside* it, so every `return`/error path below runs unconditionally
/// rather than racing the timeout a second time.
// The hot select loop moves its bounded received frame inline without a heap allocation per step.
#[allow(clippy::large_enum_variant)]
enum LoopStep {
    Cancelled,
    LinkClosed(ScopedLinkClosed),
    WriterFailed(ScopedSyncError),
    Tick,
    OpeningRefresh,
    BundleDue,
    ReactionDue,
    HistoryDue,
    HistoryWake,
    HistoryCapacity,
    /// The timed steps held off for a local wait are due again
    /// ([`LocalWait`]).
    LocalWaitOver,
    ReportChanged,
    Frame(Option<Result<RoomScopedFrameRead, ScopedSyncError>>),
    /// ADR 0055 plan slice S23c2a: one command from this session's own
    /// `permit_commands` channel; `None` once every sender (every
    /// [`ScopedSyncHandle`]/[`AttachmentPermitRequester`] this session's
    /// handle was ever cloned into) has been dropped.
    PermitCommand(Option<SessionRequestCommand>),
    /// Plan slice S44e: topics the peer may read now and could not before
    /// (`gossip::PeerTopicsWatch`).
    TopicsGained(BTreeSet<RoomScopeId>),
    /// SR-A1: the room gave a topic pull's claim back
    /// ([`RepairSession::claims_returned`]); `false` once the room's sender
    /// is gone.
    ClaimsReturned(bool),
}

/// Runs the ordinary sync loop to completion over an already-established
/// stream (ADR 0055 plan slice S26): hands `send` to `queue`'s own writer
/// task for the rest of this call, drives [`run_scoped_sync_loop_body`] over
/// that queue instead of `send` directly, then -- whatever that returns --
/// enqueues a best-effort close frame for any error it does not already
/// report as a clean `DONE` (`close_code_for`), drops the queue so the writer
/// task drains and ends, and waits (bounded by
/// [`SCOPED_SYNC_FRAME_WRITE_TIMEOUT`]) for it to do so -- so by the time
/// this call returns, any close frame it enqueued has already had its chance
/// to reach the peer. A writer the peer still holds past that bound is
/// aborted (test round 1, N2): what it held was queued under the authority
/// the peer had then. The session registers with its room's gossip driver
/// (ADR 0055 plan slices M11c and M11d) before the body runs -- before the
/// loop reads a frame, so the topics its peer may read are known first --
/// and leaves it once its queue is gone.
// Keep this session's authenticated identity, transport ownership and command channel explicit.
#[allow(clippy::too_many_arguments)]
async fn run_scoped_sync_loop(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer_device: (DeviceId, u32),
    queue: WriterQueue,
    send: ScopedSendStream,
    recv: ScopedRecvStream,
    link: &Arc<dyn ScopedLink>,
    cancel: &CancellationToken,
    device: &Arc<DeviceKeyBundle>,
    permit_commands: mpsc::Receiver<SessionRequestCommand>,
    opening: Opening,
    serving: ServingWindow,
) -> Result<(), ScopedSyncError> {
    let (failure_tx, failure_rx) = mpsc::unbounded_channel();
    // SP-4: delivery evidence for a peer of another account leaves only once
    // what it names is on this device's disk (`super::writer`). The local
    // account's own devices never count it (`super::delivery`).
    if app.scoped_room_runtime.local_account_id(app.store()).ok() != Some(peer_account_id) {
        queue.gate_evidence(
            super::relayed_flush::DurabilityGate::new(app),
            peer_account_id,
        );
    }
    #[cfg(feature = "swarm-hooks")]
    queue.set_trace_context(super::sync_trace::Context {
        room: room_id,
        local_device: device.device_id(),
        peer: peer_account_id,
        endpoint: link.remote().endpoint_id(),
        queue: 0,
    });
    #[cfg(test)]
    if let Some(frame) = app.scoped_room_runtime.first_control.lock().unwrap().take() {
        queue.enqueue_control(frame)?;
    }
    let mut writer_task = AbortOnDrop(queue.start(send, failure_tx));
    // Test round 1, T33: a session shows the peer reachable, so whatever this
    // account still owes it -- a friend request, an acceptance -- goes now,
    // its backoff reset.
    if let Ok(local_account) = app.scoped_room_runtime.local_account_id(app.store()) {
        app.signal_delivery_retry(local_account, peer_account_id);
    }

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
            let viewing =
                viewing::SessionViewing::join(app, room_id, peer_account_id, &gossip, &queue)?;
            let holders = attachment_holders::SessionHolders::join(
                app,
                room_id,
                peer_account_id,
                &gossip,
                &queue,
            );
            let app_live =
                app_live::SessionAppLive::join(app, room_id, peer_account_id, &gossip, &queue);
            Ok((
                gossip, voice, presence, profiles, viewing, holders, app_live,
            ))
        });
    let (registrations, result) = match joined {
        Ok((gossip, voice, presence, profiles, viewing, holders, app_live)) => {
            // Backpressure can suspend frame handling outside the loop's select.
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    queue.enqueue_close(RoomScopedCloseCode::DONE);
                    Ok(())
                },
                closed = link.closed() => Err(ScopedSyncError::LinkClosed(closed)),
                result = run_scoped_sync_loop_body(
                app,
                room_id,
                peer_account_id,
                peer_device,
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
                &viewing,
                &holders,
                &app_live,
                opening,
                serving,
            )
                => result,
            };
            (
                Some((
                    gossip, voice, presence, profiles, viewing, holders, app_live,
                )),
                result,
            )
        }
        Err(error) => (None, Err(error)),
    };

    if let Err(ref error) = result
        && let Some(code) = close_code_for(error)
    {
        queue.enqueue_close(code);
    }
    // `run_scoped_sync_loop_body` and everything it called only ever
    // borrowed `queue`, never cloned it (there is nothing to clone: this
    // is its one and only owner, and the room's gossip driver holds it only
    // weakly, upgrading it for one send at a time), so dropping it here is
    // what lets the writer task end once it has drained the close frame
    // just enqueued, if any.
    drop(queue);
    // Unregisters this session from its room's gossip driver, voice
    // presence, online presence, viewing and holder books, if it registered
    // at all.
    drop(registrations);
    // Past the bound, dropping `writer_task` aborts the writer.
    let _ = tokio::time::timeout(SCOPED_SYNC_FRAME_WRITE_TIMEOUT, &mut writer_task.0).await;
    result
}

// Session services and their borrowed queues remain explicit at the loop boundary.
#[allow(clippy::too_many_arguments)]
async fn run_scoped_sync_loop_body(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer_device: (DeviceId, u32),
    queue: &WriterQueue,
    recv: ScopedRecvStream,
    link: &Arc<dyn ScopedLink>,
    cancel: &CancellationToken,
    mut failure_rx: mpsc::UnboundedReceiver<ScopedSyncError>,
    device: &Arc<DeviceKeyBundle>,
    mut permit_commands: mpsc::Receiver<SessionRequestCommand>,
    gossip: &gossip::SessionGossip,
    voice: &voice_presence::SessionVoice,
    presence: &space_presence::SessionPresence,
    profiles: &member_profiles::SessionMemberProfiles,
    viewing: &viewing::SessionViewing,
    holders: &attachment_holders::SessionHolders,
    app_live: &app_live::SessionAppLive,
    opening: Opening,
    serving: ServingWindow,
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
    // Plan slice P1: what this session learns of its peer's operations and
    // heads rounds -- see `PeerKnowledge` -- starting with the digests the
    // opening round sends it (ADR 0055 plan slice S46g).
    let mut peer = PeerKnowledge::default();
    if super::history_backfill::ACTIVATED {
        peer.history_session = Some(HistorySession::new(app, room_id, peer_account_id));
    }
    let history_wake = app.scoped_room_runtime.history_backfill().wake(room_id);
    peer.opening = opening;
    peer.serving = serving;
    send_opening(
        app,
        room_id,
        peer_account_id,
        queue,
        gossip,
        &mut peer,
        true,
    )
    .await?;
    // SR-A1: this session's part in its room's repairs and topic pulls
    // (`super::repair`), which ask its peer for what they want of it, and
    // which it leaves when it ends.
    let repair = app.scoped_room_runtime.repairs().join(
        room_id,
        peer_account_id,
        queue,
        Some(gossip.readers()),
    );
    // Plan slice S44e: the topics the peer comes to read from here on, for
    // which the voice and presence parts catch up on what they send as the
    // session starts -- a device joining a Space starts this session before
    // it holds the Space's state, so its peer reads nothing there yet.
    let mut peer_topics = gossip.watch_peer_topics();
    // SR-A1: the claims the room gives back, at which the heads this session
    // parked behind another session's pull go ahead -- a pull cut short by
    // its session's end included, which no frame of this one tells of.
    let mut claims_returned = repair.claims_returned();
    // Webxdc S6r2: app rooms opened from now on are pulled by this session at once.
    let (mut lanes_requested, _) = repair.lane_requests_after(u64::MAX);
    let mut claims_open = true;
    // Plan slice V4: the states of every voice channel both sides read.
    voice.request_channels(queue)?;
    // Plan slice S44e: this device's presence state, and a request for the
    // peer's while the Space's book is cold.
    presence.start(queue);
    // Plan slice S47b: this device's member profile card.
    profiles.start(queue);
    // #51: the reaction states of the newest messages, by summary.
    super::reaction_sync::session_started(app, room_id, peer_account_id, queue, None);
    super::poll_sync::session_started(app, room_id, peer_account_id, queue, None);
    // P-PRESENCE-SCALE D2 and D4: the channel this device views, and the
    // mention notices waiting for this peer.
    viewing.tell(queue);
    // Yapps realtime: the instances this device is live in, and who else is.
    app_live.tell(queue);
    // Soundboard: the Space sound clips this device holds.
    holders.tell_sounds(queue);
    mention_notice::session_started(app, room_id, peer_account_id, queue)?;
    super::bot_interactions::session_started(app, room_id, peer_account_id, queue);
    join_request_relay::session_started(app, room_id, peer_account_id, queue);
    super::reporting::session_changed(app, room_id, peer_account_id, queue, true);
    let mut local_wait = LocalWait::default();
    // ADR 0055 plan slice S46g: the channel objects this device reads and
    // does not hold, which its history's widening leaves it without.
    local_wait.keep(
        "objects",
        want_objects(app, room_id, peer_account_id, &mut peer),
    )?;
    local_wait.keep(
        "pulls",
        advance_pulls(app, room_id, queue, &repair, &mut peer),
    )?;

    // The first anti-entropy round (ADR 0055 plan slice M11e: digests) is one
    // full interval from now: the opening digests immediately above already
    // reconcile everything this side holds now. `interval_at`
    // (rather than `interval`) makes this deliberate -- this interval's own
    // first tick is never meant to fire immediately, sidestepping the
    // ambiguity above entirely instead of merely working around it.
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
        SCOPED_SYNC_ANTI_ENTROPY_INTERVAL,
    );
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let (mut frame_rx, _reader) = spawn_frame_reader(
        recv,
        #[cfg(feature = "swarm-hooks")]
        queue.trace_context(),
    );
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
    // R-FRIEND-1: the one member invite request this session awaits an
    // answer for, if any, dropped with it the same way.
    let mut pending_member_invite: Option<([u8; 16], MemberInviteReply)> = None;
    // #170: the sealed registration this session awaits `WakeRegistered`
    // for, by the Space (one session serves one Space).
    let mut pending_space_wake: BTreeMap<
        RoomId,
        oneshot::Sender<Option<super::space_wake::SpaceWakeAck>>,
    > = BTreeMap::new();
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
    // SPC-02: the first completed opening exchange in this room since the process started ends
    // the "catching up" refusal and wakes an open channel view once. A persistent session never
    // ends, so the visit-end check in `session_runtime` alone would miss it.
    let mut room_exchange_noted = false;
    loop {
        if !room_exchange_noted && peer.opening.exchanged() {
            room_exchange_noted = true;
            if app.scoped_room_runtime.note_room_exchanged(room_id) {
                let _ = app.publish_state_invalidation(
                    local_account_id,
                    [crate::StateInvalidationScope::SpaceChannels { room_id }],
                );
            }
        }
        if !peer.opening_settled && peer.opening.status() == OpeningStatus::Complete {
            peer.opening_settled = true;
            opening_settled(app, device, room_id, peer_account_id);
        }
        pending_permit_requests.retain(|_, reply| !reply.is_closed());
        pending_space_wake.retain(|_, reply| !reply.is_closed());
        if pending_member_invite
            .as_ref()
            .is_some_and(|(_, reply)| reply.is_closed())
        {
            pending_member_invite = None;
        }
        // Every branch below is already bounded on its own (a timer, or
        // real non-timer work raced against one); this outer timeout is a
        // defensive backstop so a step that unexpectedly never resolves --
        // for any reason, including one this module's author did not
        // anticipate -- surfaces as a typed `Protocol` error here, at this
        // exact step, instead of hanging the session silently.
        let waits_until = local_wait.until(tokio::time::Instant::now());
        let bundle_due = next_bundle_due(&peer);
        let reaction_due = peer
            .reaction_continuations
            .values()
            .map(|(due, _)| *due)
            .chain(peer.poll_continuations.values().map(|(due, _)| *due))
            .min();
        let history_due = peer.history_session.as_ref().and_then(|session| {
            app.scoped_room_runtime.history_backfill().next_due(
                room_id,
                session.id,
                tokio::time::Instant::now(),
            )
        });
        let history_active = peer.history_session.is_some();
        let history_blocked = peer.history_session.as_ref().is_some_and(|session| {
            app.scoped_room_runtime
                .history_backfill()
                .waits_for_capacity(room_id, session.id)
        });
        let step = tokio::time::timeout(SCOPED_SYNC_LOOP_STEP_TIMEOUT, async {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => LoopStep::Cancelled,
                closed = link.closed() => LoopStep::LinkClosed(closed),
                // ADR 0055 plan slice S26: a truly dead peer (one that
                // accepts no byte from this session's own writer task for
                // `writer::SCOPED_SYNC_WRITE_STALL_LIMIT`) must still end
                // this session -- see the module doc's "Writer task".
                // `recv()` on an already-closed channel (the writer ended
                // cleanly, which only happens after this loop has already
                // returned) never actually races this arm in practice; the
                // fallback error only guards a writer task that panicked
                // instead of reporting through `failure_tx`.
                failure = failure_rx.recv() => LoopStep::WriterFailed(failure.unwrap_or(
                    ScopedSyncError::Protocol("writer task ended without reporting an error"),
                )),
                work = async { tokio::select! {
                _ = queue.reports().changes() => LoopStep::ReportChanged,
                _ = interval.tick() => LoopStep::Tick,
                _ = app.sibling_wake.catchup.notified() => LoopStep::Tick,
                _ = wait_history_due(waits_until) => LoopStep::LocalWaitOver,
                // A step that waits on this device's own work is due again
                // only once its wait is over.
                _ = peer.opening.refresh_due(), if waits_until.is_none() => {
                    LoopStep::OpeningRefresh
                }
                _ = wait_bundle_due(bundle_due), if waits_until.is_none() => LoopStep::BundleDue,
                _ = wait_history_due(reaction_due) => LoopStep::ReactionDue,
                _ = wait_history_due(history_due), if history_active && waits_until.is_none() => {
                    LoopStep::HistoryDue
                }
                _ = history_wake.notified(), if history_active => LoopStep::HistoryWake,
                _ = queue.capacity_changed(), if history_blocked => LoopStep::HistoryCapacity,
                next = frame_rx.recv() => LoopStep::Frame(next),
                // Never ready once its watch's sender is gone, which the
                // watch itself keeps alive, so this arm cannot spin.
                gained = peer_topics.gained() => LoopStep::TopicsGained(gained),
                // Disabled once its sender is gone, so a closed watch cannot
                // spin the loop.
                returned = claims_returned.changed(), if claims_open => {
                    LoopStep::ClaimsReturned(returned.is_ok())
                }
                // Fair work selection: continuously ready peer frames cannot
                // starve topic access gains or caller permit commands. Terminal
                // cancellation/link/writer failures retain outer priority.
                command = permit_commands.recv(), if !permit_commands_closed => {
                    LoopStep::PermitCommand(command)
                }
                } } => work,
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
            LoopStep::LocalWaitOver => {}
            LoopStep::OpeningRefresh => {
                let before = peer.opening.status();
                let snapshot = peer.opening.local_snapshot();
                let scopes = visible_scopes_for_peer(app, room_id, peer_account_id)?;
                let topics = scope_topics(&scopes)?;
                let changed = topics.len() != snapshot.len()
                    || topics.iter().any(|topic| {
                        topic_heads_digest(app.store(), room_id, *topic).ok()
                            != snapshot.get(topic).copied()
                    });
                if changed && peer.opening.status() != OpeningStatus::Unknown {
                    answered_digests.clear();
                    local_wait.keep(
                        "opening",
                        send_opening(
                            app,
                            room_id,
                            peer_account_id,
                            queue,
                            gossip,
                            &mut peer,
                            false,
                        )
                        .await,
                    )?;
                } else {
                    peer.opening.clear_refresh();
                }
                local_wait.keep(
                    "opening",
                    compare_received_opening(app, room_id, gossip, &mut peer),
                )?;
                local_wait.keep(
                    "pulls",
                    advance_pulls(app, room_id, queue, &repair, &mut peer),
                )?;
                if before != peer.opening.status() {
                    app.scoped_room_runtime
                        .runtime_events()
                        .publish(super::registry::ScopedRuntimeEvent::Room(room_id));
                }
            }
            LoopStep::HistoryDue | LoopStep::HistoryWake => {
                local_wait.keep(
                    "ranged history",
                    drive_ranged_history(
                        app,
                        room_id,
                        queue,
                        &mut peer,
                        &repair,
                        &mut authority_relay,
                    ),
                )?;
            }
            LoopStep::HistoryCapacity => {
                if let Some(session) = &peer.history_session {
                    app.scoped_room_runtime
                        .history_backfill()
                        .unblocked(room_id, session.id);
                }
                local_wait.keep(
                    "ranged history",
                    drive_ranged_history(
                        app,
                        room_id,
                        queue,
                        &mut peer,
                        &repair,
                        &mut authority_relay,
                    ),
                )?;
            }
            LoopStep::ReactionDue => {
                let now = tokio::time::Instant::now();
                let ready: Vec<_> = peer
                    .reaction_continuations
                    .iter()
                    .filter_map(|(topic, (due, _))| (*due <= now).then_some(*topic))
                    .collect();
                for topic in ready {
                    let (_, next) = peer
                        .reaction_continuations
                        .remove(&topic)
                        .expect("due continuation");
                    if gossip.peer_may_read(&topic) {
                        let queued = queue.enqueue_live(RoomScopedFrame {
                            version: WireVersion::new(),
                            kind: RoomScopedFrameKind::ReactionStatesWant {
                                topic,
                                targets: next.targets.clone(),
                                cursor: Some(next.cursor),
                                ext: Default::default(),
                            },
                        })?;
                        if !queued {
                            peer.reaction_continuations
                                .insert(topic, (now + Duration::from_secs(1), next));
                        }
                    }
                }
                let ready: Vec<_> = peer
                    .poll_continuations
                    .iter()
                    .filter_map(|(topic, (due, _))| (*due <= now).then_some(*topic))
                    .collect();
                for topic in ready {
                    let (_, cursor) = peer
                        .poll_continuations
                        .remove(&topic)
                        .expect("due poll continuation");
                    if gossip.peer_may_read(&topic) {
                        let targets =
                            hub_core::room_scoped_session::RoomScopedPollTargets::new(vec![
                                hub_core::room_scoped_session::RoomScopedPollSummary {
                                    target: cursor.target,
                                    definition_digest: None,
                                    votes: (0, [0; 16]),
                                    ended_at_ms: None,
                                },
                            ])
                            .expect("one target fits");
                        let queued = queue.enqueue_live(RoomScopedFrame {
                            version: WireVersion::new(),
                            kind: RoomScopedFrameKind::PollStatesWant {
                                topic,
                                targets,
                                cursor: Some(cursor),
                                ext: Default::default(),
                            },
                        })?;
                        if !queued {
                            peer.poll_continuations
                                .insert(topic, (now + Duration::from_secs(1), cursor));
                        }
                    }
                }
            }
            LoopStep::BundleDue => {
                local_wait.keep(
                    "key bundles",
                    drive_bundle_due(
                        app,
                        room_id,
                        device,
                        queue,
                        &mut peer,
                        tokio::time::Instant::now(),
                    ),
                )?;
            }
            LoopStep::ReportChanged => {
                super::reporting::session_changed(app, room_id, peer_account_id, queue, false);
            }
            LoopStep::Tick => {
                queue.reports().tick(
                    super::voice_presence::presence_now_ms().unwrap_or(0),
                    tokio::time::Instant::now(),
                );
                answered_digests.clear();
                local_wait.keep(
                    "digests",
                    send_all_digests(app, room_id, peer_account_id, queue, gossip, &mut peer),
                )?;
                // ADR 0055 plan slice S27a: piggybacks on the existing
                // anti-entropy tick rather than a dedicated timer -- see
                // the module doc's "Account authority relay".
                local_wait.keep(
                    "authorities",
                    retry_stale_authority_requests(app, room_id, queue, &mut authority_relay),
                )?;
                // Recheck parked history even if its index-ready wake was missed.
                app.scoped_room_runtime
                    .history_backfill()
                    .index_room_ready(app, room_id);
                local_wait.keep(
                    "ranged history",
                    drive_ranged_history(
                        app,
                        room_id,
                        queue,
                        &mut peer,
                        &repair,
                        &mut authority_relay,
                    ),
                )?;
                // ADR 0055 plan slice S46g: objects a widened history now
                // reads -- every topic whose objects-only pulls ran out
                // tried again from its start, since the peer may have come
                // to hold them -- and the pulls whose turn came.
                peer.retry_objects();
                local_wait.keep(
                    "objects",
                    want_objects(app, room_id, peer_account_id, &mut peer),
                )?;
                local_wait.keep(
                    "pulls",
                    advance_pulls(app, room_id, queue, &repair, &mut peer),
                )?;
                local_wait.keep(
                    "parked heads",
                    release_parked_heads(app, gossip, &repair, &mut peer),
                )?;
                // SYNC-ROBUST: a member profile greeting the writer refused
                // goes out again.
                profiles.retry(queue);
                // P-PRESENCE-SCALE D2: the viewing notice, renewed.
                viewing.tell(queue);
                // Yapps realtime: live notices renewed, cover asked again.
                app_live.tell(queue);
            }
            LoopStep::Frame(next) => {
                let RoomScopedFrameRead {
                    frame,
                    not_understood,
                } = next.ok_or(ScopedSyncError::Protocol(
                    "scoped sync frame reader ended without a final error",
                ))??;
                // P-FORWARD-COMPAT: what the frame carried that this build
                // does not know arrived all the same: no repair waits for it,
                // and this session asks its peer for none of it again. It is
                // held for no range's page to land: this build never stores it.
                repair.arrived(&not_understood, &[]);
                peer.note_not_understood(&not_understood);
                let Some(frame) = frame else {
                    continue;
                };
                #[cfg(feature = "swarm-hooks")]
                if let Some(context) = queue.trace_context()
                    && let Some(metadata) = super::sync_trace::metadata(&frame)
                {
                    super::sync_trace::frame(context, "frame_dispatch", &metadata, &());
                }
                let may_change_snapshot = matches!(&frame.kind,
                    RoomScopedFrameKind::OpsPush { ops, .. } if !ops.as_slice().is_empty())
                    || matches!(&frame.kind, RoomScopedFrameKind::GossipPush { entries, .. } if !entries.as_slice().is_empty());
                let outcome = local_wait.keep(
                    "frame",
                    handle_inbound_frame(
                        app,
                        room_id,
                        peer_account_id,
                        peer_device,
                        peer_endpoint_id,
                        queue,
                        frame,
                        &not_understood,
                        &mut chase_budget,
                        device,
                        &mut pending_permit_requests,
                        &mut pending_member_invite,
                        &mut pending_space_wake,
                        &mut authority_relay,
                        &mut answered_digests,
                        &mut peer,
                        &mut delivery,
                        gossip,
                        &repair,
                        voice,
                        presence,
                        profiles,
                        viewing,
                        holders,
                        app_live,
                    )
                    .await,
                )?;
                match outcome {
                    None | Some(LoopControl::Continue) => {}
                    Some(LoopControl::Stop) => return Ok(()),
                }
                if may_change_snapshot {
                    peer.opening.request_refresh();
                }
                local_wait.keep(
                    "ranged history",
                    drive_ranged_history(
                        app,
                        room_id,
                        queue,
                        &mut peer,
                        &repair,
                        &mut authority_relay,
                    ),
                )?;
                local_wait.keep(
                    "pulls",
                    advance_pulls(app, room_id, queue, &repair, &mut peer),
                )?;
                local_wait.keep(
                    "parked heads",
                    release_parked_heads(app, gossip, &repair, &mut peer),
                )?;
            }
            LoopStep::PermitCommand(command) => match command {
                Some(SessionRequestCommand::Request {
                    origin_operation_id,
                    chunk_ranges,
                    nonce,
                    reply,
                    deadline,
                }) => {
                    if reply.is_closed() || tokio::time::Instant::now() >= deadline {
                        continue;
                    }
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
                                chunk_ranges,
                            },
                        };
                        // ADR 0055 plan slice S23c2a: a permit request is
                        // must-deliver, never a droppable live push -- see
                        // `WriterQueue::enqueue_required`'s own doc and the
                        // module doc's "Writer task": silently dropping
                        // this would strand this session's own caller
                        // waiting on a request the peer never actually saw.
                        // A request the writer refused past its reply cap
                        // was never sent: `reply` simply drops, which its
                        // caller sees as the session's "session ended"
                        // outcome, and it asks again.
                        if queue.enqueue_required(frame)? {
                            pending_permit_requests.insert(nonce, reply);
                        }
                    }
                }
                Some(SessionRequestCommand::Cancel { nonce }) => {
                    pending_permit_requests.remove(&nonce);
                }
                Some(SessionRequestCommand::MemberInvite {
                    nonce,
                    reply,
                    deadline,
                }) => {
                    if reply.is_closed() || tokio::time::Instant::now() >= deadline {
                        continue;
                    }
                    if pending_member_invite.is_some() {
                        let _ = reply.send(Err(ScopedMemberInviteError::TooManyOutstanding));
                    } else {
                        let frame = RoomScopedFrame {
                            version: WireVersion::new(),
                            kind: RoomScopedFrameKind::MemberInviteRequest { nonce },
                        };
                        // Must-deliver like a permit request: a request the
                        // writer refused was never sent, and `reply` drops.
                        if queue.enqueue_required(frame)? {
                            pending_member_invite = Some((nonce, reply));
                        }
                    }
                }
                Some(SessionRequestCommand::CancelMemberInvite { nonce }) => {
                    if pending_member_invite
                        .as_ref()
                        .is_some_and(|(pending, _)| *pending == nonce)
                    {
                        pending_member_invite = None;
                    }
                }
                Some(SessionRequestCommand::SpaceWake {
                    revision,
                    registration,
                    reply,
                }) => {
                    if reply.is_closed() {
                        continue;
                    }
                    let frame = RoomScopedFrame {
                        version: WireVersion::new(),
                        kind: RoomScopedFrameKind::WakeRegister {
                            revision,
                            registration,
                            ext: Default::default(),
                        },
                    };
                    if queue.enqueue_required(frame)? {
                        pending_space_wake.insert(room_id, reply);
                    } else {
                        let _ = reply.send(None);
                    }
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
                peer.opening.request_refresh();
                voice.topics_gained(&gained, queue)?;
                presence.topics_gained(&gained, queue);
                profiles.topics_gained(&gained, queue);
                super::poll_sync::session_started(
                    app,
                    room_id,
                    peer_account_id,
                    queue,
                    Some(&gained),
                );
                super::reaction_sync::session_started(
                    app,
                    room_id,
                    peer_account_id,
                    queue,
                    Some(&gained),
                );
                viewing.tell(queue);
                app_live.tell(queue);
                // ADR 0055 plan slice S46g: the peer's newly readable topics
                // are compared by digest, or pulled whole while this device
                // holds nothing of them.
                local_wait.keep(
                    "gained topics",
                    open_gained_topics(app, room_id, queue, gossip, &mut peer, &gained),
                )?;
                local_wait.keep(
                    "pulls",
                    advance_pulls(app, room_id, queue, &repair, &mut peer),
                )?;
            }
            LoopStep::ClaimsReturned(open) => {
                claims_open = open;
                let (serial, opened) = repair.lane_requests_after(lanes_requested);
                lanes_requested = serial;
                for topic in opened {
                    if gossip.peer_may_read(&topic) {
                        peer.want_pull(topic, RoomScopedTopicPullPart::LANES);
                    }
                }
                local_wait.keep(
                    "pulls",
                    advance_pulls(app, room_id, queue, &repair, &mut peer),
                )?;
                local_wait.keep(
                    "parked heads",
                    release_parked_heads(app, gossip, &repair, &mut peer),
                )?;
            }
        }
        let before = peer.opening.status();
        peer.opening.work_pending(
            !peer.pulls.is_empty()
                || !peer.wanted_pulls.is_empty()
                || !peer.unknown_heads.is_empty(),
        );
        send_opening_ack(queue, &peer)?;
        if before != peer.opening.status() {
            app.scoped_room_runtime
                .runtime_events()
                .publish(super::registry::ScopedRuntimeEvent::Room(room_id));
        }
    }
}

// Each frame handler receives the authenticated peer and independent per-session budgets/services.
#[allow(clippy::too_many_arguments)]
async fn handle_inbound_frame(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer_device: (DeviceId, u32),
    peer_endpoint_id: IrohEndpointId,
    queue: &WriterQueue,
    frame: RoomScopedFrame,
    not_understood: &[RoomOperationId],
    chase_budget: &mut ChaseBudget,
    device: &Arc<DeviceKeyBundle>,
    pending_permit_requests: &mut HashMap<RoomScopedAttachmentPermitNonce, AttachmentPermitReply>,
    pending_member_invite: &mut Option<([u8; 16], MemberInviteReply)>,
    pending_space_wake: &mut BTreeMap<
        RoomId,
        oneshot::Sender<Option<super::space_wake::SpaceWakeAck>>,
    >,
    authority_relay: &mut AuthorityRelayState,
    answered_digests: &mut BTreeSet<RoomScopeId>,
    peer: &mut PeerKnowledge,
    delivery: &mut delivery::SessionDelivery,
    gossip: &gossip::SessionGossip,
    repair: &RepairSession,
    voice: &voice_presence::SessionVoice,
    presence: &space_presence::SessionPresence,
    profiles: &member_profiles::SessionMemberProfiles,
    viewing: &viewing::SessionViewing,
    holders: &attachment_holders::SessionHolders,
    app_live: &app_live::SessionAppLive,
) -> Result<LoopControl, ScopedSyncError> {
    #[cfg(test)]
    repair.note_frame(&frame);
    match frame.kind {
        RoomScopedFrameKind::Heads {
            scope,
            heads,
            page,
            ..
        } => {
            handle_heads(
                app,
                gossip,
                repair,
                peer,
                delivery,
                scope,
                heads.as_slice(),
                page,
            )?;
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
        RoomScopedFrameKind::OpsPush { ops, objects, ext } => {
            if let Some(catalog) = &ext.opening_catalog {
                let before = peer.opening.status();
                let fresh = peer.opening.take_page(catalog).map_err(|()| {
                    ScopedSyncError::Protocol("invalid opening catalog sequence")
                })?;
                if fresh {
                    compare_opening_entries(app, room_id, gossip, peer,
                        catalog.entries.as_slice().iter().map(|entry| (entry.topic, entry.digest)))?;
                    // Coalesce with any data received before the catalog; compare
                    // the actual store once before acknowledging this round.
                    peer.opening.request_refresh();
                    if peer.opening.status()!=before { app.scoped_room_runtime.runtime_events().publish(super::registry::ScopedRuntimeEvent::Room(room_id)); }
                    send_opening_ack(queue,peer)?;
                }
            }
            if let Some(round) = ext.opening_complete {
                let before=peer.opening.status();
                if !peer.opening.acknowledge(round) { return Err(ScopedSyncError::Protocol("invalid opening acknowledgement")); }
                if before!=peer.opening.status(){app.scoped_room_runtime.runtime_events().publish(super::registry::ScopedRuntimeEvent::Room(room_id));}
            }
            #[cfg(feature = "scale-lab")]
            crate::lab_support::record_operation_ingress(app, peer_account_id, "OpsPush", ops.as_slice().iter());
            // P-RANGED-HISTORY D3: what the peer holds only from a floor goes
            // to another peer.
            if let Some(chains) = &ext.not_held_below {
                repair.not_held(chains.as_slice());
            }
            // An answer naming only what the peer does not hold.
            if ops.as_slice().is_empty() {
                return Ok(LoopControl::Continue);
            }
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
                repair,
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
                    code: code.reader_code().code(),
                    retry_after_ms,
                })
            }
        }
        RoomScopedFrameKind::AttachmentPermitRequest {
            origin_operation_id,
            nonce,
            chunk_ranges,
        } => {
            serve_attachment_permit_request(
                app,
                room_id,
                peer_account_id,
                peer_endpoint_id,
                queue,
                origin_operation_id,
                chunk_ranges,
                nonce,
                device,
                peer,
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        // ADR 0055 plan slice S23c2a, decision 21: the answer to one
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
        // Review finding 2: see `super::key_wanted`.
        RoomScopedFrameKind::KeyWanted {
            topic,
            epoch_id,
            device_id,
            device_generation,
        } => {
            // Multi-account Seeder: a serving-only app neither stops counting the seals nor
            // seals again; another `manage_channels` device answers.
            if app.serving_only() {
                return Ok(LoopControl::Continue);
            }
            if let Some(channel_id) = super::key_wanted::disown(
                app,
                room_id,
                peer_account_id,
                topic,
                epoch_id,
                device_id,
                device_generation,
            ) {
                super::key_wanted::reseal(app, device, room_id, channel_id, peer_account_id);
            }
            Ok(LoopControl::Continue)
        }
        // #51: see `super::reaction_sync`. A state's signature and its
        // reactor's standing decide, never the peer that relays it; a peer
        // that may not read the channel is ignored.
        RoomScopedFrameKind::ReactionStates { topic, states, next } => {
            let exhausted = states.is_empty();
            if gossip.peer_may_read(&topic) {
                match app
                    .scoped_rooms()
                    .receive_reaction_states(room_id, states.into_inner())
                {
                    Ok(taken) => {
                        super::reaction_sync::forward(app, room_id, taken, Some(voice.session));
                    }
                    Err(error) => {
                        tracing::debug!(room = ?room_id, ?error, "scoped reactions: states not taken");
                    }
                }
            }
            if gossip.peer_may_read(&topic) && let Some(next) = next {
                // One continuation per topic, owned and cancelled by this session.
                let due = tokio::time::Instant::now()
                    + if exhausted { Duration::from_secs(1) } else { Duration::ZERO };
                match peer.reaction_continuations.get_mut(&topic) {
                    Some((scheduled, pending)) => {
                        *scheduled = (*scheduled).min(due);
                        *pending = next;
                    }
                    None => { peer.reaction_continuations.insert(topic, (due, next)); }
                }
            }
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::ReactionStatesWant { topic, targets, cursor, .. } => {
            if gossip.peer_may_read(&topic) {
                let targets: Vec<_> = targets
                    .as_slice()
                    .iter()
                    .map(|summary| (summary.target, Some((summary.count, summary.digest))))
                    .collect();
                super::reaction_sync::serve(
                    app,
                    room_id,
                    peer_account_id,
                    queue,
                    topic,
                    &targets,
                    &mut peer.reaction_answers,
                    cursor,
                );
            }
            Ok(LoopControl::Continue)
        }
        // Polls: see `super::poll_sync`. A record's signature and its
        // author's or voter's standing decide, never the peer that relays
        // it; a peer that may not read the channel is ignored.
        RoomScopedFrameKind::PollStates { topic, poll } => {
            if gossip.peer_may_read(&topic)
                && let Some(channel_id) = super::poll_sync::channel_of(app, room_id, topic)
                && let Ok(Some(accepted)) = app
                    .scoped_rooms()
                    .receive_poll_states(device, room_id, channel_id, poll.clone())
            {
                super::poll_sync::forward(
                    app,
                    room_id,
                    vec![super::poll_sync::from_wire(accepted)],
                    Some(voice.session),
                );
            }
            if gossip.peer_may_read(&topic) && let Some(next) = poll.next {
                let due = tokio::time::Instant::now();
                peer.poll_continuations.insert(topic, (due, next));
            }
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::PollStatesWant {
            topic,
            targets,
            cursor,
            ..
        } => {
            if gossip.peer_may_read(&topic) {
                super::poll_sync::serve(
                    app,
                    room_id,
                    peer_account_id,
                    queue,
                    topic,
                    targets.as_slice(),
                    &mut peer.poll_answers,
                    cursor,
                );
            }
            Ok(LoopControl::Continue)
        }
        // R-FRIEND-1: see the module doc's "Member invite requests".
        RoomScopedFrameKind::MemberInviteRequest { nonce } => {
            serve_member_invite_request(app, room_id, peer_account_id, queue, nonce, device)?;
            Ok(LoopControl::Continue)
        }
        // An answer naming any nonce but the pending one is dropped, as an
        // unmatched permit response is.
        RoomScopedFrameKind::MemberInviteResponse { nonce, invite } => {
            if pending_member_invite
                .as_ref()
                .is_some_and(|(pending, _)| *pending == nonce)
                && let Some((_, reply)) = pending_member_invite.take()
            {
                let _ = reply.send(Ok(invite));
            }
            Ok(LoopControl::Continue)
        }
        // ADR 0055 plan slice S27a: see the module doc's "Account
        // authority relay" for the full request/serve/validate picture.
        // ADR 0062 R6: a peer's removal heads; an authority this device holds
        // older than one of them is fetched from the peer.
        RoomScopedFrameKind::AuthorityHeads { heads, .. } => {
            let local = app.scoped_rooms().local_account_id().ok();
            for head in heads.into_inner() {
                if Some(head.account_id) == local || head.account_id == peer_account_id {
                    continue;
                }
                let Ok(held) = app.scoped_rooms().resolve_authority(room_id, head.account_id)
                else {
                    continue;
                };
                let newer = held.current_manifest().manifest_id != head.manifest_id
                    && held.manifests().manifest(head.manifest_id).is_none();
                if newer {
                    request_authority_if_needed(queue, head.account_id, authority_relay)?;
                }
            }
            Ok(LoopControl::Continue)
        }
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
            let persisted = handle_authority_response_page(
                app,
                room_id,
                peer_account_id,
                peer_endpoint_id,
                account_id,
                nonce,
                page,
                authority_relay,
            )?;
            tracing::debug!(
                target: super::diag::JOIN,
                room = %crate::latency_trace::Short(room_id.as_bytes()),
                peer = %crate::latency_trace::Short(peer_account_id.as_bytes()),
                account = %crate::latency_trace::Short(account_id.as_bytes()),
                persisted,
                "authority request: answer page"
            );
            if persisted {
                readmit_after_authority(
                    app,
                    room_id,
                    peer_account_id,
                    queue,
                    chase_budget,
                    authority_relay,
                    delivery,
                    gossip,
                    repair,
                    peer,
                )
                .await?;
            }
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce } => {
            tracing::debug!(
                target: super::diag::JOIN,
                room = %crate::latency_trace::Short(room_id.as_bytes()),
                peer = %crate::latency_trace::Short(peer_account_id.as_bytes()),
                account = %crate::latency_trace::Short(account_id.as_bytes()),
                "authority request: peer answered unavailable"
            );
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
            #[cfg(feature = "scale-lab")]
            crate::lab_support::record_operation_ingress(app, peer_account_id, "GossipPush", entries.as_slice().iter().map(|entry| &entry.operation));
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
                repair,
                delivery,
                topic,
                entries,
                objects.into_inner(),
                chase_budget,
                authority_relay,
                peer,
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::GossipIHave {
            topic,
            announcements,
        } => {
            let mut announced = announcements.into_inner();
            peer.note_held(announced.iter().map(|announcement| announcement.operation_id));
            announced.retain(|announcement| peer.may_ask(&announcement.operation_id));
            gossip.announced(topic, &announced).await;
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
            after,
        } => {
            presence.requested(topic, with_last_seen, after, queue)?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::PresenceRequestEnd { topic, next } => {
            presence.request_ended(topic, next, queue)?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::PresencePush { topic, entries } => {
            presence.pushed(topic, entries.into_inner());
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::PresenceIHave {
            topic,
            announcements,
        } => {
            presence.announced(topic, announcements.into_inner());
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::PresenceGraft {
            topic,
            state_id,
            round,
        } => {
            presence.grafted(topic, state_id, round);
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::PresencePrune { topic } => {
            presence.pruned(topic);
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::PresenceQuery { topic, accounts } => {
            presence.queried(topic, accounts.into_inner(), queue)?;
            Ok(LoopControl::Continue)
        }
        // Nothing on this device asks a `PresenceQuery` yet: the phone side
        // does (P-PRESENCE-SCALE D1).
        RoomScopedFrameKind::PresenceQueryAnswer { .. } => Ok(LoopControl::Continue),
        RoomScopedFrameKind::Typing { topic, signal } => {
            presence.typing(topic, signal);
            Ok(LoopControl::Continue)
        }
        // P-PRESENCE-SCALE D2: viewing notices (see the module doc's step 9).
        RoomScopedFrameKind::Viewing { topic, channel } => {
            viewing.received(topic, channel);
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::ViewersQuery { topic } => {
            viewing.queried(topic, queue)?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::Viewers { topic, viewers } => {
            viewing.answered(topic, viewers.into_inner());
            Ok(LoopControl::Continue)
        }
        // Yapps realtime: live notices, their questions and answers, and the
        // frames of a live session (`app_live`'s module doc).
        RoomScopedFrameKind::AppLive {
            channel,
            instance,
            live_id,
            on,
        } => {
            app_live.live(channel, instance, live_id, on);
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::AppLiveQuery { channel, instance } => {
            app_live.queried(channel, instance, queue);
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::AppLivePeers {
            channel,
            instance,
            accounts,
        } => {
            app_live.answered(channel, instance, accounts.into_inner());
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::AppLiveData(data) => {
            app_live.data(data);
            Ok(LoopControl::Continue)
        }
        // Bot interactions: a member's press, choice or Yapp call for this bot, and a bot's
        // reply to this device (`bot_interactions`' module doc).
        RoomScopedFrameKind::BotInteraction(interaction) => {
            super::bot_interactions::received(
                app,
                &super::bot_interactions::InteractionSession {
                    room_id,
                    peer: peer_account_id,
                    peer_device,
                    queue,
                    device,
                },
                interaction,
            );
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::BotInteractionReply(reply) => {
            super::bot_interactions::reply_received(app, room_id, peer_account_id, reply);
            Ok(LoopControl::Continue)
        }
        // Plan slice S47b: member names (see the module doc's step 10).
        RoomScopedFrameKind::MemberProfiles { topic, cards } => {
            profiles.received(topic, cards.into_inner());
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::MemberCardsRequest { topic, wanted } => {
            profiles.cards_requested(topic, wanted.into_inner(), queue)?;
            Ok(LoopControl::Continue)
        }
        // P-PRESENCE-SCALE D4: a mention notice (see the module doc's step
        // 11).
        RoomScopedFrameKind::MentionNotice {
            topic,
            operation_id,
        } => {
            mention_notice::received(
                app,
                room_id,
                peer_account_id,
                &gossip.readers(),
                topic,
                operation_id,
                queue,
            )?;
            Ok(LoopControl::Continue)
        }
        // P-ATTACHMENT-SWARM: a holder notice (see the module doc's step
        // 13).
        // 6e E1: join requests another device holding `invite` relays (see
        // the module doc's step 14).
        frame @ (RoomScopedFrameKind::ReportExchange { .. }
        | RoomScopedFrameKind::ReportRelay { .. }
        | RoomScopedFrameKind::ReportStatusRelay { .. }
        | RoomScopedFrameKind::ReportReceipt { .. }) => {
            super::reporting::received(app, room_id, peer_account_id, queue, frame).await;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::JoinRequestRelay { topic, entries, .. } => {
            join_request_relay::received(app, room_id, peer_account_id, topic, entries.into_inner());
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::ObjectHave { topic, objects } => {
            holders.received(topic, objects.into_inner());
            Ok(LoopControl::Continue)
        }
        // Soundboard: a Space sound holder notice (see the module doc's step
        // 13).
        RoomScopedFrameKind::SoundHave { topic, sounds } => {
            holders.received_sounds(topic, sounds.into_inner());
            Ok(LoopControl::Continue)
        }
        // P-KEY-BUNDLE: the parts this device holds of a bundle, as its
        // sealer or a custodian; a part not held is not sent.
        RoomScopedFrameKind::KeyBundleFetch { hash, parts } => {
            serve_key_bundle_parts(
                app,
                room_id,
                peer_account_id,
                queue,
                hash,
                parts.into_inner(),
            )
            .await?;
            Ok(LoopControl::Continue)
        }
        // P-KEY-BUNDLE: this device asks for no part until a rotation seals
        // by bundle (after P-KEY-BUNDLE KB2), so an unasked part is dropped.
        RoomScopedFrameKind::KeyBundlePart { hash,index,bytes } => {
            receive_bundle_part(app,room_id,device,queue,peer,hash,index,bytes.as_slice())?;
            Ok(LoopControl::Continue)
        },
        // P-SPACE-CHECKPOINTS SC4: a peer's checkpoint attestations, each
        // kept once it holds (`super::checkpoint`).
        RoomScopedFrameKind::HistoryPull(pull) => {
            answer_history_pull(app, room_id, peer_account_id, queue, peer, pull)?;
            Ok(LoopControl::Continue)
        }
        // RH3b owns matching outstanding requests, admission and local floor
        // installation. A reply alone cannot seed a floor or skip dependencies.
        RoomScopedFrameKind::HistoryPage(page) => {
            if let Some(session) = &peer.history_session {
                let _owned = app.scoped_room_runtime.history_backfill().receive(
                    room_id,
                    session.id,
                    page,
                    not_understood.to_vec(),
                    tokio::time::Instant::now(),
                )?;
            }
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::CheckpointAttestations { attestations, .. } => {
            let rooms = app.scoped_rooms();
            for attestation in attestations.as_slice() {
                if let Err(error) = rooms.keep_attestation(room_id, attestation) {
                    tracing::debug!(room = ?room_id, ?error, "scoped sync: an attestation failed");
                }
            }
            Ok(LoopControl::Continue)
        }
        // ADR 0055 plan slice S46g: topic pulls (see the module doc's "Topic
        // pulls").
        RoomScopedFrameKind::TopicPull(pull) => {
            let topic = pull.topic;
            if !pull.part.is_known() {
                let _queued = queue.enqueue_required(RoomScopedFrame {
                    version: WireVersion::new(),
                    kind: RoomScopedFrameKind::Unsupported { kind: 33 },
                })?;
                return Ok(LoopControl::Continue);
            }
            match serve_topic_pull_off_worker(app, room_id, peer_account_id, queue, peer, pull)
                .await
            {
                Err(ScopedSyncError::App(ScopedRoomError::Pending { .. })) => {
                    // No window was sent; retry after the owned index work settles.
                    pull_diag(room_id, peer_account_id, topic, "serve_pending", 0, false);
                    peer.served.remove(&topic);
                    send_pull_end(queue, topic, 0, false)?;
                }
                result => result?,
            }
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::TopicPullEnd {
            topic,
            sent,
            complete,
        } => {
            handle_topic_pull_end(
                app,
                room_id,
                peer_account_id,
                device,
                queue,
                repair,
                peer,
                topic,
                sent,
                complete,
            );
            Ok(LoopControl::Continue)
        }
        // Plan slice S37f (ADR 0055 decision 68): a peer this side
        // holds for a member asks to join -- a device of the account
        // recovered from its seed, or holding no state of the Space,
        // redeeming a link. It is told so, and gets this side's heads again
        // after the answer, since it drops what came before it. A ticket
        // holder's acceptance follows its request unasked, and is dropped.
        RoomScopedFrameKind::JoinRequest(..) => {
            answer_join_from_member(app, room_id, peer_account_id, device, queue, true, peer)
                .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::JoinLinkRequest { .. } => {
            answer_join_from_member(app, room_id, peer_account_id, device, queue, false, peer)
                .await?;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::JoinAccepted(_) if peer.join_acceptance_expected => {
            peer.join_acceptance_expected = false;
            Ok(LoopControl::Continue)
        }
        RoomScopedFrameKind::JoinAccepted(_)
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
        // #170: one member device's sealed registration. The waker answers
        // only after it verified and stored (or refused) it.
        RoomScopedFrameKind::WakeRegister {
            revision,
            registration,
            ..
        } => {
            let answer = app.scoped_rooms().answer_space_wake_register(
                device,
                room_id,
                peer_account_id,
                peer_device,
                revision,
                &registration,
                crate::push_registration::transport::wall_ms(),
            );
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::WakeRegistered {
                    room: room_id,
                    revision: answer.current,
                    state: answer.state,
                    ext: Default::default(),
                },
            };
            let _queued = queue.enqueue_required(frame)?;
            Ok(LoopControl::Continue)
        }
        // #170: the waker's answer to a registration this session sent.
        RoomScopedFrameKind::WakeRegistered {
            room,
            revision,
            state,
            ..
        } => {
            if room == room_id
                && let Some(reply) = pending_space_wake.remove(&room)
            {
                let ack = if state == hub_core::space_wake::SpaceWakeRegisteredState::STORED {
                    Some(super::space_wake::SpaceWakeAck::Stored { revision })
                } else if state == hub_core::space_wake::SpaceWakeRegisteredState::STALE {
                    Some(super::space_wake::SpaceWakeAck::Stale { current: revision })
                } else if state == hub_core::space_wake::SpaceWakeRegisteredState::REFUSED {
                    Some(super::space_wake::SpaceWakeAck::Refused)
                } else {
                    None
                };
                let _ = reply.send(ack);
            }
            Ok(LoopControl::Continue)
        }
        // P-FORWARD-COMPAT D6: a frame this build does not know is answered
        // `Unsupported`, as HTTP answers 501, and the session goes on. The
        // reader cannot tell a request from a notice it does not know, so a
        // notice is answered too, and its sender drops the answer.
        RoomScopedFrameKind::Unknown { tag } => {
            let answer = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::Unsupported { kind: tag },
            };
            let _queued = queue.enqueue_required(answer)?;
            Ok(LoopControl::Continue)
        }
        // No request this build sends goes unanswered by a build that knows
        // fewer kinds, so an answer here names a notice it sent, or a request
        // a later build adds and marks unavailable for the peer: dropped.
        RoomScopedFrameKind::Unsupported { kind } => {
            if hub_core::reporting::REPORT_FRAME_TAGS.contains(&kind) {
                queue.mark_report_unsupported();
            }
            if kind == 67 {
                // M9: the answer is a refusal to store, not a success.
                for (_, reply) in std::mem::take(pending_space_wake) {
                    let _ = reply.send(None);
                }
            }
            if kind == 54
                && let Some(session) = &peer.history_session
            {
                app.scoped_room_runtime
                    .history_backfill()
                    .unsupported(room_id, session.id);
            }
            tracing::debug!(
                room = ?room_id,
                kind,
                "scoped sync: the peer does not know a frame kind this device sent"
            );
            Ok(LoopControl::Continue)
        }
    }
}

/// Plan slice S37f (ADR 0055 decision 68): answers a `JoinRequest` or
/// `JoinLinkRequest` from this session's peer with `JoinAlreadyMember` while
/// this device holds the peer's account for a current member of the room,
/// then sends this side's heads again -- the joiner drops every frame before
/// the answer -- and, for a ticket holder's request (`acceptance_follows`),
/// notes that its acceptance follows. A peer no longer a member is a
/// protocol violation, as any join frame here was before, and so is a second
/// join frame in one session: a joiner sends one, and answering more would
/// let a member turn a small frame into a whole heads round again and again.
/// A joiner whose acceptance this device committed without the join's key
/// seals -- a crash between the two commits -- gets them first (M17).
async fn answer_join_from_member(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    device: &DeviceKeyBundle,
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
    let state = governance::state(app, room_id)?;
    if !state.is_member(peer_account_id) {
        return Err(ScopedSyncError::Protocol(
            "a peer that is no member asked to join inside the sync loop",
        ));
    }
    let now_ms = system_now_ms()?;
    if app
        .store()
        .room_scoped_owed_join_seal_due(room_id, peer_account_id, now_ms)
        .map_err(ScopedRoomError::from)?
    {
        // T5: a seal failure is ours, not the joiner's: log it, count it, and still answer. The
        // joiner's session must never fail because this device owes it a key. S5: a live joiner
        // with a governance state that still admits it is a transient failure, not a definitive
        // one.
        if let Err(error) = app
            .scoped_rooms()
            .seal_join(device, room_id, peer_account_id, now_ms)
        {
            tracing::warn!(
                room = ?room_id,
                peer = ?peer_account_id,
                ?error,
                "scoped join: an owed seal could not be paid; still answering the joiner"
            );
            if let Err(error) = app.store().record_room_scoped_owed_join_seal_failure(
                room_id,
                peer_account_id,
                false,
                now_ms,
            ) {
                tracing::warn!(
                    ?error,
                    "scoped join: the failed seal debt could not be counted"
                );
            }
        }
    }
    let answer = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::JoinAlreadyMember,
    };
    // A refused answer leaves the joiner to its own patience; the heads
    // below, and every later round, still reach it.
    let _queued = queue.enqueue_required(answer)?;
    peer.join_acceptance_expected = acceptance_follows;
    send_all_heads(app, room_id, peer_account_id, queue).await
}

/// ADR 0055 plan slice S23c1, decision 21: answers one inbound
/// `AttachmentPermitRequest` -- this device's own provider duty; the
/// requesting side (sending a request, awaiting this response) is this same
/// module's [`ScopedSyncHandle::request_attachment_permit`] as of ADR 0055
/// plan slice S23c2a (fetching and pinning the blob itself is still S23c2b
/// and does not exist yet). The whole decision (four grant conditions) and,
/// on a grant, the permit book reservation live in
/// [`super::ScopedRoomUseCases::grant_scoped_attachment_permit`] -- this
/// function only resolves the session's own real wall-clock time, calls it
/// with this session's own `device` (ADR 0055 plan slice S23c2a: see that
/// method's own doc for what threading the device through this call closes)
/// and the request's own `chunk_ranges` (the permit is reserved for exactly
/// those), and answers with the exact `origin_operation_id`/`nonce` the
/// request carried, so the peer can correlate the response.
///
/// [`WriterQueue::enqueue_required`], never [`WriterQueue::enqueue_live`]:
/// a permit response is direct evidence this session is making progress on
/// the peer's own request, the same must-deliver treatment a `WantOps`
/// response already gets (module doc "Writer task") -- silently dropping
/// one would strand the peer waiting for a response that already happened.
///
/// P6-S1: a request over the session's permit request rate
/// ([`PeerKnowledge::permit_requests`]) is answered `BUSY` before the grant
/// resolves or reserves anything.
#[allow(clippy::too_many_arguments)]
async fn serve_attachment_permit_request(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer_endpoint_id: IrohEndpointId,
    queue: &WriterQueue,
    origin_operation_id: RoomOperationId,
    chunk_ranges: SpaceBlobChunkRanges,
    nonce: RoomScopedAttachmentPermitNonce,
    device: &Arc<DeviceKeyBundle>,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    let result = if peer.permit_requests.take(tokio::time::Instant::now()) {
        let now_ms = system_now_ms()?;
        match app.scoped_rooms().grant_scoped_attachment_permit(
            room_id,
            peer_account_id,
            peer_endpoint_id,
            origin_operation_id,
            chunk_ranges,
            device,
            now_ms,
        ) {
            Ok(result) => result,
            Err(error) => {
                tracing::warn!(?room_id, peer = ?peer_account_id, origin = ?origin_operation_id,
                    ?error, "scoped attachment permit request failed");
                return Err(error.into());
            }
        }
    } else {
        app.scoped_rooms()
            .refuse_attachment_permit_over_rate(room_id, peer_account_id)
    };
    match &result {
        // No copy here, or a full permit book: the grant logged and counted which. A non-holder's
        // normal answer, or a busy holder's; the requester asks the next holder.
        RoomScopedAttachmentPermitResult::Refused(reason)
            if *reason == RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED
                || *reason == RoomScopedAttachmentPermitRefusal::BUSY => {}
        RoomScopedAttachmentPermitResult::Refused(reason) => {
            tracing::warn!(?room_id, peer = ?peer_account_id, origin = ?origin_operation_id, ?reason,
                "scoped attachment permit refused");
        }
        RoomScopedAttachmentPermitResult::Granted(_) => {
            tracing::info!(?room_id, peer = ?peer_account_id, origin = ?origin_operation_id,
                "scoped attachment permit granted");
            // SW-18: the session is in use for the transfer this admits,
            // from before the requester can hear of the grant.
            peer.serving.note_grant(tokio::time::Instant::now());
        }
    }
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::AttachmentPermitResponse {
            origin_operation_id,
            nonce,
            result,
        },
    };
    // Send a typed refusal as promptly as a grant; the requester can try
    // another holder without waiting for its permit-request timeout.
    let _queued = queue.enqueue_required(frame)?;
    Ok(())
}

/// R-FRIEND-1: answers one inbound `MemberInviteRequest` with what
/// `member_profiles`'s `member_invite_for` decides for this session's peer
/// (see the module doc's "Member invite requests"), echoing `nonce`.
/// Must-deliver, as a permit response is.
fn serve_member_invite_request(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    nonce: [u8; 16],
    device: &DeviceKeyBundle,
) -> Result<(), ScopedSyncError> {
    let now_ms = system_now_ms()?;
    let invite = app
        .scoped_rooms()
        .member_invite_for(room_id, peer_account_id, device, now_ms);
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::MemberInviteResponse { nonce, invite },
    };
    let _queued = queue.enqueue_required(frame)?;
    Ok(())
}

/// ADR 0055 plan slice S27a, decisions 17/19/24: answers one inbound
/// `AuthorityRequest` by relaying `account_id`'s accepted authority -- this
/// device's own local authority, or a durable/registered peer authority it
/// already holds ([`super::ScopedRoomUseCases::resolve_authority`]) -- as
/// paged `AuthorityResponsePage` frames, but *only* when this session's own
/// peer is a current member of this room's Space and the requested account
/// ever joined it (`hub_room::GovernanceState::founded_here`): the relay must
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
/// membership/availability decision directly. External findings 5, C16: the
/// authority is resolved and paged in the read lane ([`ServeLanes`]), off the
/// async workers.
pub(super) async fn serve_authority_request(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
) -> Result<(), ScopedSyncError> {
    serve_in_read_lane(app, queue, move |app, queue| {
        serve_authority_request_now(app, room_id, peer_account_id, queue, account_id, nonce)
    })
    .await
}

/// [`serve_authority_request`]'s work, on the blocking pool.
fn serve_authority_request_now(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
) -> Result<(), ScopedSyncError> {
    let space_state = governance::state(app, room_id)?;
    let note = |answer: &'static str| {
        tracing::debug!(
            target: super::diag::JOIN,
            room = %crate::latency_trace::Short(room_id.as_bytes()),
            peer = %crate::latency_trace::Short(peer_account_id.as_bytes()),
            account = %crate::latency_trace::Short(account_id.as_bytes()),
            answer,
            "authority request served"
        );
    };
    if !space_state.is_member(peer_account_id) {
        note("unavailable_peer_not_member");
        return send_authority_unavailable(queue, account_id, nonce);
    }
    if !space_state.founded_here(account_id) {
        note("unavailable_account_not_founded_here");
        return send_authority_unavailable(queue, account_id, nonce);
    }

    let authority = match app.scoped_rooms().resolve_authority(room_id, account_id) {
        Ok(authority) => authority,
        Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
            note("unavailable_not_held");
            return send_authority_unavailable(queue, account_id, nonce);
        }
        Err(other) => return Err(ScopedSyncError::App(other)),
    };
    note("pages_sent");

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
    // A refused answer leaves the requester to its next anti-entropy round,
    // which asks again.
    let _queued = queue.enqueue_required(frame)?;
    Ok(())
}

/// Sends `authority`'s complete governance closure as paged
/// `AuthorityResponsePage` frames, packed exactly as `session.rs`'s own
/// `write_authority_pages` packs the S11a handshake's `AuthorityPage`
/// frames -- the scoped authority contract's
/// ([`hub_core::room_scoped_authority::authority_pages`], audit NET-02),
/// same "every page carries the full commitment" shape. Every page is
/// must-deliver, never a droppable live push.
fn send_authority_response_pages(
    queue: &WriterQueue,
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<(), ScopedSyncError> {
    // A page the writer refused ends the answer there: the requester, its
    // pages short of the last, asks again on its next anti-entropy round.
    for frame in authority_response_frames(account_id, nonce, authority)? {
        if !queue.enqueue_required(frame)? {
            break;
        }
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
    // An accepted authority is within the contract by construction, as
    // every commitment is within the format's bounds.
    let chunks = authority_pages(envelopes).map_err(|_| {
        ScopedSyncError::Protocol("local account authority falls outside the authority contract")
    })?;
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
        tracing::debug!(
            target: super::diag::JOIN,
            account = %crate::latency_trace::Short(account_id.as_bytes()),
            "authority request: attempts spent on this session, not asked"
        );
        return Ok(());
    }
    if authority_relay.requests.len() >= ROOM_SCOPED_SESSION_AUTHORITY_REQUESTS_PER_SESSION {
        // This session is already chasing as many accounts at once as it
        // ever will; a further account simply waits for a later round,
        // once one of the current requests resolves and frees a slot.
        return Ok(());
    }
    let nonce = fresh_authority_request_nonce()?;
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::AuthorityRequest { account_id, nonce },
    };
    // A request the writer refused was never sent, and counts no attempt:
    // the next anti-entropy round asks again.
    if !queue.enqueue_required(frame)? {
        return Ok(());
    }
    *attempts += 1;
    tracing::debug!(
        target: super::diag::JOIN,
        account = %crate::latency_trace::Short(account_id.as_bytes()),
        attempt = *attempts,
        "authority request: asked"
    );
    authority_relay
        .requests
        .insert(account_id, PendingAuthorityRequest::new(nonce));
    Ok(())
}

/// #6: asks this session's peer for each of `accounts`' authority
/// ([`request_authority_if_needed`]), the room's members first: an author
/// the room's governance knows never waits behind the ids anyone may put on
/// operations, which take this session's few request slots in turns, each
/// call going on after the last one it asked
/// ([`AuthorityRelayState::turn_after`]).
pub(super) fn request_authorities(
    app: &HubApp,
    room_id: RoomId,
    queue: &WriterQueue,
    accounts: impl IntoIterator<Item = AccountId>,
    authority_relay: &mut AuthorityRelayState,
) -> Result<(), ScopedSyncError> {
    let state = governance::state(app, room_id).ok();
    let mut accounts: Vec<AccountId> = accounts.into_iter().collect();
    accounts.sort_unstable();
    accounts.dedup();
    let (members, others): (Vec<_>, Vec<_>) = accounts.into_iter().partition(|account| {
        state
            .as_ref()
            .is_some_and(|state| state.is_member(*account))
    });
    for account_id in members {
        request_authority_if_needed(queue, account_id, authority_relay)?;
    }
    let turn = authority_relay.turn_after;
    let (later, earlier): (Vec<_>, Vec<_>) = others
        .into_iter()
        .partition(|account| turn.is_none_or(|turn| *account > turn));
    for account_id in later.into_iter().chain(earlier) {
        let asked = authority_relay.requests.contains_key(&account_id);
        request_authority_if_needed(queue, account_id, authority_relay)?;
        if !asked && authority_relay.requests.contains_key(&account_id) {
            authority_relay.turn_after = Some(account_id);
        }
    }
    Ok(())
}

pub(super) fn fresh_authority_request_nonce()
-> Result<RoomScopedAuthorityRequestNonce, ScopedSyncError> {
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
    // wait on an authority of -- a newer one, or (#6) any -- after one more
    // authority round, which drops every such operation past its bound.
    let stale = app.scoped_rooms().stale_authority_round(room_id)?;
    // ADR 0062 R6: tell the peer which accounts removed a device, by their
    // current manifest, so a peer holding an older authority fetches it.
    let heads = app.scoped_room_runtime.removal_heads(room_id);
    if !heads.is_empty() {
        queue.enqueue_control(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::AuthorityHeads {
                heads: hub_core::bounded::BoundedVec::new(heads)?,
                ext: Default::default(),
            },
        })?;
    }
    // Every account this session ever asked about is in `attempts`, the
    // outstanding ones included, and every author the pending buffer waits
    // on joins them. Each tick gives every one the buffer still waits on a
    // fresh round of attempts, so an authority this peer only learns later
    // (it met the author meanwhile) still arrives, and forgets the rest: the
    // ones learned meanwhile from anywhere, and (#6) the ones whose
    // operations left the buffer, so the list is never longer than what the
    // bounded buffer waits on.
    let mut asked: BTreeSet<AccountId> = authority_relay.attempts.keys().copied().collect();
    asked.extend(stale.iter().copied());
    for account_id in &asked {
        authority_relay.requests.remove(account_id);
        if stale.contains(account_id) {
            authority_relay.attempts.insert(*account_id, 0);
        } else {
            authority_relay.attempts.remove(account_id);
        }
    }
    request_authorities(app, room_id, queue, stale, authority_relay)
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
/// and returns `true`: the caller then re-runs admission for this room with
/// no new operations ([`readmit_after_authority`]), which re-evaluates every
/// still-pending operation against the room's own shared pending buffer --
/// including whatever was blocked purely on this account's now-resolved
/// authority (see `admission.rs`'s module doc) -- attributed to this
/// session's peer, `_peer_account_id`. A page that does not match a
/// currently outstanding request (wrong account, or a stale/superseded
/// nonce) is silently ignored, the same tolerance every other
/// unsolicited/duplicate reply in this session extends, as is a page short
/// of the last: both return `false`. An invalid completed response is a
/// protocol violation: the caller closes the session over the propagated
/// error, and nothing about it is ever persisted. `pub(super)` so
/// `sync_tests` can exercise validation and persistence directly.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_authority_response_page(
    app: &Arc<HubApp>,
    room_id: RoomId,
    _peer_account_id: AccountId,
    peer_endpoint_id: IrohEndpointId,
    account_id: AccountId,
    nonce: RoomScopedAuthorityRequestNonce,
    page: RoomScopedAuthorityResponsePage,
    authority_relay: &mut AuthorityRelayState,
) -> Result<bool, ScopedSyncError> {
    // Takes the outstanding entry (if any) fully out of the map up front,
    // as one plain owned value: every branch below either explicitly puts
    // it back (a stray/wrong-nonce page, or "more pages still expected"),
    // or simply lets it drop (every error path, and the completed-response
    // path, which is done with it either way) -- never a borrow held
    // across a later, separate mutation of the same map.
    let Some(mut pending) = authority_relay.requests.remove(&account_id) else {
        return Ok(false);
    };
    if pending.nonce != nonce {
        // Not (or no longer) this account's currently outstanding request
        // -- late, duplicate, or unsolicited. Put the real one back
        // untouched and ignore the stray page, the same tolerance every
        // other unsolicited/duplicate reply in this session extends.
        authority_relay.requests.insert(account_id, pending);
        return Ok(false);
    }
    // Audit NET-02 follow-up: the answer's first page reserves its declared
    // closure in the app's authority reception budget before anything of it
    // is kept, held until the request ends. No room now drops the request
    // without waiting -- its later pages are ignored as stray -- and the
    // next anti-entropy round asks again (`retry_stale_authority_requests`).
    if pending.reservation.is_none() {
        let declared = u64::from(page.commitment.aggregate_closure_byte_count);
        match app
            .scoped_room_runtime
            .authority_reception()
            .try_reserve(peer_endpoint_id, declared)
        {
            Some(reservation) => pending.reservation = Some(reservation),
            None => {
                tracing::debug!(
                    room = ?room_id,
                    account = ?account_id,
                    declared,
                    "scoped sync: no room to receive a relayed authority now; asking again later"
                );
                return Ok(false);
            }
        }
    }
    // Every page has arrived once this returns one. `pending` is never put
    // back from then on, error or success: a forged or invalid response must
    // not leave a half-built entry a later, legitimately different response
    // for the same account could get confused with.
    let Some(authority) = assemble_relayed_authority(room_id, account_id, &mut pending, page)?
    else {
        authority_relay.requests.insert(account_id, pending);
        return Ok(false);
    };

    app.scoped_rooms()
        .persist_peer_account_authority(&authority)
        .map_err(ScopedSyncError::App)?;

    // ADR 0055 plan slice S27a: admission runs again with no new
    // operations, judging the room's whole pending buffer, whatever was
    // blocked purely on this account's authority included, attributed to
    // this session's own peer, which is exactly who delivered the
    // now-unblockable operations in the first place (module doc). PB-A: the
    // caller's, queued off the async workers ([`readmit_after_authority`]):
    // one run here would wait on this session's worker for the room's lock,
    // which a group's admission holds off them.
    Ok(true)
}

/// ADR 0055 plan slice S27a: adds one page of a relayed authority answer to
/// `pending` and, with the last page, returns `account_id`'s authority,
/// validated exactly as the S11a handshake validates its peer's
/// (`AcceptedRoomAccountAuthority::new`) minus the device-key binding; `None`
/// while pages remain. Shared by the member session
/// ([`handle_authority_response_page`]) and the governance catch-up
/// (`super::join_catch_up`).
pub(super) fn assemble_relayed_authority(
    room_id: RoomId,
    account_id: AccountId,
    pending: &mut PendingAuthorityRequest,
    page: RoomScopedAuthorityResponsePage,
) -> Result<Option<AcceptedRoomAccountAuthority>, ScopedSyncError> {
    // Audit NET-02: held to the scoped authority contract page by page, the
    // same assembly the handshake reads its peer's closure with.
    let assembled = pending
        .assembly
        .push_page(
            page.commitment,
            page.envelopes.into_inner(),
            page.page_index,
            page.last,
        )
        .map_err(|_| {
            ScopedSyncError::Protocol("authority response page breaks the authority contract")
        })?;
    let Some((commitment, envelopes)) = assembled else {
        return Ok(None);
    };
    AcceptedRoomAccountAuthority::new(room_id, account_id, commitment, envelopes, Vec::new())
        .map(Some)
        .map_err(|_invalid| {
            ScopedSyncError::Protocol("relayed account authority failed validation")
        })
}

/// PB-A: the re-admission a relayed authority starts
/// ([`handle_authority_response_page`]): an admission of `room_id`'s whole
/// pending buffer with no new operation, attributed to this session's peer
/// `peer_account_id`, queued in the room's admission queue like any batch
/// the session hands its room, so the session's async worker never waits
/// for the room's lock. The session acts on its outcome as on its peer's
/// push ([`handle_ops_push`]): what it newly admitted of the peer's own is
/// acknowledged, what it leaves missing goes to the room's repairs, and the
/// authors whose authority the buffer still waits on are asked for.
#[allow(clippy::too_many_arguments)]
async fn readmit_after_authority(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    chase_budget: &mut ChaseBudget,
    authority_relay: &mut AuthorityRelayState,
    delivery: &delivery::SessionDelivery,
    gossip: &gossip::SessionGossip,
    repair: &RepairSession,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    app.scoped_room_runtime.request_pending_sweep(room_id);
    let arrival = admission::ScopedArrival::Pulled {
        origin: Some(peer_account_id),
    };
    let outcome = process_inbound_push_off_workers(
        app,
        room_id,
        Vec::new(),
        Vec::new(),
        arrival,
        chase_budget,
        |scope| gossip.peer_may_read_scope(scope),
        |operation| gossip.is_arriving(operation),
    )
    .await?;
    gossip.settle(&[], Some(&outcome.report));
    send_ops_admitted(queue, delivery, &outcome.report)?;
    request_admitted_bundle_headers(app, room_id, queue, peer, &outcome.report)?;
    want_missing(app, gossip, repair, peer, &outcome)?;
    request_authorities(
        app,
        room_id,
        queue,
        outcome.unknown_author_authorities,
        authority_relay,
    )?;
    Ok(())
}

/// Real wall-clock milliseconds since the Unix epoch -- the one place this
/// module touches wall-clock time at all (every other admission here works
/// from the operations' own signed `created_at_ms`, never an observer's
/// clock), needed only for [`serve_attachment_permit_request`]'s own permit
/// reservation TTL and the device losses a caught-up device owes
/// ([`handle_heads_digest`]).
fn system_now_ms() -> Result<u64, ScopedSyncError> {
    super::session_runtime::current_time_ms()
        .ok_or(ScopedSyncError::Protocol("system clock is unavailable"))
}

/// G12 visibility filter: every scope `peer_account_id` may currently see,
/// from this device's own local state alone -- never the peer's own claims.
/// Empty when the peer is not (per local state) a current Space member at
/// all, which a kick, ban or leave ends (ADR 0055 plan slice S31b). A
/// channel the peer holds current access to shows with every writer lane
/// this device stores of it, a removed member's included:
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
/// filter, read at the moment it sends (ADR 0055 plan slice S34e). P2.1:
/// the channels come from the Space's state and each visible channel's lanes
/// from the content index's lane rows, never from the room's registry of
/// known scopes; a `WantOps` answer reads only the lanes it is asked of.
pub(super) fn visible_scopes_for_peer(
    app: &HubApp,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> Result<Vec<RoomScopeIdBody>, ScopedRoomError> {
    let state = governance::state(app, room_id)?;
    let mut scopes = visible_governance_scopes(&state, room_id, peer_account_id);
    for (channel_id, _) in state.channels() {
        if !lanes_visible(&state, channel_id, peer_account_id) {
            continue;
        }
        for (account_id, membership) in index::channel_lanes(app.store(), room_id, channel_id)? {
            scopes.push(authoring::writer_scope(
                room_id, channel_id, account_id, membership,
            ));
        }
    }
    Ok(scopes)
}

/// The governance scopes of [`visible_scopes_for_peer`] alone, by `state`:
/// the Space scope and the authority scope of each channel the peer reads,
/// none of a writer lane.
fn visible_governance_scopes(
    state: &GovernanceState,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> Vec<RoomScopeIdBody> {
    if !state.is_member(peer_account_id) {
        return Vec::new();
    }
    let space_scope = authoring::space_scope(room_id);
    // ADR 0055 plan slice S41c, decision 72: a deleted Space serves its
    // Space scope alone, which carries the deletion itself.
    if state.is_archived() {
        return vec![space_scope];
    }
    let mut scopes = vec![space_scope];
    scopes.extend(
        state
            .channels()
            .filter(|(channel_id, _)| {
                state
                    .channel_lane_basis(*channel_id, peer_account_id)
                    .is_some()
            })
            .map(|(channel_id, _)| authoring::channel_scope(room_id, channel_id)),
    );
    scopes
}

/// P6-S1: whether the writer scope of `account_id`'s lane of incarnation
/// `membership` in `channel_id` is among [`visible_scopes_for_peer`] for
/// `peer_account_id`, without building that set: the scope is there exactly
/// when the channel's lanes are visible to the peer ([`lanes_visible`]) and
/// the content index holds the lane's row (what [`index::channel_lanes`]
/// lists). A governance check and one point read, whatever the Space's size.
/// `state` is the caller's snapshot of `room_id`'s governance.
pub(super) fn writer_lane_visible(
    store: &hub_store::Store,
    state: &GovernanceState,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    membership: RoomOperationId,
    peer_account_id: AccountId,
) -> Result<bool, ScopedRoomError> {
    if !lanes_visible(state, channel_id, peer_account_id) {
        return Ok(false);
    }
    let topic = index::channel_topic(room_id, channel_id)?;
    Ok(store
        .room_scoped_index_get(
            hub_store::RoomScopedIndexTable::Lanes,
            &hub_store::lanes_key(topic, account_id, membership),
        )?
        .is_some())
}

/// Whether the writer lanes of `channel_id` are among what `peer_account_id`
/// may see by `state` ([`visible_scopes_for_peer`]): a member's of a Space
/// not deleted, reading a channel not deleted. ADR 0055 plan slice S41c,
/// decision 71: a deleted channel serves its authority scope alone, so
/// the deletion still spreads, and none of its content.
fn lanes_visible(state: &GovernanceState, channel_id: RoomChannelId, peer: AccountId) -> bool {
    state.is_member(peer)
        && !state.is_archived()
        && state.channel_lane_basis(channel_id, peer).is_some()
        && !state.is_channel_archived(channel_id)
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

/// The round a session opens with (module doc step 1, ADR 0055 plan slice
/// S46g): one `HeadsDigest`, `request` unset, per topic of the scopes the
/// peer may see, each noted in `peer`, and the heads of each topic's
/// governance scope -- the Space's, or a channel's authority scope, never a
/// writer lane -- all must-deliver; or, when it may see none here, one empty
/// heads page of the Space scope, which shows it nothing (ADR 0055 plan
/// slice S37d). The governance heads tell a peer the topics it holds nothing
/// of yet -- a channel created while it was away, every topic of a Space a
/// new device holds nothing of -- whose digests it cannot judge and so
/// never answers; it pulls those topics instead ([`handle_heads`]). A
/// stream becomes visible to the peer only on its opener's first write, so
/// an initiator holding nothing the peer may see -- a device fetching a
/// Space it holds nothing of, from a sibling or a hinted member, or one
/// whose state does not show its own account a member -- would otherwise
/// never write, and the peer would never see the session start, its accept
/// timing out while this side waits for frames.
/// Receiving a catalog is not coverage: compare the actual current store,
/// or earn coverage through the existing bounded, authorized topic pull.
/// A local superset need not have an equal digest but can complete that pull.
fn compare_received_opening(
    app: &Arc<HubApp>,
    room_id: RoomId,
    gossip: &gossip::SessionGossip,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    let entries = peer.opening.uncovered_entries();
    compare_opening_entries(app, room_id, gossip, peer, entries)
}

fn compare_opening_entries(
    app: &Arc<HubApp>,
    room_id: RoomId,
    gossip: &gossip::SessionGossip,
    peer: &mut PeerKnowledge,
    entries: impl IntoIterator<Item = (RoomScopeId, RoomScopedHeadsDigest)>,
) -> Result<(), ScopedSyncError> {
    for (topic, digest) in entries {
        if !gossip.peer_may_read(&topic) {
            continue;
        }
        if topic_heads_digest(app.store(), room_id, topic)? == digest {
            peer.opening.matched(topic, digest);
        } else if !peer.pulls.contains_key(&topic) && !peer.wanted_pulls.contains_key(&topic) {
            peer.want_pull(topic, RoomScopedTopicPullPart::ALL);
        }
    }
    Ok(())
}

fn send_opening_ack(queue: &WriterQueue, peer: &PeerKnowledge) -> Result<(), ScopedSyncError> {
    if let Some(round) = peer.opening.acknowledgement()
        && queue.enqueue_required(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::OpsPush {
                ops: RoomScopedOpsList::new(Vec::new())?,
                objects: RoomScopedObjectBatch::new(Vec::new())?,
                ext: OpsPushExt {
                    opening_complete: Some(round),
                    ..OpsPushExt::default()
                },
            },
        })?
    {
        peer.opening.acknowledgement_sent();
    }
    Ok(())
}

async fn send_opening(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    gossip: &gossip::SessionGossip,
    peer: &mut PeerKnowledge,
    first: bool,
) -> Result<(), ScopedSyncError> {
    let scopes = visible_scopes_for_peer(app, room_id, peer_account_id)?;
    let topics = scope_topics(&scopes)?;
    // 0.0.1 test #63: what a session shows its peer, once per session; none shows it nothing.
    if first {
        tracing::info!(
            room = ?room_id,
            peer = ?peer_account_id,
            scopes = scopes.len(),
            topics = topics.len(),
            "scoped sync: the scopes this session shows its peer"
        );
    }
    if topics.len() <= hub_core::room_scoped_session::ROOM_SCOPED_OPENING_MAX_TOPICS {
        use hub_core::room_scoped_session::{
            ROOM_SCOPED_OPENING_PAGE_ENTRIES, RoomScopedOpeningCatalogPage, RoomScopedOpeningEntry,
        };
        let mut nonce = [0; 32];
        OsEntropy
            .fill(&mut nonce)
            .map_err(|_| ScopedSyncError::Protocol("opening nonce unavailable"))?;
        let round = RoomScopedAuthorityRequestNonce::from_bytes(nonce);
        let entries: Vec<_> = topics
            .iter()
            .map(|topic| {
                gossip
                    .heads_digest(app.store(), room_id, *topic)
                    .map(|digest| RoomScopedOpeningEntry {
                        topic: *topic,
                        digest,
                    })
            })
            .collect::<Result<_, _>>()?;
        let pages = entries
            .len()
            .max(1)
            .div_ceil(ROOM_SCOPED_OPENING_PAGE_ENTRIES);
        for page in 0..pages {
            let start = page * ROOM_SCOPED_OPENING_PAGE_ENTRIES;
            let end = (start + ROOM_SCOPED_OPENING_PAGE_ENTRIES).min(entries.len());
            let catalog = RoomScopedOpeningCatalogPage {
                round,
                page: page as u16,
                last: page + 1 == pages,
                entries: hub_core::bounded::BoundedVec::new(entries[start..end].to_vec())
                    .map_err(|_| ScopedSyncError::Protocol("opening catalog bound"))?,
            };
            let queued = queue.enqueue_required(RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::OpsPush {
                    ops: RoomScopedOpsList::new(Vec::new())?,
                    objects: RoomScopedObjectBatch::new(Vec::new())?,
                    ext: OpsPushExt {
                        opening_catalog: Some(catalog),
                        ..OpsPushExt::default()
                    },
                },
            })?;
            if !queued {
                peer.opening.invalidate();
                return Err(ScopedSyncError::Protocol("opening catalog queue exhausted"));
            }
        }
        for entry in &entries {
            if queue.enqueue_required(heads_digest_frame(entry.topic, entry.digest, false))? {
                peer.digest_sent(entry.topic);
            } else {
                peer.opening.invalidate();
                return Err(ScopedSyncError::Protocol("opening digest queue exhausted"));
            }
        }
        if !peer.opening.local_round(round, &entries) {
            return Err(ScopedSyncError::Protocol("invalid local opening round"));
        }
    } else {
        peer.opening.capacity_fallback();
        for topic in &topics {
            let digest = gossip.heads_digest(app.store(), room_id, *topic)?;
            if queue.enqueue_required(heads_digest_frame(*topic, digest, false))? {
                peer.digest_sent(*topic);
            }
        }
    }
    if scopes.is_empty() {
        // Refused, the stream opens with the next round's frames instead.
        let _queued =
            queue.enqueue_required(empty_heads_frame(authoring::space_scope(room_id))?)?;
        return Ok(());
    }
    let governance: Vec<RoomScopeIdBody> = scopes
        .into_iter()
        .filter(|scope| scope.kind != RoomScopeKind::WRITER_LANE)
        .collect();
    let space = authoring::space_scope(room_id);
    if governance.contains(&space) {
        send_attestations(app, room_id, space, queue)?;
        request_current_bundle_headers(app, room_id, queue, peer)?;
    }
    send_heads_for_scopes(app.store(), &governance, queue).await
}

/// P-SPACE-CHECKPOINTS SC4: the attestations this device keeps of the
/// Space's newest checkpoint, to a peer that reads the Space scope
/// (`super::checkpoint`). A notice: one the class drops waits for the next
/// session.
fn send_attestations(
    app: &Arc<HubApp>,
    room_id: RoomId,
    space: RoomScopeIdBody,
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    let attestations = app.scoped_rooms().newest_attestations(room_id)?;
    let Some(topic) = derive_room_scoped_gossip_topic(&space)? else {
        return Ok(());
    };
    if attestations.is_empty() {
        return Ok(());
    }
    let Ok(attestations) = RoomScopedCheckpointAttestations::new(attestations) else {
        return Ok(());
    };
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::CheckpointAttestations {
            topic,
            attestations,
        },
    };
    let _queued = queue.enqueue_live(frame)?;
    Ok(())
}

/// ADR 0055 plan slice S46g: opens each of `gained`, topics the peer came to
/// read while the session runs, as the session's opening round would: its
/// digest, must-deliver -- or, for a topic this device holds nothing of, a
/// pull of the whole topic instead ([`PeerKnowledge::want_pull`]).
fn open_gained_topics(
    app: &Arc<HubApp>,
    room_id: RoomId,
    queue: &WriterQueue,
    gossip: &gossip::SessionGossip,
    peer: &mut PeerKnowledge,
    gained: &BTreeSet<RoomScopeId>,
) -> Result<(), ScopedSyncError> {
    for topic in gained {
        let digest = gossip.heads_digest(app.store(), room_id, *topic)?;
        if digest == empty_topic_digest(*topic) {
            peer.want_pull(*topic, RoomScopedTopicPullPart::ALL);
            continue;
        }
        if queue.enqueue_required(heads_digest_frame(*topic, digest, false))? {
            peer.digest_sent(*topic);
        }
    }
    Ok(())
}

/// The topics `scopes` travel on, each once.
fn scope_topics(scopes: &[RoomScopeIdBody]) -> Result<BTreeSet<RoomScopeId>, ScopedSyncError> {
    let mut topics = BTreeSet::new();
    for scope in scopes {
        topics.extend(derive_room_scoped_gossip_topic(scope)?);
    }
    Ok(topics)
}

/// B9: the topics of the scopes `peer_account_id` may see
/// ([`visible_scopes_for_peer`]), read off the Space's state alone: a writer
/// lane's topic is its channel's, and every channel whose lanes the peer may
/// see has its authority scope among the governance scopes, so the lanes add
/// no topic and are not listed -- an anti-entropy round costs no lane read,
/// whatever the Space's size.
pub(super) fn digest_topics(
    app: &HubApp,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> Result<BTreeSet<RoomScopeId>, ScopedSyncError> {
    let state = governance::state(app, room_id)?;
    scope_topics(&visible_governance_scopes(&state, room_id, peer_account_id))
}

/// ADR 0055 plan slice S46g: the digest of `topic` held by a device that
/// holds nothing of it ([`derive_room_scoped_heads_digest`] over no heads).
fn empty_topic_digest(topic: RoomScopeId) -> RoomScopedHeadsDigest {
    derive_room_scoped_heads_digest(topic, std::iter::empty())
}

/// ADR 0055 plan slice M11e: one anti-entropy round (module doc step 5) --
/// one `HeadsDigest`, `request` unset, per topic of the scopes the peer may
/// see ([`digest_topics`]), each digest from the room's cache
/// ([`gossip::SessionGossip::heads_digest`]).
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
    for topic in digest_topics(app, room_id, peer_account_id)? {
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
/// equal ([`delivery::SessionDelivery::awaits_digest`]).
// Keep peer knowledge, delivery and gossip budgets explicit for this authenticated digest.
#[allow(clippy::too_many_arguments)]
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
    // A sibling's own digest is no evidence of catching up on what other accounts hold, so the
    // in-memory record stays other-account-only; the M8 catch-up marker
    // (`note_topic_exchange`) fires for an equal digest with any peer, a sibling device of the
    // same account included.
    let other_account = app.scoped_rooms().local_account_id().ok() != Some(peer_account_id);
    if other_account
        && app
            .scoped_room_runtime
            .note_digest_exchange(room_id, topic, own == digest)
    {
        caught_up_on(app, device, room_id, topic);
    }
    note_topic_exchange(app, room_id, topic, own == digest);
    if own == digest {
        let before = peer.opening.status();
        peer.opening.matched(topic, digest);
        // Webxdc S6r2/r3: a topic this side advertised before it held all of it -- an app
        // room opened after the opening, whose lanes came since -- is advertised afresh, so
        // the peer can acknowledge the whole catalog and the opening completes.
        if peer
            .opening
            .local_snapshot()
            .get(&topic)
            .is_some_and(|advertised| *advertised != own)
        {
            peer.opening.request_refresh();
        }
        send_opening_ack(queue, peer)?;
        if peer.opening.status() != before {
            app.scoped_room_runtime
                .runtime_events()
                .publish(super::registry::ScopedRuntimeEvent::Room(room_id));
        }
        if delivery.awaits_digest(topic, own) {
            let scopes = own_topic_lanes(app, room_id, topic)?;
            note_delivery_evidence(delivery.digest_matched(app, topic, own, &scopes));
        }
        return Ok(());
    }
    // ADR 0055 plan slice S46g: a topic this device holds nothing of is
    // pulled rather than compared head by head.
    if own == empty_topic_digest(topic) {
        answered_digests.insert(topic);
        peer.want_pull(topic, RoomScopedTopicPullPart::ALL);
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
/// channel's authority scope and every writer lane this device knows in it.
/// S3: a forked writer lane contributes a digest of its fork floor instead of
/// its stored forks, so peers holding different forks of it compare equal.
/// A topic this device does not know digests as one without heads. The same
/// for every peer that may read the topic, since a peer reads a topic whole
/// (see [`visible_scopes_for_peer`]), and a scope without heads adds nothing,
/// so both sides of a session agree once they hold the same heads.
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
        let heads = if scope.kind == RoomScopeKind::WRITER_LANE && heads.len() > 1 {
            index::lane_sync_heads(store, room_id, scope_id)?.map_or(heads, |lane| lane.digest)
        } else {
            heads
        };
        scope_heads.push((scope_id, heads));
    }
    let pairs = scope_heads
        .iter()
        .map(|(scope_id, heads)| (*scope_id, heads.as_slice()));
    Ok(derive_room_scoped_heads_digest(topic, pairs))
}

/// The scopes of `topic` this device knows in `room_id`: the Space's
/// governance scope for the Space's topic, or a channel's authority scope
/// with every writer lane the content index holds in the channel; none for a
/// topic it does not know. P2.1: a channel topic is its authority scope's id,
/// so one point read of the registry finds it, and one range read its lanes
/// -- never a read of the room's whole registry.
fn known_topic_scopes(
    store: &Store,
    room_id: RoomId,
    topic: RoomScopeId,
) -> Result<Vec<RoomScopeIdBody>, ScopedSyncError> {
    let space_scope = authoring::space_scope(room_id);
    if derive_room_scope_id(&space_scope)? == topic {
        return Ok(vec![space_scope]);
    }
    let Some(channel_scope) = store
        .room_scoped_known_scope(room_id, topic)
        .map_err(ScopedRoomError::from)?
        .filter(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
    else {
        return Ok(Vec::new());
    };
    let Some(channel_id) = channel_scope.channel_id else {
        return Ok(Vec::new());
    };
    let mut scopes = vec![channel_scope];
    for (account_id, membership) in index::channel_lanes(store, room_id, channel_id)? {
        scopes.push(authoring::writer_scope(
            room_id, channel_id, account_id, membership,
        ));
    }
    Ok(scopes)
}

/// L4: the local account's writer lanes on `topic` in `room_id`, the only
/// scopes a matched digest is delivery evidence of: one point read of the
/// topic and one range read of the account's lanes, never every member's.
fn own_topic_lanes(
    app: &Arc<HubApp>,
    room_id: RoomId,
    topic: RoomScopeId,
) -> Result<Vec<RoomScopeIdBody>, ScopedSyncError> {
    let store = app.store();
    let Some(channel_id) = store
        .room_scoped_known_scope(room_id, topic)
        .map_err(ScopedRoomError::from)?
        .filter(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
        .and_then(|scope| scope.channel_id)
    else {
        return Ok(Vec::new());
    };
    let local = app.scoped_rooms().local_account_id()?;
    Ok(
        index::account_channel_lanes(store, room_id, channel_id, local)?
            .into_iter()
            .map(|membership| authoring::writer_scope(room_id, channel_id, local, membership))
            .collect(),
    )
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
    queue_heads_for_scopes(store, scopes, queue)
}

/// [`send_heads_for_scopes`] for a serve on the blocking pool.
fn queue_heads_for_scopes(
    store: &Store,
    scopes: &[RoomScopeIdBody],
    queue: &WriterQueue,
) -> Result<(), ScopedSyncError> {
    // A heads page the writer refused waits for the next round, which sends
    // it again.
    for scope in scopes {
        for frame in heads_frames(store, *scope)? {
            let _queued = queue.enqueue_required(frame)?;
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
    frontier_frames(store, scope, 0)
}

/// [`heads_frames`] with up to `ancestors` of the heads' same-scope ancestors besides,
/// each head's nearest ones in turn: ids only, so a peer that lacks a head this device
/// authored alone still finds, among them, a frontier it holds
/// ([`PeerKnowledge::heads_closure`]). For the governance catch-up (`super::join_catch_up`).
pub(super) fn frontier_frames(
    store: &Store,
    scope: RoomScopeIdBody,
    ancestors: usize,
) -> Result<Vec<RoomScopedFrame>, ScopedSyncError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let generation_id = authoring::genesis_generation_id(scope_id)?;
    let mut heads = store
        .room_scoped_heads(scope_id, generation_id)
        .map_err(ScopedRoomError::from)?;
    if scope.kind == RoomScopeKind::WRITER_LANE && heads.len() > 1 {
        heads = index::lane_sync_heads(store, scope.room_id, scope_id)?
            .map_or(heads, |lane| lane.listed);
    }
    let parents = |operation_id| -> Result<Vec<RoomOperationId>, ScopedSyncError> {
        Ok(store
            .room_scoped_durable_operation(scope_id, operation_id)
            .map_err(ScopedRoomError::from)?
            .map(|operation| same_scope_parents(&operation))
            .unwrap_or_default())
    };
    // Each head walks its own ancestors breadth-first, the heads taking turns, so one head
    // this device alone holds keeps its nearest ancestors however many heads there are.
    let mut walks = Vec::new();
    if ancestors > 0 {
        for head in &heads {
            walks.push(VecDeque::from(parents(*head)?));
        }
    }
    let mut named: BTreeSet<RoomOperationId> = heads.iter().copied().collect();
    let mut found = Vec::new();
    while found.len() < ancestors && walks.iter().any(|walk| !walk.is_empty()) {
        for walk in &mut walks {
            if found.len() >= ancestors {
                break;
            }
            while let Some(operation_id) = walk.pop_front() {
                if named.insert(operation_id) {
                    found.push(operation_id);
                    walk.extend(parents(operation_id)?);
                    break;
                }
            }
        }
    }
    heads.extend(found);
    heads.sort_unstable(); // A heads page names its ids in ascending order.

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
            heads: RoomScopedHeadsList::new(Vec::new())?,
            page: 0,
        },
    })
}

/// Answers one page of the peer's heads of `scope` (module doc step 2): wants
/// every head this device does not hold, bar those gossip is bringing it
/// ([`gossip::SessionGossip::is_arriving`], plan slice P1), which the grafts
/// of the announcements behind them fetch; once an announcement's grace has
/// passed, a later round wants it. A head waiting in the pending buffer is
/// wanted too: a governance answer brings what it waits for with it, which
/// is how a restarted device resolves what its buffer kept. SR-A1: the room's repairs ask for
/// them, each of one peer at a time, this session's peer first
/// ([`RepairSession::want_operations`]). Every head is
/// noted in `peer` as held there, and what is asked for on heads the peer
/// sent unprompted -- a nudge ([`PeerKnowledge::unprompted_heads`]) -- is
/// noted as a nudge's pull, which nudges nobody in turn (see [`gossip`]'s
/// "Pulled operations"). Plan slice M07e1: heads of one of the local
/// account's writer lanes this device holds are delivery evidence
/// ([`delivery::SessionDelivery::counts_lane`]), found by the same lookups.
/// PB-E: heads answering this side's digest time the session's round trip
/// for its repairs ([`RepairSession::seed_round_trip`]).
#[allow(clippy::too_many_arguments)]
fn handle_heads(
    app: &Arc<HubApp>,
    gossip: &gossip::SessionGossip,
    repair: &RepairSession,
    peer: &mut PeerKnowledge,
    delivery: &mut delivery::SessionDelivery,
    scope: RoomScopeIdBody,
    heads: &[RoomOperationId],
    page: u16,
) -> Result<(), ScopedSyncError> {
    let store = app.store();
    let scope_id = derive_room_scope_id(&scope)?;
    let topic = derive_room_scoped_gossip_topic(&scope)?;
    // PB-E: the first page of the peer's first round of the scope answering
    // this side's digest of the topic times the session's round trip, until
    // an answer to a repair does.
    let now = tokio::time::Instant::now();
    let digest_round_trip = topic
        .filter(|_| page == 0)
        .and_then(|topic| peer.digests_sent.get(&topic).copied())
        .filter(|sent| {
            now.saturating_duration_since(*sent) < SCOPED_SYNC_DIGEST_ANSWER_WINDOW
                && peer
                    .heads_rounds
                    .get(&scope_id)
                    .is_none_or(|(_, began)| began < sent)
        })
        .map(|sent| now.saturating_duration_since(sent));
    let unprompted = peer.unprompted_heads(scope_id, topic, page);
    if let Some(rtt) = digest_round_trip {
        repair.seed_round_trip(rtt);
    }
    peer.note_held(heads.iter().copied());
    peer.note_scope_heads(scope_id, scope.kind, page, heads);
    let delivery_evidence = delivery.counts_lane(&scope);
    let mut held = Vec::new();
    let mut unknown = Vec::new();
    for head in heads {
        match store
            .room_scoped_durable_operation(scope_id, *head)
            .map_err(ScopedRoomError::from)?
        {
            Some(operation) => {
                // ADR 0055 plan slice S46g: where the peer stands on each
                // lane chain, which a `WantOps` answer goes on from.
                peer.note_operation_position(scope_id, &operation);
                if delivery_evidence {
                    held.push(operation);
                }
            }
            None if !gossip.is_arriving(head) && peer.may_ask(head) => unknown.push(*head),
            None => {}
        }
    }
    note_delivery_evidence(delivery.held_by_peer(app, held));
    if unknown.is_empty() {
        return Ok(());
    }
    // Webxdc S6r2: the lanes of an app room this device has not opened are asked for
    // only once it opens it.
    if let Some(channel_id) = scope.channel_id
        && scope.kind != RoomScopeKind::CHANNEL_AUTHORITY
        && super::app_room::app_room_lanes_deferred(app, scope.room_id, channel_id)?
    {
        return Ok(());
    }
    unknown.sort_unstable();
    unknown.dedup();
    if unprompted {
        gossip.note_nudge_pulls(&unknown);
    }
    // ADR 0055 plan slice S46g: a topic this device holds nothing of, or
    // lacks many heads of in the rounds answering its digests since it last
    // sent the topic's digest, is pulled instead, and its heads wait for the
    // pull. A nudge's heads never count: they follow live traffic, which
    // gossip delivers, and a pull of a live topic would race it.
    if let Some(topic) = topic
        && ((!unprompted && peer.lacks_heads(topic, unknown.len()))
            || holds_none_of(store, &scope, scope_id)?)
    {
        peer.want_pull(topic, RoomScopedTopicPullPart::ALL);
    }
    // ADR 0055 plan slice S37d: a scope is pulled only once what it rests on
    // arrived -- see `PeerKnowledge::pull_blocked`.
    let elsewhere = repair.pulls_elsewhere();
    if peer.pull_blocked(store, &scope, &mut BTreeMap::new(), &elsewhere)? {
        peer.park(scope_id, page, scope, heads.to_vec());
        return Ok(());
    }
    want_heads(repair, peer, scope, scope_id, page, &unknown);
    Ok(())
}

/// ADR 0055 plan slice S46g: whether this device holds nothing of the topic
/// whose governance scope -- the Space's, or a channel's authority scope --
/// is `scope`: no head of it, so none of the topic's writer lanes either,
/// whose operations rest on it.
fn holds_none_of(
    store: &Store,
    scope: &RoomScopeIdBody,
    scope_id: RoomScopeId,
) -> Result<bool, ScopedSyncError> {
    if scope.kind == RoomScopeKind::WRITER_LANE {
        return Ok(false);
    }
    let generation_id = authoring::genesis_generation_id(scope_id)?;
    Ok(store
        .room_scoped_heads(scope_id, generation_id)
        .map_err(ScopedRoomError::from)?
        .is_empty())
}

/// Wants `unknown`, heads of `scope` (`scope_id`) this device does not hold
/// from `page` of a heads round, of the room's repairs, this session's peer
/// asked first ([`RepairSession::want_operations`]), and notes them wanted
/// ([`PeerKnowledge::note_wanted`]).
fn want_heads(
    repair: &RepairSession,
    peer: &mut PeerKnowledge,
    scope: RoomScopeIdBody,
    scope_id: RoomScopeId,
    page: u16,
    unknown: &[RoomOperationId],
) {
    if unknown.is_empty() {
        return;
    }
    peer.note_wanted(scope_id, page, unknown);
    repair.want_operations(unknown.iter().map(|head| (Some(scope), *head)));
}

/// ADR 0055 plan slice S37d: wants the heads [`handle_heads`] parked while
/// what their scopes rest on was still arriving, or another session of the
/// room pulled their topic (SR-A1), for every scope no longer blocked --
/// after each frame, and on each anti-entropy tick, since a wanted head that
/// never arrives stops blocking after [`SCOPED_SYNC_WANT_PATIENCE`]. Heads
/// this device came to hold meanwhile, or gossip is bringing, are not wanted.
fn release_parked_heads(
    app: &Arc<HubApp>,
    gossip: &gossip::SessionGossip,
    repair: &RepairSession,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    if peer.parked.is_empty() {
        return Ok(());
    }
    let store = app.store();
    let parked = std::mem::take(&mut peer.parked);
    let mut checked = BTreeMap::new();
    let elsewhere = repair.pulls_elsewhere();
    for ((scope_id, page), (scope, heads)) in parked {
        if peer.pull_blocked(store, &scope, &mut checked, &elsewhere)? {
            peer.park(scope_id, page, scope, heads);
            continue;
        }
        let mut unknown = Vec::new();
        for head in heads {
            let held = store
                .room_scoped_durable_operation(scope_id, head)
                .map_err(ScopedRoomError::from)?
                .is_some();
            if !held && !gossip.is_arriving(&head) && peer.may_ask(&head) {
                unknown.push(head);
            }
        }
        want_heads(repair, peer, scope, scope_id, page, &unknown);
    }
    Ok(())
}

/// SR-A1: asks this session's peer for `ids` with one must-deliver
/// `WantOps` -- what the room's repairs (`super::repair`) send, and nothing
/// else does: a lane chain it names at two positions or more asks for the
/// chain's range from the least of them. An actual local tip is announced
/// first, so a multi-ID want never implies that an unknown lowest ID is held.
/// `false` when the writer refused the hint or request past its reply cap;
/// repairs keep the ask pending and retry it.
pub(super) fn send_want_ops(
    queue: &WriterQueue,
    ids: &[RoomOperationId],
) -> Result<bool, ScopedSyncError> {
    send_want_ops_with_held_tips(queue, ids, &[])
}

pub(super) fn send_want_ops_with_held_tips(
    queue: &WriterQueue,
    ids: &[RoomOperationId],
    held_tips: &[(RoomScopeId, RoomOperationId)],
) -> Result<bool, ScopedSyncError> {
    use hub_core::room_scoped_session::{
        RoomScopedGossipAnnouncement, RoomScopedGossipAnnouncements,
    };
    let operation_ids = RoomScopedWantOpsList::new(ids.to_vec())?;
    if held_tips.len() > ROOM_SCOPED_SESSION_WANT_OPERATIONS {
        return Err(ScopedSyncError::Protocol(
            "repair held-tip batch exceeds wanted-ID bound",
        ));
    }
    let mut by_topic = BTreeMap::<RoomScopeId, BTreeSet<RoomOperationId>>::new();
    for &(topic, operation_id) in held_tips {
        by_topic.entry(topic).or_default().insert(operation_id);
    }
    for (topic, tips) in by_topic {
        let tips = tips
            .into_iter()
            .map(|operation_id| RoomScopedGossipAnnouncement {
                operation_id,
                round: 1,
            })
            .collect::<Vec<_>>();
        // Coalesce by topic and honor the existing announcement batch bound.
        // The responder already stores these tips, so they create no graft.
        for chunk in tips.chunks(hub_core::limits::ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS) {
            let announcements = RoomScopedGossipAnnouncements::new(chunk.to_vec())?;
            if !queue.enqueue_required(RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::GossipIHave {
                    topic,
                    announcements,
                },
            })? {
                return Ok(false);
            }
        }
    }
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::WantOps { operation_ids },
    };
    // ADR 0055 plan slice S26: a `WantOps` request this side is issuing is
    // must-deliver, not droppable -- see `WriterQueue::enqueue_required`'s
    // own doc.
    queue.enqueue_required(frame)
}

/// ADR 0055 plan slice S46g: how many more operations the room's pending
/// buffer takes, which bounds what a pull asks for (design section 6.1).
/// #6: only entries whose signature verified count: one that waits on its
/// author's authority proves nothing yet, and anyone may make many, so they
/// never pause the room's pulls. They are bounded by the buffer's per-peer
/// share and expire ([`registry::MAX_PENDING_PER_ORIGIN`]).
pub(super) fn pending_room(app: &HubApp, room_id: RoomId) -> usize {
    let verified = app.scoped_room_runtime.update_pending(room_id, |entries| {
        entries.iter().filter(|entry| entry.token.is_some()).count()
    });
    registry::MAX_PENDING_IMPORT_OPERATIONS.saturating_sub(verified)
}

/// ADR 0055 plan slice S46g: the window a pull asks for with `room`
/// operations left in the pending buffer.
fn pull_window(room: usize) -> u16 {
    u16::try_from(room.min(ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW)).unwrap_or(u16::MAX)
}

/// ADR 0055 plan slice S46g: moves this side's topic pulls on (see the
/// module doc's "Topic pulls"). A pull, or one waiting to start, that made
/// no progress for [`SCOPED_SYNC_PULL_PATIENCE`] is given up, and the heads
/// it parked are asked for instead. A running pull asks for its next window
/// while fewer than [`SCOPED_SYNC_PULL_WINDOWS_IN_FLIGHT`] of its windows are
/// in flight, and waiting pulls start while fewer than
/// [`SCOPED_SYNC_MAX_PULLS`] run -- the Space topic's first, a channel's once
/// no pull of the Space topic runs or waits, an objects-only one at any time
/// ([`next_wanted_pull`]). No window asks for more operations than the
/// room's pending buffer takes as it is asked for, so even a window none of
/// whose operations can be admitted yet fits it; while the buffer takes
/// none, no window is asked for until an admission makes room. SR-A1: a pull
/// of a topic's operations runs on one session of the room at a time, and
/// the room runs at most `super::repair`'s own bound of them
/// ([`RepairSession::claim_pull`]): a topic another session pulls is left to
/// it, and a pull waits while the room runs its most.
fn advance_pulls(
    app: &Arc<HubApp>,
    room_id: RoomId,
    queue: &WriterQueue,
    repair: &RepairSession,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    // S6: the room's other sessions see what this one waits to pull, so a
    // loser is barred only while one of them really wants its topic.
    repair.set_pull_wants(peer.wanted_pulls.keys().copied());
    if peer.pulls.is_empty() && peer.wanted_pulls.is_empty() {
        return Ok(());
    }
    let now = tokio::time::Instant::now();
    let patient = |since: tokio::time::Instant| {
        now.saturating_duration_since(since) < SCOPED_SYNC_PULL_PATIENCE
    };
    peer.pulls.retain(|topic, pull| {
        let kept = patient(pull.progressed);
        if !kept {
            repair.release_pull(topic);
        }
        kept
    });
    peer.wanted_pulls.retain(|_, (_, since)| patient(*since));
    // While the pending buffer takes nothing, no window is asked for, and no
    // claim ages (`super::repair`'s "Topic pulls").
    let room = pending_room(app, room_id);
    if room == 0 {
        repair.pull_paused();
        return Ok(());
    }
    // SR-A1 (M5): a pull of a topic's operations whose window asked for never
    // ended in time lost its claim, and is given up like one out of patience;
    // heads take over, here and on the room's other sessions.
    peer.pulls.retain(|topic, pull| {
        let kept = pull.part == RoomScopedTopicPullPart::OBJECTS || repair.pull_holds(topic);
        if !kept {
            repair.release_pull(topic);
        }
        kept
    });
    let window = pull_window(room);
    let space_topic = derive_room_scope_id(&authoring::space_scope(room_id))?;
    // S6: wants whose session is barred stay out of the loop's candidates
    // until it ends, so a barred topic cannot be picked again and again in
    // one call; they wait for the next tick.
    let mut barred = Vec::new();
    while peer.pulls.len() < SCOPED_SYNC_MAX_PULLS {
        let Some((topic, part)) = next_wanted_pull(peer, space_topic) else {
            break;
        };
        let part = if peer.history_session.is_some()
            && matches!(
                part,
                RoomScopedTopicPullPart::ALL | RoomScopedTopicPullPart::LANES
            )
            && app
                .scoped_room_runtime
                .history_backfill()
                .lane_source(app, room_id, topic)?
                != super::history_backfill::LaneSource::Ordinary
        {
            // Governance/keys remain ordinary control pulls; a windowed
            // channel's lanes come from its seeds and repairs above them.
            // Ranged lane history falls back to ALL only after no live
            // bound-capable peer.
            RoomScopedTopicPullPart::AUTHORITY
        } else {
            part
        };
        // Webxdc S6r2: an app room's `ALL` is served as its authority part alone -- its pin
        // and access -- ([`serve_topic_pull`]); one this device has not opened asks for no
        // more, never its lanes or their objects, and one it opened asks for its lanes once
        // that part ends.
        let mut then_lanes = false;
        let part = if part == RoomScopedTopicPullPart::AUTHORITY || topic == space_topic {
            part
        } else {
            match super::app_room::topic_lanes(app, room_id, topic)? {
                super::app_room::TopicLanes::Pull | super::app_room::TopicLanes::Unknown => part,
                super::app_room::TopicLanes::OpenedAppRoom => {
                    then_lanes = part == RoomScopedTopicPullPart::ALL;
                    part
                }
                super::app_room::TopicLanes::Defer => {
                    if part == RoomScopedTopicPullPart::OBJECTS {
                        peer.wanted_pulls.remove(&topic);
                        continue;
                    }
                    RoomScopedTopicPullPart::AUTHORITY
                }
            }
        };
        let wanted = peer.wanted_pulls.remove(&topic);
        if part != RoomScopedTopicPullPart::OBJECTS {
            match repair.claim_pull(topic) {
                PullClaim::Granted => {}
                PullClaim::Elsewhere => continue,
                PullClaim::Barred => {
                    // S6: the want comes back after the loop, so the topic
                    // is pulled once the session that displaced this one has
                    // ended -- and never before the loop's other candidates.
                    if let Some(wanted) = wanted {
                        barred.push((topic, wanted));
                    }
                    continue;
                }
                PullClaim::Full => {
                    if let Some(wanted) = wanted {
                        peer.wanted_pulls.insert(topic, wanted);
                    }
                    break;
                }
            }
        }
        match start_pull(app, room_id, queue, peer, topic, part, window)? {
            Some(asked) => {
                if part != RoomScopedTopicPullPart::OBJECTS {
                    repair.pull_asked(&topic);
                }
                peer.pulls.insert(
                    topic,
                    OutgoingPull {
                        part,
                        windows: VecDeque::from([asked]),
                        complete: false,
                        progressed: now,
                        drops: app.scoped_room_runtime.pending_drops(room_id),
                        opening_round: peer.opening.round_for_topic(topic),
                        stored: 0,
                        then_lanes,
                    },
                );
            }
            None => repair.release_pull(&topic),
        }
    }
    for (topic, wanted) in barred {
        peer.wanted_pulls.insert(topic, wanted);
    }
    for (topic, pull) in &mut peer.pulls {
        while pull.part != RoomScopedTopicPullPart::OBJECTS
            && !pull.complete
            && pull.windows.len() < SCOPED_SYNC_PULL_WINDOWS_IN_FLIGHT
        {
            // A request the writer refused was never sent: the next frame
            // or tick asks again.
            if !send_pull_continuation(queue, *topic, pull.part, window)? {
                break;
            }
            repair.pull_asked(topic);
            pull.windows.push_back(window);
            pull.progressed = now;
        }
    }
    Ok(())
}

/// ADR 0055 plan slice S46g: the waiting pull whose turn comes next: the
/// Space topic's, then -- while no pull of the Space topic runs or waits --
/// any, and an objects-only one at any time. A channel's operations rest on
/// the Space's (a new device pulls the Space first, then each channel).
fn next_wanted_pull(
    peer: &PeerKnowledge,
    space_topic: RoomScopeId,
) -> Option<(RoomScopeId, RoomScopedTopicPullPart)> {
    if let Some((part, _)) = peer.wanted_pulls.get(&space_topic) {
        return Some((space_topic, *part));
    }
    let space_pulled = peer.pulling(&space_topic);
    peer.wanted_pulls
        .iter()
        .find(|(_, (part, _))| !space_pulled || *part == RoomScopedTopicPullPart::OBJECTS)
        .map(|(topic, (part, _))| (*topic, *part))
}

/// ADR 0055 plan slice S46g: asks the peer for the first window of `part`
/// of `topic`, at most `window` operations above this side's tips
/// ([`own_pull_tips`]), their objects from this device's own history anchor
/// in the channel on; returns the window asked for. An objects-only pull
/// names, as its tips, the oldest publications of the topic this device
/// reads and holds without their objects ([`objects::objectless_from`]) past
/// those its pass named already, with their creation times' range, and
/// returns `None` -- asking nothing -- when none remain: the pass is over,
/// and the topic waits for the next anti-entropy tick
/// ([`PeerKnowledge::retry_objects`]).
fn start_pull(
    app: &Arc<HubApp>,
    room_id: RoomId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    topic: RoomScopeId,
    part: RoomScopedTopicPullPart,
    window: u16,
) -> Result<Option<u16>, ScopedSyncError> {
    let store = app.store();
    let local_account_id = app.scoped_rooms().local_account_id()?;
    let channel_id = known_topic_scopes(store, room_id, topic)?
        .iter()
        .find(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
        .and_then(|scope| scope.channel_id);
    let objects_from = match channel_id {
        Some(channel_id) => {
            objects::channel_objects_from(app, room_id, local_account_id, channel_id)?
        }
        None => None,
    };
    if part != RoomScopedTopicPullPart::OBJECTS {
        let tips = own_pull_tips(store, room_id, topic, part)?;
        let objects_from = objects_from.filter(|from| *from > 0);
        let sent = send_topic_pull(queue, topic, part, tips, window, objects_from, None)?;
        return Ok(sent.then_some(window));
    }
    let Some(from) = objects_from else {
        return Ok(None);
    };
    // Past the publications this pass named already, which the peer did not
    // bring; the same creation time may list more than one.
    let named = peer.objects_named.get(&topic).copied();
    let from = named.map_or(from, |(created_at_ms, _)| from.max(created_at_ms));
    let limit = usize::from(window);
    let listed: Vec<objects::Objectless> =
        objects::objectless_from(store, room_id, topic, from, 2 * limit)?
            .into_iter()
            .filter(|listed| {
                named.is_none_or(|named| (listed.created_at_ms, listed.tip.operation_id) > named)
            })
            .take(limit)
            .collect();
    let (Some(first), Some(last)) = (listed.first(), listed.last()) else {
        peer.objects_exhausted.insert(topic);
        return Ok(None);
    };
    let Some(until) = last.created_at_ms.checked_add(1) else {
        return Ok(None);
    };
    let named = (last.created_at_ms, last.tip.operation_id);
    let mut tips: Vec<RoomScopedTopicPullTip> = listed.iter().map(|listed| listed.tip).collect();
    tips.sort_unstable();
    tips.dedup();
    let count = pull_window(tips.len());
    let sent = send_topic_pull(
        queue,
        topic,
        part,
        tips,
        count,
        Some(first.created_at_ms),
        Some(until),
    )?;
    if !sent {
        return Ok(None);
    }
    peer.objects_named.insert(topic, named);
    Ok(Some(count))
}

/// ADR 0055 plan slice S46g: this side's tips of `part` of `topic`, what a
/// pull names, ascending: the greatest position it holds of every chain of
/// the topic's governance scope, from its governance positions
/// ([`governance_positions`], plan slice S46m), and of every chain of its
/// writer lanes, from their chain states.
fn own_pull_tips(
    store: &Store,
    room_id: RoomId,
    topic: RoomScopeId,
    part: RoomScopedTopicPullPart,
) -> Result<Vec<RoomScopedTopicPullTip>, ScopedSyncError> {
    let authority =
        part == RoomScopedTopicPullPart::AUTHORITY || part == RoomScopedTopicPullPart::ALL;
    let lanes = part == RoomScopedTopicPullPart::LANES || part == RoomScopedTopicPullPart::ALL;
    let mut tips = Vec::new();
    for scope in known_topic_scopes(store, room_id, topic)? {
        let scope_id = derive_room_scope_id(&scope)?;
        if scope.kind == RoomScopeKind::WRITER_LANE {
            if !lanes {
                continue;
            }
            for tip in index::lane_chain_tips(store, scope_id)? {
                tips.push(RoomScopedTopicPullTip {
                    chain: scope_id,
                    device_id: tip.device_id,
                    device_generation: tip.device_generation,
                    seq: tip.seq,
                    operation_id: tip.operation_id,
                });
            }
        } else if authority {
            let mut chains: BTreeMap<(DeviceId, u32), (u64, RoomOperationId)> = BTreeMap::new();
            for record in governance_positions(store, scope_id)? {
                let position = (record.seq, record.operation_id);
                let (_, device_id, device_generation) = record.chain;
                let greatest = chains
                    .entry((device_id, device_generation))
                    .or_insert(position);
                *greatest = (*greatest).max(position);
            }
            for ((device_id, device_generation), (seq, operation_id)) in chains {
                tips.push(RoomScopedTopicPullTip {
                    chain: scope_id,
                    device_id,
                    device_generation,
                    seq,
                    operation_id,
                });
            }
        }
    }
    tips.sort_unstable();
    tips.dedup();
    Ok(tips)
}

/// ADR 0055 plan slice S46g: asks for the first window of a pull of `part`
/// of `topic`, at most `window` operations, naming `tips` in pages of
/// [`ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS`] -- at most
/// [`SCOPED_SYNC_MAX_PULL_TIP_PAGES`] of them, beyond which the responder
/// sends the chains left out from their start -- or one empty page for
/// none. Must-deliver, like every heads round; `false` when the writer
/// refused a page, and the request was not sent whole.
fn send_topic_pull(
    queue: &WriterQueue,
    topic: RoomScopeId,
    part: RoomScopedTopicPullPart,
    mut tips: Vec<RoomScopedTopicPullTip>,
    window: u16,
    objects_from: Option<u64>,
    objects_until: Option<u64>,
) -> Result<bool, ScopedSyncError> {
    let most = usize::from(SCOPED_SYNC_MAX_PULL_TIP_PAGES) * ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS;
    tips.truncate(most);
    let pages: Vec<Vec<RoomScopedTopicPullTip>> = if tips.is_empty() {
        vec![Vec::new()]
    } else {
        tips.chunks(ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS)
            .map(<[RoomScopedTopicPullTip]>::to_vec)
            .collect()
    };
    let last = pages.len() - 1;
    tracing::debug!(
        target: super::diag::JOIN,
        topic = %crate::latency_trace::Short(topic.as_bytes()),
        part = ?part,
        tips = tips.len(),
        window,
        objects_from = ?objects_from,
        objects_until = ?objects_until,
        "topic pull: asked"
    );
    for (index, page) in pages.into_iter().enumerate() {
        let tips_page = u16::try_from(index)
            .map_err(|_| ScopedSyncError::Protocol("topic pull tips page count overflowed"))?;
        let pull = RoomScopedTopicPull {
            topic,
            part,
            tips: RoomScopedTopicPullTips::new(page)?,
            tips_page,
            last_tips_page: index == last,
            window,
            continuation: false,
            objects_from,
            objects_until,
        };
        // A page the writer refused ends the request there, never sent
        // whole; a later fresh pull replaces what the peer took of it.
        if !queue.enqueue_required(topic_pull_frame(pull))? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// ADR 0055 plan slice S46g: asks for the next window of the pull of `part`
/// of `topic`, at most `window` operations; must-deliver, `false` when the
/// writer refused it.
fn send_pull_continuation(
    queue: &WriterQueue,
    topic: RoomScopeId,
    part: RoomScopedTopicPullPart,
    window: u16,
) -> Result<bool, ScopedSyncError> {
    let pull = RoomScopedTopicPull {
        topic,
        part,
        tips: RoomScopedTopicPullTips::new(Vec::new())?,
        tips_page: 0,
        last_tips_page: true,
        window,
        continuation: true,
        objects_from: None,
        objects_until: None,
    };
    queue.enqueue_required(topic_pull_frame(pull))
}

fn topic_pull_frame(pull: RoomScopedTopicPull) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::TopicPull(pull),
    }
}

/// ADR 0055 plan slice S46g: ends one window of the pull of `topic` this
/// side serves: `sent` operations came before it, and `complete` says
/// nothing of the pull remains. Must-deliver, like a `WantOps` answer, on
/// the writer's bulk class with the window it ends.
fn send_pull_end(
    queue: &WriterQueue,
    topic: RoomScopeId,
    sent: u16,
    complete: bool,
) -> Result<(), ScopedSyncError> {
    // A refused end leaves the requester to its patience
    // (`SCOPED_SYNC_PULL_PATIENCE`), after which heads take over.
    let _queued = queue.enqueue_bulk(RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::TopicPullEnd {
            topic,
            sent,
            complete,
        },
    })?;
    Ok(())
}

/// ADR 0055 plan slice S46g: one window of a pull this side asked for
/// ended: `sent` operations came before it -- admitted, or waiting, already
/// -- and `complete` says nothing of the pull remains. An end of no pull of
/// this side's is ignored. A window that ends empty and not complete -- a
/// pull the peer does not serve, or a topic it judges this side may not
/// read -- gives the pull up at once, without counting as progress, and
/// heads take over. Once the last window of a complete pull ended, the pull
/// is done, and the heads it parked are asked for
/// ([`release_parked_heads`]). A complete pull of a topic's operations from
/// a peer of another account is a catch-up on the topic (design section
/// 3.7), like an equal digest -- the registry notes it -- only when this
/// device is caught up indeed ([`pull_caught_up`]); else the next
/// equal digest decides. An objects-only pull goes on with the topic's
/// publications past those it named. SR-A1: a pull that ends leaves the
/// topic to the room's other sessions again ([`RepairSession::release_pull`]).
#[allow(clippy::too_many_arguments)]
fn handle_topic_pull_end(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    device: &DeviceKeyBundle,
    queue: &WriterQueue,
    repair: &RepairSession,
    peer: &mut PeerKnowledge,
    topic: RoomScopeId,
    sent: u16,
    complete: bool,
) {
    let Some(pull) = peer.pulls.get_mut(&topic) else {
        pull_diag(
            room_id,
            peer_account_id,
            topic,
            "end_of_unknown_pull",
            usize::from(sent),
            complete,
        );
        return;
    };
    tracing::debug!(
        target: super::diag::JOIN,
        room = %crate::latency_trace::Short(room_id.as_bytes()),
        peer = %crate::latency_trace::Short(peer_account_id.as_bytes()),
        topic = %crate::latency_trace::Short(topic.as_bytes()),
        part = ?pull.part,
        sent,
        complete,
        stored = pull.stored,
        "topic pull: window ended"
    );
    if sent == 0 && !complete {
        peer.pulls.remove(&topic);
        repair.release_pull(&topic);
        return;
    }
    if pull.windows.pop_front().is_none() {
        return;
    }
    // SR-A1 (M5): a window that ended keeps the pull's claim alive. H1: only
    // while windows store something new; a peer declaring `sent` without
    // sending anything new loses the claim after a few windows.
    let stored = std::mem::take(&mut pull.stored) > 0 || (sent == 0 && complete);
    if pull.part != RoomScopedTopicPullPart::OBJECTS && !repair.pull_progress(&topic, stored) {
        peer.pulls.remove(&topic);
        return;
    }
    if stored {
        pull.progressed = tokio::time::Instant::now();
    }
    pull.complete |= complete;
    if !pull.windows.is_empty() || !pull.complete {
        return;
    }
    let (part, drops, opening_round) = (pull.part, pull.drops, pull.opening_round);
    let then_lanes = pull.then_lanes;
    peer.pulls.remove(&topic);
    repair.release_pull(&topic);
    if then_lanes
        && super::app_room::topic_lanes(app, room_id, topic)
            .is_ok_and(|lanes| lanes == super::app_room::TopicLanes::OpenedAppRoom)
    {
        peer.want_pull(topic, RoomScopedTopicPullPart::LANES);
    }
    if part == RoomScopedTopicPullPart::OBJECTS {
        peer.want_pull(topic, RoomScopedTopicPullPart::OBJECTS);
        if peer.opening.advertises(topic) {
            peer.opening.request_refresh();
        }
        return;
    }
    peer.unknown_heads.remove(&topic);
    if pull_caught_up(app, room_id, topic, drops) {
        let before = peer.opening.status();
        if let Some(round) = opening_round {
            if peer.opening.pulled_in_round(topic, round) {
                // Even a zero-operation complete pull frees a bounded queue
                // slot. Refill remaining catalog work on the coalesced turn,
                // never by scanning the whole catalog on each pull frame.
                peer.opening.request_refresh();
                let _ = send_opening_ack(queue, peer);
            } else {
                // A catalog received while this pull ran needs its own
                // comparison/pull; old completion cannot authorize its ACK.
                peer.opening.request_refresh();
            }
        } else if peer.opening.advertises(topic) {
            peer.opening.request_refresh();
        }
        if peer.opening.status() != before {
            app.scoped_room_runtime
                .runtime_events()
                .publish(super::registry::ScopedRuntimeEvent::Room(room_id));
        }
        // The M8 catch-up marker fires for any peer's completed pull (see the digest call
        // site's own comment); the in-memory record stays other-account-only.
        note_topic_exchange(app, room_id, topic, true);
        if app.scoped_rooms().local_account_id().ok() != Some(peer_account_id)
            && app
                .scoped_room_runtime
                .note_digest_exchange(room_id, topic, true)
        {
            caught_up_on(app, device, room_id, topic);
        }
    }
}

/// ADR 0062 N1: a session opening of `room_id` completed. With a peer of another account, this
/// device holds every scope that peer shows it, so a removed sibling's past may be fixed now.
fn opening_settled(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    peer_account_id: AccountId,
) {
    if app.scoped_rooms().local_account_id().ok() != Some(peer_account_id)
        && app.scoped_room_runtime.note_room_opened(room_id)
    {
        super::sweep::fix_device_pasts(app, device, room_id);
    }
}

/// ADR 0062 R3, H6, N1: this device just caught up on `topic` of `room_id`; a topic's catch-up
/// completing is when a removed sibling's past gets fixed -- once the Space is caught up and every
/// readable channel's authority scope is held -- never each equal digest.
fn caught_up_on(app: &Arc<HubApp>, device: &DeviceKeyBundle, room_id: RoomId, _topic: RoomScopeId) {
    super::sweep::fix_device_pasts(app, device, room_id);
}

/// ADR 0055 plan slice S46g (the review's B1): whether a pull of `topic`
/// that ended complete leaves this device caught up on it: nothing of the
/// topic waits in the room's pending buffer -- on an author's authority not
/// relayed yet, say -- and the buffer dropped nothing since the pull
/// started, when it had dropped `drops` operations. A pull that brought
/// what this device could not keep ends complete all the same.
fn pull_caught_up(app: &HubApp, room_id: RoomId, topic: RoomScopeId, drops: u64) -> bool {
    let runtime = &app.scoped_room_runtime;
    if runtime.pending_drops(room_id) != drops {
        return false;
    }
    !runtime.update_pending(room_id, |entries| {
        entries.iter().any(|entry| {
            derive_room_scoped_gossip_topic(&entry.operation.unsigned.id_body.scope)
                .ok()
                .is_none_or(|pending| pending == Some(topic))
        })
    })
}

/// Notes this device's exchange on `topic` with ANY peer, a digest found
/// `equal` or not, or a topic pull that ended complete: the first time a
/// channel topic catches up, writes this device's read marker at its
/// newest row (the S46 design's M8, `super::registry`'s
/// `note_channel_caught_up_on_exchange`, gated there on the Synced origin).
/// Deliberately not the in-memory S37g record device losses wait on, nor a
/// device-loss statement -- both stay other-account-only, and are this
/// function's own two call sites' job, alongside this call, not this
/// function's (review round 1, fix round 2). A failure here is logged,
/// never ending the session.
fn note_topic_exchange(app: &Arc<HubApp>, room_id: RoomId, topic: RoomScopeId, equal: bool) {
    if let Err(error) = app
        .scoped_rooms()
        .note_channel_caught_up_on_exchange(room_id, topic, equal)
    {
        tracing::debug!(
            ?error,
            "scoped sync: a channel's catch-up marker was not written"
        );
    }
}

/// ADR 0055 plan slice S46g (O3, the S46 design's erratum E7): asks for an
/// objects-only pull of every channel topic the peer may read in which this
/// device holds publications it reads without their objects -- what a
/// widening of its history leaves, a leave and a rejoin's gap included --
/// unless a pull of it runs or waits, or its pass named every one already
/// since the last anti-entropy tick. One range read of the objectless list
/// per channel.
fn want_objects(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    let store = app.store();
    let local_account_id = app.scoped_rooms().local_account_id()?;
    for scope in visible_scopes_for_peer(app, room_id, peer_account_id)? {
        let (RoomScopeKind::CHANNEL_AUTHORITY, Some(channel_id)) = (scope.kind, scope.channel_id)
        else {
            continue;
        };
        let topic = derive_room_scope_id(&scope)?;
        if peer.objects_exhausted.contains(&topic)
            || peer.pulls.contains_key(&topic)
            || peer.wanted_pulls.contains_key(&topic)
        {
            continue;
        }
        let Some(from) = objects::channel_objects_from(app, room_id, local_account_id, channel_id)?
        else {
            continue;
        };
        if !objects::objectless_from(store, room_id, topic, from, 1)?.is_empty() {
            peer.want_pull(topic, RoomScopedTopicPullPart::OBJECTS);
        }
    }
    Ok(())
}

/// P-KEY-BUNDLE: answers a `KeyBundleFetch` with every asked part of the
/// bundle `hash` names that this device holds as its sealer or a custodian,
/// each as a bulk frame of its own; a part not held is not sent, and the
/// asker tries its next holder. Every part is ciphertext to its devices.
/// TH-37: the parts go only to a current member of `room_id`, judged as an
/// `AuthorityRequest` is ([`serve_authority_request`]), and only for a
/// bundle of `room_id` itself, as its header names it; anyone else is sent
/// nothing, exactly as for a bundle not held. External findings 5, C17: the
/// parts are read in the read lane ([`ServeLanes`]), off the async workers.
async fn serve_key_bundle_parts(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    hash: [u8; 32],
    parts: Vec<u16>,
) -> Result<(), ScopedSyncError> {
    serve_in_read_lane(app, queue, move |app, queue| {
        serve_key_bundle_parts_now(app, room_id, peer_account_id, queue, hash, &parts)
    })
    .await
}

/// [`serve_key_bundle_parts`]'s work, on the blocking pool.
fn serve_key_bundle_parts_now(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    hash: [u8; 32],
    parts: &[u16],
) -> Result<(), ScopedSyncError> {
    if !governance::state(app, room_id)?.is_member(peer_account_id) {
        return Ok(());
    }
    let header = app
        .store()
        .room_scoped_key_bundle_part(&hash, 0)
        .map_err(ScopedRoomError::from)?
        .and_then(|bytes| {
            hub_core::codec::decode_canonical_body::<hub_core::key_bundle::KeyBundleHeader>(&bytes)
                .ok()
        });
    if header.is_none_or(|header| header.room_id != room_id) {
        return Ok(());
    }
    for &index in parts {
        let Some(bytes) = app
            .store()
            .room_scoped_key_bundle_part(&hash, index)
            .map_err(ScopedRoomError::from)?
        else {
            continue;
        };
        let Ok(bytes) = RoomScopedKeyBundlePartBytes::new(bytes) else {
            continue;
        };
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::KeyBundlePart { hash, index, bytes },
        };
        // A refused part leaves the asker to its next holder.
        let _queued = queue.enqueue_bulk(frame)?;
    }
    Ok(())
}

/// ADR 0055 plan slice S46g: serves one `TopicPull` of the peer's (see the
/// module doc's "Topic pulls"). A fresh pull of a topic replaces any pull of
/// it this side served and takes its tips page by page; once its last page
/// came, and for each continuation, one window is served
/// ([`serve_pull_window`]). A continuation or a later tips page of no pull
/// this side serves ends at once, empty and not complete: nothing was
/// served. At most
/// [`SCOPED_SYNC_MAX_PULLS`] pulls are served at once: a fresh one of a
/// further topic ends the one started longest ago, which its requester
/// likely gave up. A tips page out of order or past
/// [`SCOPED_SYNC_MAX_PULL_TIP_PAGES`], or a continuation of a pull still
/// taking tips or of another part, is a protocol violation.
fn serve_topic_pull(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    pulls: &mut BTreeMap<RoomScopeId, ServedPull>,
    pull: RoomScopedTopicPull,
) -> Result<(), ScopedSyncError> {
    #[cfg(any(test, feature = "swarm-hooks"))]
    let _timer = super::metrics::Timer::start(super::metrics::Phase::PullServe);
    let topic = pull.topic;
    // Webxdc S6r2: an app room's lanes come only to a pull that asks for them by name
    // (`LANES`), so a member that never opens the room never receives them.
    let pull = if pull.part == RoomScopedTopicPullPart::ALL
        && super::app_room::is_app_room_topic(app, room_id, topic)?
    {
        RoomScopedTopicPull {
            part: RoomScopedTopicPullPart::AUTHORITY,
            ..pull
        }
    } else {
        pull
    };
    tracing::debug!(
        target: super::diag::JOIN,
        room = %crate::latency_trace::Short(room_id.as_bytes()),
        peer = %crate::latency_trace::Short(peer_account_id.as_bytes()),
        topic = %crate::latency_trace::Short(topic.as_bytes()),
        part = ?pull.part,
        tips = pull.tips.as_slice().len(),
        tips_page = pull.tips_page,
        window = pull.window,
        continuation = pull.continuation,
        objects_from = ?pull.objects_from,
        "topic pull: request served"
    );
    if pull.continuation {
        match pulls.get(&topic) {
            None => return send_pull_end(queue, topic, 0, false),
            Some(served) if !served.ready || served.part != pull.part => {
                return Err(ScopedSyncError::Protocol(
                    "a topic pull continued before its tips were in, or as another part",
                ));
            }
            Some(_) => {}
        }
        return serve_pull_window(
            app,
            room_id,
            peer_account_id,
            queue,
            pulls,
            topic,
            pull.window,
        );
    }
    if pull.tips_page == 0 {
        if !pulls.contains_key(&topic)
            && pulls.len() >= SCOPED_SYNC_MAX_PULLS
            && let Some(oldest) = pulls
                .iter()
                .min_by_key(|(_, served)| served.started)
                .map(|(topic, _)| *topic)
        {
            pulls.remove(&oldest);
        }
        pulls.insert(
            topic,
            ServedPull {
                part: pull.part,
                started: tokio::time::Instant::now(),
                tips: Vec::new(),
                next_page: 0,
                ready: false,
                objects_from: pull.objects_from,
                objects_until: pull.objects_until,
                cursors: BTreeMap::new(),
                authority: None,
                lanes: None,
            },
        );
    }
    // SYNC-ROBUST: a later tips page of no pull this side serves -- one a
    // fresh pull pushed out, say -- ends that pull like a continuation of
    // one, never the session.
    let Some(served) = pulls.get_mut(&topic) else {
        return send_pull_end(queue, topic, 0, false);
    };
    if served.ready
        || pull.part != served.part
        || pull.tips_page != served.next_page
        || pull.tips_page >= SCOPED_SYNC_MAX_PULL_TIP_PAGES
    {
        return Err(ScopedSyncError::Protocol(
            "a topic pull's tips pages came out of order",
        ));
    }
    served.tips.extend(pull.tips.into_inner());
    served.next_page = served.next_page.saturating_add(1);
    if !pull.last_tips_page {
        return Ok(());
    }
    served.ready = true;
    start_cursors(app.store(), served)?;
    serve_pull_window(
        app,
        room_id,
        peer_account_id,
        queue,
        pulls,
        topic,
        pull.window,
    )
}

/// How many topic pulls the device serves at once across all its sessions, each on tokio's
/// blocking pool: a pull's tips lookups and its governance order read the store for as long
/// as the requester's tips and the topic's history make them, so none runs on an async
/// worker, and a flood of pulls from many sessions waits here instead of taking the whole
/// blocking pool.
const PULL_SERVE_LANE: usize = 4;

/// How long a pull waits for the pull lane before it is answered empty and not complete
/// (external findings 5, C15): a full lane answers at once instead of holding the session.
const PULL_SERVE_WAIT: Duration = Duration::from_millis(500);
/// S2: the longest a `WantOps` answer waits for one of the device's read permits.
const WANT_OPS_SERVE_WAIT: Duration = Duration::from_secs(2);

/// How many authority answers, `WantOps` answers and key bundle reads the device serves at
/// once across all its sessions, each on tokio's blocking pool (external findings 5, C16,
/// C17): what each reads is bounded, so a serve waits its turn here rather than answering
/// busy, and never on an async worker.
const READ_SERVE_LANE: usize = 4;

/// The device's blocking-pool lanes for what sessions serve ([`PULL_SERVE_LANE`],
/// [`READ_SERVE_LANE`]). A serve takes its lane's permit before it starts and its blocking
/// task holds it to the end, so a session that ends meanwhile frees nothing a serve still
/// uses (external findings 5, C15).
pub(super) struct ServeLanes {
    pulls: Arc<tokio::sync::Semaphore>,
    reads: Arc<tokio::sync::Semaphore>,
    /// Test-only: a gate the next pull's blocking work waits on before it starts.
    #[cfg(test)]
    pull_gate: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl Default for ServeLanes {
    fn default() -> Self {
        Self {
            pulls: Arc::new(tokio::sync::Semaphore::new(PULL_SERVE_LANE)),
            reads: Arc::new(tokio::sync::Semaphore::new(READ_SERVE_LANE)),
            #[cfg(test)]
            pull_gate: std::sync::Mutex::new(None),
        }
    }
}

/// Runs `work` on the blocking pool once the read lane has room, its permit held until
/// `work` returns. `work` gets the session's queue while the session holds it; a session
/// gone meanwhile serves nothing. A serve that panicked ends the session as a panicked task
/// would.
async fn serve_in_read_lane(
    app: &Arc<HubApp>,
    queue: &WriterQueue,
    work: impl FnOnce(&Arc<HubApp>, &WriterQueue) -> Result<(), ScopedSyncError> + Send + 'static,
) -> Result<(), ScopedSyncError> {
    let permit = Arc::clone(&app.scoped_room_runtime.serve_lanes.reads)
        .acquire_owned()
        .await
        .map_err(|_| ScopedSyncError::TaskPanicked)?;
    let app = Arc::clone(app);
    let queue = queue.downgrade();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        match queue.upgrade() {
            Some(queue) => work(&app, &queue),
            None => Ok(()),
        }
    })
    .await
    .map_err(|_| ScopedSyncError::TaskPanicked)?
}

/// [`serve_topic_pull`] off the async workers, in the bounded pull lane. The session awaits
/// it before it reads its next frame, so one session has at most one pull served at a time;
/// the pulls it serves travel to the blocking task and back. A pull that finds the lane
/// still full after [`PULL_SERVE_WAIT`] is answered at once, empty and not complete, as a
/// pull this side does not serve: its requester gives it up and heads take over. A serve
/// that panicked ends the session as a panicked task would.
async fn serve_topic_pull_off_worker(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    pull: RoomScopedTopicPull,
) -> Result<(), ScopedSyncError> {
    let lane = Arc::clone(&app.scoped_room_runtime.serve_lanes.pulls);
    let permit = match tokio::time::timeout(PULL_SERVE_WAIT, lane.acquire_owned()).await {
        Ok(permit) => permit.map_err(|_| ScopedSyncError::TaskPanicked)?,
        Err(_) => {
            peer.served.remove(&pull.topic);
            return send_pull_end(queue, pull.topic, 0, false);
        }
    };
    let mut pulls = std::mem::take(&mut peer.served);
    let app = Arc::clone(app);
    let queue = queue.downgrade();
    let (pulls, result) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        #[cfg(test)]
        let gate = app
            .scoped_room_runtime
            .serve_lanes
            .pull_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        #[cfg(test)]
        if let Some(gate) = gate {
            let _ = gate.recv();
        }
        // The session holds its queue until this returns; a gone one serves nothing.
        let result = match queue.upgrade() {
            Some(queue) => {
                serve_topic_pull(&app, room_id, peer_account_id, &queue, &mut pulls, pull)
            }
            None => Ok(()),
        };
        (pulls, result)
    })
    .await
    .map_err(|_| ScopedSyncError::TaskPanicked)?;
    peer.served = pulls;
    result
}

/// ADR 0055 plan slice S46g: where a served pull goes on after on each chain
/// its requester names: its tip, unless this side holds another operation at
/// that position of the lane chain -- a fork -- where it goes on
/// [`SCOPED_SYNC_PULL_FORK_BACKTRACK`] positions below it, where their
/// branches agree again at the latest. A tip this side does not hold with
/// nothing else at its position is one the requester is ahead on. A
/// governance chain's fork is found as its order is built
/// ([`authority_order`]). An objects-only pull's tips name publications, not
/// chains, and leave the cursors alone.
fn start_cursors(store: &Store, served: &mut ServedPull) -> Result<(), ScopedSyncError> {
    if served.part == RoomScopedTopicPullPart::OBJECTS {
        return Ok(());
    }
    for tip in &served.tips {
        let held = index::content_place(store, tip.operation_id)?.is_some_and(|place| {
            place.lane_scope == tip.chain
                && place.device_id == tip.device_id
                && place.device_generation == tip.device_generation
                && place.seq == tip.seq
        });
        let same_position = index::chain_positions(
            store,
            tip.chain,
            tip.device_id,
            tip.device_generation,
            tip.seq,
            tip.seq,
            2,
        )?;
        let forked = if held {
            same_position.iter().any(|(_, id)| *id != tip.operation_id)
        } else {
            !same_position.is_empty()
        };
        let cursor = if forked {
            (
                tip.seq.saturating_sub(SCOPED_SYNC_PULL_FORK_BACKTRACK),
                None,
            )
        } else {
            (tip.seq, Some(tip.operation_id))
        };
        served
            .cursors
            .insert((tip.chain, tip.device_id, tip.device_generation), cursor);
    }
    Ok(())
}

/// ADR 0055 plan slice S46g (design section 6.1): serves one window of the
/// pull of `topic` this side serves, at most `window` operations above the
/// requester's tips and what the pull's earlier windows sent, in `OpsPush`
/// frames, then its `TopicPullEnd`. The authority part is the topic's
/// governance scope's operations ([`authority_order`]), the lanes part its
/// writer lanes' ([`LaneMerge`]), `ALL` the first whole and then the
/// second, and `OBJECTS` the publications its tips name, with their objects
/// ([`objects_window`]). A channel object goes only to a requester that
/// reads its publication, never one of a publication created before the
/// pull's `objects_from` (O3). The scopes are those the peer may read now: a
/// topic it may not read, or no longer, ends the pull, empty and not
/// complete -- nothing of it was served.
fn serve_pull_window(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    pulls: &mut BTreeMap<RoomScopeId, ServedPull>,
    topic: RoomScopeId,
    window: u16,
) -> Result<(), ScopedSyncError> {
    let store = app.store();
    let mut scopes = Vec::new();
    for scope in visible_scopes_for_peer(app, room_id, peer_account_id)? {
        if derive_room_scoped_gossip_topic(&scope)? == Some(topic) {
            scopes.push(scope);
        }
    }
    if scopes.is_empty() {
        pull_diag(
            room_id,
            peer_account_id,
            topic,
            "serve_refused_topic_not_visible",
            0,
            false,
        );
        pulls.remove(&topic);
        return send_pull_end(queue, topic, 0, false);
    }
    let Some(served) = pulls.get_mut(&topic) else {
        pull_diag(
            room_id,
            peer_account_id,
            topic,
            "serve_no_such_pull",
            0,
            false,
        );
        return send_pull_end(queue, topic, 0, false);
    };
    let mut entitlement = objects::ObjectEntitlement::new(peer_account_id);
    let mut budget = WindowBudget::new(usize::from(window));
    let (operations, complete) = if served.part == RoomScopedTopicPullPart::OBJECTS {
        let operations =
            objects_window(app, room_id, &scopes, served, &mut entitlement, &mut budget)?;
        (operations, true)
    } else {
        operations_window(store, &scopes, served, &mut budget)?
    };
    let objects_from = served.objects_from.unwrap_or(0);
    if complete {
        pulls.remove(&topic);
    }
    // SYNC-ROBUST: a window travels on the writer's bulk class, behind live
    // pushes but for its guaranteed share (`super::writer`).
    let frames = ops_push_frames_for(store, operations, |operation| {
        Ok(operation.unsigned.id_body.created_at_ms >= objects_from
            && entitlement.sends(app, room_id, operation)?)
    })?;
    // SR-A1 (B1): a frame the writer refused ends the window there, with
    // what it queued, never complete -- the window has a hole, which no
    // catch-up may count as caught up -- and the pull is served no more,
    // its cursors past what never went out; the requester's heads take over.
    let mut queued = 0_usize;
    for frame in frames {
        let carried = match &frame.kind {
            RoomScopedFrameKind::OpsPush { ops, .. } => ops.as_slice().len(),
            _ => 0,
        };
        if !queue.enqueue_bulk(frame)? {
            pull_diag(
                room_id,
                peer_account_id,
                topic,
                "serve_writer_refused",
                queued,
                false,
            );
            pulls.remove(&topic);
            return send_pull_end(queue, topic, pull_window(queued), false);
        }
        queued += carried;
    }
    pull_diag(
        room_id,
        peer_account_id,
        topic,
        "serve_window",
        queued,
        complete,
    );
    send_pull_end(queue, topic, pull_window(queued), complete)
}

/// Rank 59 diagnostics: one topic pull event on this session, served or
/// asked: what happened, how many operations it carried and whether the
/// pull is complete.
fn pull_diag(
    room_id: RoomId,
    peer_account_id: AccountId,
    topic: RoomScopeId,
    what: &'static str,
    operations: usize,
    complete: bool,
) {
    tracing::debug!(
        target: super::diag::JOIN,
        room = %crate::latency_trace::Short(room_id.as_bytes()),
        peer = %crate::latency_trace::Short(peer_account_id.as_bytes()),
        topic = %crate::latency_trace::Short(topic.as_bytes()),
        what,
        operations,
        complete,
        "topic pull"
    );
}

/// ADR 0055 plan slice S46g: the operations of the pull `served` of the
/// topic of `scopes` one window takes (`budget`) -- its authority part
/// first, then its lanes -- and whether none remain after them. Each part's
/// order is built as the part starts, from the requester's tips, and kept
/// for the pull's later windows.
fn operations_window(
    store: &Store,
    scopes: &[RoomScopeIdBody],
    served: &mut ServedPull,
    budget: &mut WindowBudget,
) -> Result<(Vec<SignedRoomScopedOperation>, bool), ScopedSyncError> {
    let authority = served.part == RoomScopedTopicPullPart::AUTHORITY
        || served.part == RoomScopedTopicPullPart::ALL;
    let lanes = served.part == RoomScopedTopicPullPart::LANES
        || served.part == RoomScopedTopicPullPart::ALL;
    let mut operations = Vec::new();
    if authority {
        if served.authority.is_none() {
            let order = match scopes
                .iter()
                .find(|scope| scope.kind != RoomScopeKind::WRITER_LANE)
            {
                Some(scope) => authority_order(store, *scope, &mut served.cursors)?,
                None => VecDeque::new(),
            };
            served.authority = Some(order);
        }
        if let Some(order) = served.authority.as_mut() {
            operations = authority_window(store, order, budget)?;
            if !order.is_empty() {
                return Ok((operations, false));
            }
        }
    }
    if lanes {
        if served.lanes.is_none() {
            let lane_scopes: Vec<RoomScopeIdBody> = scopes
                .iter()
                .filter(|scope| scope.kind == RoomScopeKind::WRITER_LANE)
                .copied()
                .collect();
            served.lanes = Some(LaneMerge::start(store, &lane_scopes, &served.cursors)?);
        }
        if let Some(merge) = served.lanes.as_mut() {
            operations.extend(merge.take(store, budget)?);
            return Ok((operations, merge.is_done()));
        }
    }
    Ok((operations, true))
}

/// ADR 0055 plan slice S46g: what one served window still takes -- at most
/// the operations its request asked for, and [`SCOPED_SYNC_PULL_WINDOW_BYTES`]
/// of operations and channel objects past its first operation, which it
/// always takes.
struct WindowBudget {
    operations: usize,
    bytes: usize,
    taken: usize,
}

impl WindowBudget {
    fn new(operations: usize) -> Self {
        Self {
            operations,
            bytes: SCOPED_SYNC_PULL_WINDOW_BYTES,
            taken: 0,
        }
    }

    /// Takes `operation` when it fits, and says whether it did.
    fn take(&mut self, operation: &SignedRoomScopedOperation) -> bool {
        if self.taken >= self.operations {
            return false;
        }
        let bytes = pushed_bytes(operation);
        if self.taken > 0 && bytes > self.bytes {
            return false;
        }
        self.bytes = self.bytes.saturating_sub(bytes);
        self.taken += 1;
        true
    }
}

/// About how many bytes `operation` and its channel object take in a push:
/// its body with [`SCOPED_SYNC_OPERATION_OVERHEAD_BYTES`], and for a
/// publication the ciphertext its commitment names.
fn pushed_bytes(operation: &SignedRoomScopedOperation) -> usize {
    let body = &operation.unsigned.id_body;
    let object = if body.operation_kind == RoomOperationKind::MESSAGE {
        decode_scoped_channel_publication(operation).map_or(0, |publication| {
            usize::try_from(publication.commitment.binding.ciphertext_bytes).unwrap_or(usize::MAX)
        })
    } else {
        0
    };
    body.operation_body
        .len()
        .saturating_add(SCOPED_SYNC_OPERATION_OVERHEAD_BYTES)
        .saturating_add(object)
}

/// Whether the position `(seq, operation_id)` of a chain lies above
/// `cursor`, where a served pull goes on after; every position does without
/// one.
fn above(cursor: Option<&PullCursor>, seq: u64, operation_id: RoomOperationId) -> bool {
    cursor.is_none_or(|cursor| (seq, Some(operation_id)) > *cursor)
}

/// ADR 0055 plan slice S46g: a served pull's governance part, built once as
/// the part starts: `scope`'s records above `cursors`, in the order this
/// side stored them -- by room revision, then position in its commit, which
/// places each after its parents. A requester's tip this side does not hold,
/// where the scope holds another record of its chain at the same position,
/// is a fork: that chain goes on [`SCOPED_SYNC_PULL_FORK_BACKTRACK`]
/// positions below it. Plan slice S46m: read off the governance positions
/// (`room_scoped_gov_positions`, design section 6.2) in one range read,
/// never an operation.
fn authority_order(
    store: &Store,
    scope: RoomScopeIdBody,
    cursors: &mut BTreeMap<PullChain, PullCursor>,
) -> Result<VecDeque<(RoomScopeId, RoomOperationId)>, ScopedSyncError> {
    let scope_id = derive_room_scope_id(&scope)?;
    let records = governance_positions(store, scope_id)?;
    let held: BTreeSet<RoomOperationId> =
        records.iter().map(|record| record.operation_id).collect();
    let mut forked = BTreeSet::new();
    for record in &records {
        if let Some((seq, Some(tip))) = cursors.get(&record.chain)
            && *seq == record.seq
            && !held.contains(tip)
        {
            forked.insert(record.chain);
        }
    }
    for chain in forked {
        if let Some(cursor) = cursors.get_mut(&chain) {
            *cursor = (
                cursor.0.saturating_sub(SCOPED_SYNC_PULL_FORK_BACKTRACK),
                None,
            );
        }
    }
    let mut above_cursors: Vec<(u64, u32, RoomOperationId)> = records
        .iter()
        .filter(|record| above(cursors.get(&record.chain), record.seq, record.operation_id))
        .map(|record| (record.revision, record.position, record.operation_id))
        .collect();
    above_cursors.sort_unstable();
    Ok(above_cursors
        .into_iter()
        .map(|(_, _, operation_id)| (scope_id, operation_id))
        .collect())
}

/// ADR 0055 plan slice S46m: every stored record of the governance scope
/// `scope_id`, by its `room_scoped_gov_positions` row: one range read over
/// the topic, never an operation. A row that does not read is left out,
/// logged.
fn governance_positions(
    store: &Store,
    scope_id: RoomScopeId,
) -> Result<Vec<GovernancePosition>, ScopedSyncError> {
    let rows = store
        .room_scoped_index_range(
            RoomScopedIndexTable::GovPositions,
            &gov_positions_key(
                scope_id,
                ChainRef::from_bytes([0; 32]),
                0,
                RoomOperationId::from_bytes([0; 32]),
            ),
            &gov_positions_key(
                scope_id,
                ChainRef::from_bytes([u8::MAX; 32]),
                u64::MAX,
                RoomOperationId::from_bytes([u8::MAX; 32]),
            ),
            usize::MAX,
        )
        .map_err(ScopedRoomError::from)?;
    Ok(rows
        .iter()
        .filter_map(|(key, value)| {
            let position = GovernancePosition::decode(scope_id, key, value);
            if position.is_none() {
                tracing::warn!(
                    scope = ?scope_id,
                    "scoped sync: a stored governance position is malformed"
                );
            }
            position
        })
        .collect())
}

/// ADR 0055 plan slice S46m: one stored governance record's place, as its
/// `room_scoped_gov_positions` row names it: its device chain in its topic,
/// its position there, and the room revision and position in that commit
/// it was stored at.
struct GovernancePosition {
    chain: PullChain,
    seq: u64,
    operation_id: RoomOperationId,
    revision: u64,
    position: u32,
}

impl GovernancePosition {
    /// The row `key`, `value` of the topic `scope_id`: `None` when it does
    /// not read.
    fn decode(scope_id: RoomScopeId, key: &[u8], value: &[u8]) -> Option<Self> {
        let seq = u64::from_be_bytes(key.get(64..72)?.try_into().ok()?);
        let operation_id = RoomOperationId::from_bytes(key.get(72..104)?.try_into().ok()?);
        let revision = u64::from_be_bytes(value.get(..8)?.try_into().ok()?);
        let position = u32::from_be_bytes(value.get(8..12)?.try_into().ok()?);
        let device_id = DeviceId::from_bytes(value.get(12..44)?.try_into().ok()?);
        let generation = u32::from_be_bytes(value.get(44..48)?.try_into().ok()?);
        Some(Self {
            chain: (scope_id, device_id, generation),
            seq,
            operation_id,
            revision,
            position,
        })
    }
}

/// ADR 0055 plan slice S46g: what one window takes (`budget`) of a served
/// pull's governance `order` ([`authority_order`]), each operation read as
/// it is taken; one this side no longer holds is skipped.
fn authority_window(
    store: &Store,
    order: &mut VecDeque<(RoomScopeId, RoomOperationId)>,
    budget: &mut WindowBudget,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedSyncError> {
    let mut sent = Vec::new();
    while let Some((scope_id, operation_id)) = order.front().copied() {
        let Some(operation) = store
            .room_scoped_durable_operation(scope_id, operation_id)
            .map_err(ScopedRoomError::from)?
        else {
            order.pop_front();
            continue;
        };
        if !budget.take(&operation) {
            break;
        }
        order.pop_front();
        sent.push(operation);
    }
    Ok(sent)
}

/// ADR 0055 plan slice S46g: where an operation of a lane chain sorts in a
/// pull's merge -- by creation time, then chain, then position.
type PullKey = (u64, PullChain, u64, RoomOperationId);

/// ADR 0055 plan slice S46g (design section 6.1): a served pull's lanes
/// part: the chains of the topic's writer lanes above the requester's tips,
/// merged by creation time with each chain in its own order. Built as the
/// part starts, from the lanes' chain states, and kept across the pull's
/// windows: each chain holds the operation it sends next and positions read
/// ahead from the index, so a window reads the operations it sends and the
/// next of each chain it moves on, never a chain it leaves alone. A chain
/// that grows once the part started is followed as far as its reads reach;
/// a chain that starts later is not, and the topic's heads bring it.
#[derive(Default)]
struct LaneMerge {
    chains: BTreeMap<PullChain, ChainFront>,
    heap: BinaryHeap<Reverse<PullKey>>,
}

/// One chain of a [`LaneMerge`]: the operation it sends next, and what lies
/// past it.
struct ChainFront {
    front: SignedRoomScopedOperation,
    ahead: ChainAhead,
}

impl LaneMerge {
    /// The merge of the chains of `lanes` above `cursors`.
    fn start(
        store: &Store,
        lanes: &[RoomScopeIdBody],
        cursors: &BTreeMap<PullChain, PullCursor>,
    ) -> Result<Self, ScopedSyncError> {
        let mut merge = Self::default();
        for lane in lanes {
            let lane_scope = derive_room_scope_id(lane)?;
            for tip in index::lane_chain_tips(store, lane_scope)? {
                let chain = (lane_scope, tip.device_id, tip.device_generation);
                let cursor = cursors.get(&chain).copied();
                if !above(cursor.as_ref(), tip.seq, tip.operation_id) {
                    continue;
                }
                let mut ahead = ChainAhead {
                    positions: VecDeque::new(),
                    read: cursor,
                    exhausted: false,
                };
                if let Some(front) = ahead.next(store, chain)? {
                    merge.heap.push(Reverse(pull_key(chain, &front)));
                    merge.chains.insert(chain, ChainFront { front, ahead });
                }
            }
        }
        Ok(merge)
    }

    /// The operations one window takes (`budget`), the oldest first.
    fn take(
        &mut self,
        store: &Store,
        budget: &mut WindowBudget,
    ) -> Result<Vec<SignedRoomScopedOperation>, ScopedSyncError> {
        let mut sent = Vec::new();
        while let Some(Reverse((_, chain, _, _))) = self.heap.peek().copied() {
            let Some(chain_front) = self.chains.get_mut(&chain) else {
                self.heap.pop();
                continue;
            };
            if !budget.take(&chain_front.front) {
                break;
            }
            self.heap.pop();
            match chain_front.ahead.next(store, chain)? {
                Some(next) => {
                    self.heap.push(Reverse(pull_key(chain, &next)));
                    sent.push(std::mem::replace(&mut chain_front.front, next));
                }
                None => {
                    if let Some(done) = self.chains.remove(&chain) {
                        sent.push(done.front);
                    }
                }
            }
        }
        Ok(sent)
    }

    /// Whether every chain was sent whole.
    fn is_done(&self) -> bool {
        self.heap.is_empty()
    }
}

/// Where `operation`, of the lane chain `chain`, sorts in a pull's merge.
fn pull_key(chain: PullChain, operation: &SignedRoomScopedOperation) -> PullKey {
    let body = &operation.unsigned.id_body;
    (
        body.created_at_ms,
        chain,
        body.author_seq,
        operation.unsigned.operation_id,
    )
}

/// ADR 0055 plan slice S46g: the positions of one lane chain a pull reads
/// ahead from the index, [`SCOPED_SYNC_PULL_CHAIN_READ`] at a time.
struct ChainAhead {
    /// Read and not taken yet, ascending.
    positions: VecDeque<(u64, RoomOperationId)>,
    /// The greatest position read, or where the pull goes on after on the
    /// chain; the next read starts at its sequence number, whose other
    /// operations -- a fork's -- lie above it too.
    read: Option<PullCursor>,
    /// The chain ends with what was read.
    exhausted: bool,
}

impl ChainAhead {
    /// The next operation of `chain` past those taken: the first position
    /// read whose operation this side still holds.
    fn next(
        &mut self,
        store: &Store,
        chain: PullChain,
    ) -> Result<Option<SignedRoomScopedOperation>, ScopedSyncError> {
        let (lane_scope, device_id, device_generation) = chain;
        loop {
            if let Some((_, operation_id)) = self.positions.pop_front() {
                if let Some(operation) = store
                    .room_scoped_durable_operation(lane_scope, operation_id)
                    .map_err(ScopedRoomError::from)?
                {
                    return Ok(Some(operation));
                }
                continue;
            }
            if self.exhausted {
                return Ok(None);
            }
            let from = self.read.map_or(1, |(seq, _)| seq.max(1));
            let positions = index::chain_positions_after(
                store,
                lane_scope,
                device_id,
                device_generation,
                from,
                u64::MAX,
                self.read,
                SCOPED_SYNC_PULL_CHAIN_READ,
            )?;
            self.exhausted = positions.len() < SCOPED_SYNC_PULL_CHAIN_READ;
            if let Some((seq, operation_id)) = positions.last() {
                self.read = Some((*seq, Some(*operation_id)))
            }
            self.positions.extend(positions);
        }
    }
}

/// ADR 0055 plan slice S46g (O3, the S46 design's erratum E7): the
/// publications an objects-only pull's tips name that this side holds with
/// their objects, in the topic's writer lanes (`scopes`), created in the
/// pull's range and read by its requester (`entitlement`), as many as one
/// window takes (`budget`); the rest wait for its requester's next pass.
fn objects_window(
    app: &Arc<HubApp>,
    room_id: RoomId,
    scopes: &[RoomScopeIdBody],
    served: &ServedPull,
    entitlement: &mut objects::ObjectEntitlement,
    budget: &mut WindowBudget,
) -> Result<Vec<SignedRoomScopedOperation>, ScopedSyncError> {
    let store = app.store();
    let mut lanes = BTreeSet::new();
    for scope in scopes {
        if scope.kind == RoomScopeKind::WRITER_LANE {
            lanes.insert(derive_room_scope_id(scope)?);
        }
    }
    let from = served.objects_from.unwrap_or(0);
    let until = served.objects_until.unwrap_or(u64::MAX);
    let mut sent = Vec::new();
    for tip in &served.tips {
        if !lanes.contains(&tip.chain) {
            continue;
        }
        let Some(operation) = store
            .room_scoped_durable_operation(tip.chain, tip.operation_id)
            .map_err(ScopedRoomError::from)?
        else {
            continue;
        };
        let created_at_ms = operation.unsigned.id_body.created_at_ms;
        if created_at_ms < from
            || created_at_ms >= until
            || !entitlement.sends(app, room_id, &operation)?
            || resolve_object_for_operation(store, &operation)?.is_none()
        {
            continue;
        }
        if !budget.take(&operation) {
            break;
        }
        sent.push(operation);
    }
    Ok(sent)
}

/// Answers one `WantOps` (module doc step 3). Every requested id is looked
/// up with one point read: a writer-lane operation by its content row, a
/// governance one in the governance scopes the peer may see. Operations of a
/// scope the peer may not see are never sent.
///
/// ADR 0055 plan slice S46g (design section 6.1): a writer-lane operation is
/// answered per chain -- its chain's positions from the least asked for up
/// to the greatest ([`lane_answer`]), with the parts of the same lane's
/// other chains its operations name as causal parents -- merged across
/// chains by creation time, oldest first. A live peer asks for what gossip
/// did not bring it, and lacks nothing below it; the S46g load regression
/// came from answering from its last shown position, a range gossip had
/// mostly brought already. A position asked for again at or below one sent
/// on its chain is a chase: the peer lacks the chain below it, and the
/// answer starts at the greatest position the peer showed it holds there,
/// or the chain's first. No walk of the lane's history and no read of a
/// whole scope happens.
///
/// SR-A1: a chain asked for at two positions or more is answered the same,
/// from the least up to the greatest, and is taken for a range repair
/// (`super::repair`): never a chase, its least position -- the peer's tip
/// there -- skipped only when the peer showed it holds it, and nothing else
/// skipped for having been sent before (M1), since a peer asks again for
/// what it lost. Two operation repairs of one chain in one frame are served
/// alike: the requester lacks the lower, so, its chain stored in order,
/// every position up to the greater too. The peer asks for the rest of a
/// range from its new tip; heads still follow an answer cut short, and an
/// empty answer names the heads of every lane asked for. What goes to the
/// peer is noted sent only once the writer queued it (B1): a frame the writer
/// refused ends the answer there.
///
/// A governance operation keeps the answer of ADR 0055 plan slice S37d
/// (design section 6.2): its same-scope ancestors the peer has not shown it
/// holds -- named in its heads or pushes, or below the heads of its latest
/// heads round of the scope ([`PeerKnowledge::heads_closure`]) -- nor was
/// sent in this session are walked, `previous_operation_id` and
/// `causal_parents` transitively, and sent **oldest first**, reading the
/// scope's operations one by one in one read transaction, however long its
/// history (a 5,000-member Space's governance passes 10,000 records), never
/// all of it at once. Governance goes first; the answer
/// carries at most [`SCOPED_SYNC_WANT_ANSWER_OPERATIONS`], and when more
/// remains, the scopes' heads follow it and the peer asks again. A channel
/// object goes only to a peer that reads its publication
/// ([`objects::ObjectEntitlement`], O3).
/// External findings 5, C17: answered in the read lane ([`ServeLanes`]), off the async
/// workers; the session's knowledge of its peer travels to the blocking task and back.
async fn serve_want_ops(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    operation_ids: &[RoomOperationId],
) -> Result<(), ScopedSyncError> {
    // 0.0.3 review S2: the device's few read permits are shared by every session; a peer
    // asking back to back no longer holds this session's turn without bound. Past the wait the
    // round goes unanswered, and the peer asks again at its next anti-entropy round.
    let permit = match tokio::time::timeout(
        WANT_OPS_SERVE_WAIT,
        Arc::clone(&app.scoped_room_runtime.serve_lanes.reads).acquire_owned(),
    )
    .await
    {
        Ok(permit) => permit.map_err(|_| ScopedSyncError::TaskPanicked)?,
        Err(_) => {
            tracing::debug!(
                ?room_id,
                "scoped sync: a WantOps round waited past its turn"
            );
            return Ok(());
        }
    };
    let mut knowledge = std::mem::take(peer);
    let app = Arc::clone(app);
    let queue = queue.downgrade();
    let operation_ids = operation_ids.to_vec();
    let (knowledge, result) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let result = match queue.upgrade() {
            Some(queue) => serve_want_ops_now(
                &app,
                room_id,
                peer_account_id,
                &queue,
                &mut knowledge,
                &operation_ids,
            ),
            None => Ok(()),
        };
        (knowledge, result)
    })
    .await
    .map_err(|_| ScopedSyncError::TaskPanicked)?;
    *peer = knowledge;
    result
}

/// [`serve_want_ops`]'s work, on the blocking pool.
fn serve_want_ops_now(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    operation_ids: &[RoomOperationId],
) -> Result<(), ScopedSyncError> {
    #[cfg(any(test, feature = "swarm-hooks"))]
    let _timer = super::metrics::Timer::start(super::metrics::Phase::PullServe);
    let store = app.store();
    // P2.1: the governance scopes the peer may see, from the Space's state,
    // and of the lanes only those the asked operations lie in.
    let state = governance::state(app, room_id)?;
    let governance = visible_governance_scopes(&state, room_id, peer_account_id)
        .into_iter()
        .map(|scope| Ok((derive_room_scope_id(&scope)?, scope)))
        .collect::<Result<Vec<_>, ScopedSyncError>>()?;
    let mut lanes: BTreeMap<RoomScopeId, RoomScopeIdBody> = BTreeMap::new();

    // The requested operations: lane ones by chain, governance ones by the
    // scope that holds them.
    let mut asked: BTreeMap<_, Vec<(index::ContentPlace, RoomOperationId)>> = BTreeMap::new();
    let mut seeds: BTreeMap<RoomScopeId, Vec<SignedRoomScopedOperation>> = BTreeMap::new();
    #[cfg(feature = "scale-lab")]
    let mut lab_held = BTreeSet::new();
    let mut seen: BTreeSet<RoomOperationId> = BTreeSet::new();
    for operation_id in operation_ids {
        if !seen.insert(*operation_id) {
            continue;
        }
        if let Some(place) = index::content_place(store, *operation_id)? {
            let visible = lanes_visible(&state, place.channel_id, peer_account_id);
            #[cfg(feature = "swarm-hooks")]
            if crate::swarm_hooks::sync_trace_enabled() {
                super::sync_trace::state(
                    Some(room_id),
                    Some(place.channel_id),
                    "want_source_lookup",
                    &(
                        crate::swarm_hooks::sync_trace_hex(operation_id.as_bytes()),
                        peer_account_id,
                        visible,
                        place.seq,
                    ),
                );
            }
            if visible {
                lanes.insert(
                    place.lane_scope,
                    authoring::writer_scope(
                        room_id,
                        place.channel_id,
                        place.account_id,
                        place.membership,
                    ),
                );
                #[cfg(feature = "scale-lab")]
                if store
                    .room_scoped_durable_operation(place.lane_scope, *operation_id)
                    .ok()
                    .flatten()
                    .is_some()
                {
                    lab_held.insert(*operation_id);
                }
                asked
                    .entry(place.chain_key())
                    .or_default()
                    .push((place, *operation_id));
            }
            continue;
        }
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::sync_trace_enabled() {
            super::sync_trace::state(
                Some(room_id),
                None,
                "want_source_no_content_place",
                &crate::swarm_hooks::sync_trace_hex(operation_id.as_bytes()),
            );
        }
        // L3: an id no governance record of the Space has is no governance
        // scope's: one map lookup, never a read of every scope.
        if state.created_at(*operation_id).is_none() {
            continue;
        }
        for (scope_id, _) in &governance {
            if let Some(operation) = store
                .room_scoped_durable_operation(*scope_id, *operation_id)
                .map_err(ScopedRoomError::from)?
            {
                #[cfg(feature = "scale-lab")]
                lab_held.insert(*operation_id);
                seeds.entry(*scope_id).or_default().push(operation);
                break;
            }
        }
    }
    // SR-A1 (M1): the lanes asked for, whose heads an empty answer names.
    let asked_lanes: BTreeMap<RoomScopeId, RoomScopeIdBody> = asked
        .values()
        .filter_map(|positions| positions.first())
        .filter_map(|(place, _)| Some((place.lane_scope, *lanes.get(&place.lane_scope)?)))
        .collect();
    // SR-A1: the least position of each chain asked for at two or more.
    // It is an exclusive repair tip only when an earlier hint proves it held;
    // otherwise this is an inclusive multi-ID request.
    let tips: BTreeMap<_, (index::ContentPlace, RoomOperationId)> = asked
        .iter()
        .filter(|(_, positions)| positions.len() > 1)
        .filter_map(|(key, positions)| {
            let tip = positions
                .iter()
                .min_by_key(|(place, operation_id)| (place.seq, *operation_id))?;
            Some((*key, *tip))
        })
        .collect();
    // An operation asked for again did not stay with the peer -- it waited,
    // or was dropped there -- so nothing sent is taken for held any more. A
    // explicitly held range tip is not asked for again. An unknown low ID
    // remains a genuine ask, even when it appears with higher IDs.
    let range_tips: BTreeSet<RoomOperationId> = tips
        .values()
        .filter(|(_, operation_id)| peer.held.contains(operation_id))
        .map(|(_, operation_id)| *operation_id)
        .collect();
    let asked_again = operation_ids
        .iter()
        .any(|operation_id| !range_tips.contains(operation_id) && peer.sent.contains(operation_id));
    if asked_again {
        peer.forget_sent();
    }
    let mut wanted: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], WantedChain> = BTreeMap::new();
    for (key, positions) in asked {
        if let Some((tip, tip_id)) = tips.get(&key) {
            let upto = positions
                .iter()
                .map(|(place, _)| place.seq)
                .max()
                .unwrap_or(tip.seq);
            wanted.insert(
                key,
                WantedChain {
                    lane_scope: tip.lane_scope,
                    device_id: tip.device_id,
                    device_generation: tip.device_generation,
                    lowest: tip.seq,
                    upto,
                    chased: false,
                    ranged: true,
                    range_tip: Some((tip.seq, *tip_id)),
                    requested: positions.iter().map(|(_, id)| *id).collect(),
                },
            );
            continue;
        }
        for (place, operation_id) in positions {
            // Asked for again although sent: a chase, the peer lacking the
            // chain below it.
            let chased = peer
                .sent_positions
                .get_cursor(&key)
                .is_some_and(|sent| sent >= (place.seq, operation_id));
            want_chain(&mut wanted, &place, operation_id, chased);
        }
    }

    let mut answer: Vec<SignedRoomScopedOperation> = Vec::new();
    let mut unfinished: Vec<RoomScopeIdBody> = Vec::new();
    let mut walked: Vec<RoomScopeId> = Vec::new();
    for (scope_id, scope) in &governance {
        let Some(scope_seeds) = seeds.remove(scope_id) else {
            continue;
        };
        let room = SCOPED_SYNC_WANT_ANSWER_OPERATIONS.saturating_sub(answer.len());
        // The peer holds the scope's history up to the heads it showed.
        let held = peer.heads_closure(store, *scope_id)?;
        let (page, more) = missing_page(store, *scope_id, scope_seeds, peer, &held, room)?;
        if more {
            unfinished.push(*scope);
        }
        walked.push(*scope_id);
        answer.extend(page);
    }
    let room = SCOPED_SYNC_WANT_ANSWER_OPERATIONS.saturating_sub(answer.len());
    let mut lanes_answer = lane_answer(store, peer, wanted, room)?;
    let not_held = std::mem::take(&mut lanes_answer.not_held);
    unfinished.extend(
        lanes_answer
            .unfinished
            .iter()
            .filter_map(|lane_scope| lanes.get(lane_scope).copied()),
    );
    answer.extend(lanes_answer.operations);
    include_initial_anchor_in_first_answer(
        store,
        &state,
        peer_account_id,
        peer,
        operation_ids,
        &mut answer,
    );

    #[cfg(feature = "scale-lab")]
    let mut lab_not_held = 0_u32;
    #[cfg(feature = "scale-lab")]
    let mut lab_sent = BTreeSet::new();
    #[cfg(feature = "scale-lab")]
    let lab_record = |sent: &BTreeSet<RoomOperationId>, not_held: u32| {
        if let Ok(Some(identity)) = store.local_identity() {
            crate::lab_support::record(crate::lab_support::LabCounterEvent::RepairServed {
                device: identity.account_id(),
                asker: peer_account_id,
                asked: operation_ids
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
                held: lab_held.iter().copied().collect(),
                sent: sent.iter().copied().collect(),
                not_held,
                at: tokio::time::Instant::now().into_std(),
            });
        }
    };
    if answer.is_empty() && not_held.is_empty() {
        // SR-A1 (M1): nothing to send is never silence: the heads of what was
        // asked for show the peer where this side stands.
        for (lane_scope, scope) in asked_lanes {
            if !unfinished
                .iter()
                .any(|unfinished| derive_room_scope_id(unfinished).ok() == Some(lane_scope))
            {
                unfinished.push(scope);
            }
        }
        #[cfg(feature = "scale-lab")]
        lab_record(&lab_sent, lab_not_held);
        return queue_heads_for_scopes(store, &unfinished, queue);
    }
    let mut entitlement = objects::ObjectEntitlement::new(peer_account_id);
    let mut frames = ops_push_frames_for(store, answer, |operation| {
        Ok(entitlement.sends(app, room_id, operation)?)
    })?;
    name_not_held(&mut frames, not_held)?;
    // SR-A1 (B1): only what the writer queued counts as sent; a frame it
    // refused ends the answer there, and the peer, missing the rest, asks
    // again.
    for frame in frames {
        let sent: Vec<SignedRoomScopedOperation> = match &frame.kind {
            RoomScopedFrameKind::OpsPush { ops, .. } => ops.as_slice().to_vec(),
            _ => Vec::new(),
        };
        #[cfg(feature = "scale-lab")]
        let named_not_held = match &frame.kind {
            RoomScopedFrameKind::OpsPush { ext, .. } => ext
                .not_held_below
                .as_ref()
                .map_or(0, |chains| chains.as_slice().len() as u32),
            _ => 0,
        };
        if !queue.enqueue_required(frame)? {
            #[cfg(feature = "scale-lab")]
            lab_record(&lab_sent, lab_not_held);
            return Ok(());
        }
        #[cfg(feature = "scale-lab")]
        {
            lab_sent.extend(sent.iter().map(|op| op.unsigned.operation_id));
            lab_not_held += named_not_held;
        }
        note_answer_sent(peer, &sent)?;
    }
    // R6-I-04: the writer took the whole answer, so a walk it sent the last
    // of goes, with all it reached; one it refused stayed for the next.
    peer.retire_want_walks(&walked);
    #[cfg(feature = "scale-lab")]
    lab_record(&lab_sent, lab_not_held);
    // More of these scopes remains: their heads have the peer ask again.
    queue_heads_for_scopes(store, &unfinished, queue)
}

/// A first reply from a different live peer can overtake the initial anchor's
/// gossip push. Carry at most one directly held, initial ANCHORED predecessor,
/// using point reads only. Existing visibility, chain generation, floor and
/// answer/frame limits apply; never walk older history or recurse predecessors.
fn include_initial_anchor_in_first_answer(
    store: &Store,
    state: &GovernanceState,
    peer_account: AccountId,
    peer: &PeerKnowledge,
    asked: &[RoomOperationId],
    answer: &mut Vec<SignedRoomScopedOperation>,
) {
    if answer.len() >= SCOPED_SYNC_WANT_ANSWER_OPERATIONS {
        return;
    }
    for position in 0..answer.len() {
        let operation = &answer[position];
        let body = &operation.unsigned.id_body;
        if body.operation_kind != RoomOperationKind::MESSAGE
            || !asked.contains(&operation.unsigned.operation_id)
        {
            continue;
        }
        let Some(previous) = body.previous_operation_id else {
            continue;
        };
        if peer.knows(&previous) || answer.iter().any(|op| op.unsigned.operation_id == previous) {
            continue;
        }
        let Ok(Some(place)) = index::content_place(store, operation.unsigned.operation_id) else {
            continue;
        };
        let chain = place.chain_key();
        if !lanes_visible(state, place.channel_id, peer_account)
            || peer.positions.positions.contains_key(&chain)
            || peer.sent_positions.positions.contains_key(&chain)
        {
            continue;
        }
        let Ok(Some(prior_place)) = index::content_place(store, previous) else {
            continue;
        };
        if prior_place.chain_key() != chain || prior_place.seq.checked_add(1) != Some(place.seq) {
            continue;
        }
        let Ok(floor) = store.room_scoped_lane_floor(
            place.lane_scope,
            place.device_id,
            place.device_generation,
        ) else {
            continue;
        };
        if floor.is_some_and(|floor| prior_place.seq < floor.seq) {
            continue;
        }
        let Ok(Some(anchor)) = store.room_scoped_durable_operation(place.lane_scope, previous)
        else {
            continue;
        };
        let prior_body = &anchor.unsigned.id_body;
        if prior_body.scope != body.scope
            || prior_body.author_account_id != body.author_account_id
            || prior_body.author_device_id != body.author_device_id
            || prior_body.author_device_generation != body.author_device_generation
            || prior_body.previous_operation_id.is_some()
            || hub_core::room_scoped_writer::decode_room_scoped_writer_anchored(&anchor).is_err()
        {
            continue;
        }
        answer.insert(position, anchor);
        return;
    }
}

/// SR-A1 (B1): notes that the writer queued `operations`, part of a
/// `WantOps` answer, for this session's peer: each as sent, and a
/// writer-lane one's position on its chain as sent there.
fn note_answer_sent(
    peer: &mut PeerKnowledge,
    operations: &[SignedRoomScopedOperation],
) -> Result<(), ScopedSyncError> {
    peer.note_sent(
        operations
            .iter()
            .map(|operation| operation.unsigned.operation_id),
    );
    for operation in operations {
        let body = &operation.unsigned.id_body;
        if body.scope.kind == RoomScopeKind::WRITER_LANE {
            let chain = lane_chain_key(
                derive_room_scope_id(&body.scope)?,
                body.author_device_id,
                body.author_device_generation,
            );
            peer.note_sent_position(chain, body.author_seq, operation.unsigned.operation_id);
        }
    }
    Ok(())
}

/// ADR 0055 plan slice S46g: one lane chain a `WantOps` answer owes its
/// peer part of -- the chain, the least and greatest positions asked for,
/// and whether the peer chases it, asking for a position at or below one
/// this side sent it, or (SR-A1) asks for it as a range from its tip, which
/// it resumes itself should the answer cut it short.
#[derive(Clone, Debug)]
struct WantedChain {
    lane_scope: RoomScopeId,
    device_id: DeviceId,
    device_generation: u32,
    lowest: u64,
    upto: u64,
    chased: bool,
    ranged: bool,
    range_tip: Option<(u64, RoomOperationId)>,
    requested: BTreeSet<RoomOperationId>,
}

/// Adds the position `place` names to `wanted`, widening its chain's range
/// and noting a chase (`chased`), and returns whether the range grew
/// upwards.
fn want_chain(
    wanted: &mut BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], WantedChain>,
    place: &index::ContentPlace,
    operation_id: RoomOperationId,
    chased: bool,
) -> bool {
    match wanted.get_mut(&place.chain_key()) {
        Some(chain) => {
            chain.requested.insert(operation_id);
            let grows = place.seq > chain.upto;
            chain.upto = chain.upto.max(place.seq);
            chain.lowest = chain.lowest.min(place.seq);
            chain.chased |= chased;
            grows
        }
        None => {
            wanted.insert(
                place.chain_key(),
                WantedChain {
                    lane_scope: place.lane_scope,
                    device_id: place.device_id,
                    device_generation: place.device_generation,
                    lowest: place.seq,
                    upto: place.seq,
                    chased,
                    ranged: false,
                    range_tip: None,
                    requested: BTreeSet::from([operation_id]),
                },
            );
            true
        }
    }
}

/// ADR 0055 plan slice S46g: the lane part of one `WantOps` answer, and the
/// lanes whose chains it could not send in full.
struct LaneAnswer {
    operations: Vec<SignedRoomScopedOperation>,
    unfinished: BTreeSet<RoomScopeId>,
    /// P-RANGED-HISTORY D3: the asked chains this side holds only from a
    /// floor above the asked position, ascending, at most
    /// [`ROOM_SCOPED_SESSION_NOT_HELD_CHAINS`].
    not_held: Vec<RoomScopedNotHeld>,
}

/// ADR 0055 plan slice S46g: one chain of a [`lane_answer`]: the positions
/// read of it and not sent, and the operation it sends next, read as it
/// came to the front.
struct AnswerChain {
    prioritized: BTreeSet<RoomOperationId>,
    forked: bool,
    lane_scope: RoomScopeId,
    ahead: VecDeque<(u64, RoomOperationId)>,
    /// The greatest position read, or the one the chain was read from.
    read_to: Option<(u64, RoomOperationId)>,
    front: Option<SignedRoomScopedOperation>,
    /// Its range goes on past what one answer reads.
    truncated: bool,
}

/// ADR 0055 plan slice S46g (design section 6.1): the operations `wanted`
/// asks of its lane chains, at most `room`: each chain's positions from the
/// least asked for -- or, on a chain the peer chases, from its position on
/// it ([`PeerKnowledge::shown_position`]), its start when it showed none --
/// up to the greatest asked for, after the last one the peer showed it
/// holds, every operation at a position included; and, for each operation's
/// causal parent on another chain of its lane the peer lacks, that chain
/// from the parent up to it. The chains merge by creation time, each in its own order, oldest
/// first. A chain's positions come from the index, at most `room` of them,
/// and an operation is read only as it comes to the front of its chain, so
/// the answer reads the operations it sends and one more per chain, never a
/// lane's history. A lane whose chain goes on past what the answer carries
/// is unfinished, and so is every lane asked for when the answer has no room
/// left. SR-A1: the caller notes in `peer` what it sent, once the writer
/// queued it, and a chain asked for as a range skips only its least
/// position, and only when the peer showed it holds it.
fn lane_answer(
    store: &Store,
    peer: &mut PeerKnowledge,
    mut wanted: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], WantedChain>,
    room: usize,
) -> Result<LaneAnswer, ScopedSyncError> {
    if room == 0 {
        return Ok(LaneAnswer {
            operations: Vec::new(),
            unfinished: wanted.values().map(|want| want.lane_scope).collect(),
            not_held: Vec::new(),
        });
    }
    // P-RANGED-HISTORY D3: a chain asked for below the floor this side holds
    // it from is not answered at all -- what lies above the floor would only
    // wait at the peer for what lies below it -- but named, so the peer asks
    // another.
    let mut not_held = Vec::new();
    wanted.retain(|_, want| {
        let floor = store
            .room_scoped_lane_floor(want.lane_scope, want.device_id, want.device_generation)
            .ok()
            .flatten();
        match floor {
            Some(floor) if want.lowest < floor.seq => {
                if not_held.len() < ROOM_SCOPED_SESSION_NOT_HELD_CHAINS {
                    not_held.push(RoomScopedNotHeld {
                        lane_scope: want.lane_scope,
                        device_id: want.device_id,
                        device_generation: want.device_generation,
                        held_from: floor.seq,
                    });
                }
                false
            }
            _ => true,
        }
    });
    let mut chains: BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], AnswerChain> = BTreeMap::new();
    let mut fronts = BinaryHeap::new();
    let mut work: Vec<[u8; LANE_CHAIN_KEY_BYTES]> = wanted.keys().copied().collect();
    let mut operations = Vec::new();
    loop {
        while let Some(key) = work.pop() {
            let Some(want) = wanted.get(&key).cloned() else {
                continue;
            };
            let forked = match chains.get(&key) {
                Some(chain) => chain.forked,
                None => {
                    index::chain_positions(
                        store,
                        want.lane_scope,
                        want.device_id,
                        want.device_generation,
                        want.lowest,
                        want.lowest,
                        2,
                    )?
                    .len()
                        > 1
                        || index::chain_positions(
                            store,
                            want.lane_scope,
                            want.device_id,
                            want.device_generation,
                            want.upto,
                            want.upto,
                            2,
                        )?
                        .len()
                            > 1
                }
            };
            let from = match chains.get(&key) {
                Some(chain) => chain.read_to,
                None => {
                    // The peer asked for the position, so it lacks at least
                    // that one; a live peer lacks no more, gossip having
                    // brought it the rest. One that chases the chain lacks
                    // it below, from where it last showed it stands.
                    let asked = want.lowest.saturating_sub(1);
                    if forked {
                        Some((asked, RoomOperationId::from_bytes([u8::MAX; 32])))
                    } else if let Some(tip) =
                        want.range_tip.filter(|tip| peer.held.contains(&tip.1))
                    {
                        // An authenticated prior hint proves this exact low
                        // tip is held. A multi-ID request alone cannot prove it.
                        Some(tip)
                    } else if want.chased {
                        peer.shown_position(&key).map(|position| {
                            position.min((asked, RoomOperationId::from_bytes([u8::MAX; 32])))
                        })
                    } else {
                        Some((asked, RoomOperationId::from_bytes([u8::MAX; 32])))
                    }
                }
            };
            if from.is_some_and(|cursor| {
                cursor >= (want.upto, RoomOperationId::from_bytes([u8::MAX; 32]))
            }) {
                continue;
            }
            let positions = index::chain_positions_after(
                store,
                want.lane_scope,
                want.device_id,
                want.device_generation,
                1,
                want.upto,
                from.map(|(seq, id)| (seq, Some(id))),
                room.saturating_add(1),
            )?;
            let truncated = positions.len() > room;
            let positions: Vec<_> = positions.into_iter().take(room).collect();
            let read_to = positions.last().copied().or(from);
            // Only an exact held tip can be skipped on an unforked range.
            // Sent bytes are not held evidence. A forked sequence backtracks
            // and skips only individually held IDs, since one alternative
            // proves nothing about the others at that sequence.
            let known = if want.ranged && !forked {
                positions
                    .first()
                    .filter(|(seq, operation_id)| {
                        want.range_tip == Some((*seq, *operation_id))
                            && peer.held.contains(operation_id)
                    })
                    .map(|_| 0)
            } else {
                None
            };
            let chain = chains.entry(key).or_insert_with(|| AnswerChain {
                prioritized: BTreeSet::new(),
                forked,
                lane_scope: want.lane_scope,
                ahead: VecDeque::new(),
                read_to: from,
                front: None,
                truncated: false,
            });
            if known.is_some() {
                chain.ahead.clear();
            }
            if forked {
                for id in &want.requested {
                    if !peer.held.contains(id)
                        && chain.prioritized.insert(*id)
                        && let Some(place) = index::content_place(store, *id)?
                        && place.chain_key() == key
                    {
                        chain.ahead.push_back((place.seq, *id));
                    }
                }
            }
            chain.ahead.extend(
                positions
                    .into_iter()
                    .skip(known.map_or(0, |index| index + 1))
                    .filter(|(_, id)| {
                        if forked {
                            !peer.held.contains(id) && !chain.prioritized.contains(id)
                        } else {
                            want.ranged || !peer.knows(id)
                        }
                    }),
            );
            chain.read_to = read_to;
            chain.truncated = truncated;
            if chain.front.is_none() {
                next_answer_front(store, peer, &mut wanted, &mut work, &mut fronts, key, chain)?;
            }
        }
        if operations.len() >= room {
            break;
        }
        let Some(Reverse((_, key, _, _))) = fronts.pop() else {
            break;
        };
        let Some(chain) = chains.get_mut(&key) else {
            continue;
        };
        let Some(operation) = chain.front.take() else {
            continue;
        };
        operations.push(operation);
        next_answer_front(store, peer, &mut wanted, &mut work, &mut fronts, key, chain)?;
    }
    let unfinished = chains
        .values()
        .filter(|chain| chain.front.is_some() || !chain.ahead.is_empty() || chain.truncated)
        .map(|chain| chain.lane_scope)
        .collect();
    Ok(LaneAnswer {
        operations,
        unfinished,
        not_held,
    })
}

/// Reads the next operation of the answer chain `chain`, keyed `key`, this
/// side holds into its front and the merge (`fronts`), and wants, in
/// `wanted` and `work`, the part of each other chain of its lane that its
/// causal parents the peer lacks lie on.
fn next_answer_front(
    store: &Store,
    peer: &PeerKnowledge,
    wanted: &mut BTreeMap<[u8; LANE_CHAIN_KEY_BYTES], WantedChain>,
    work: &mut Vec<[u8; LANE_CHAIN_KEY_BYTES]>,
    fronts: &mut BinaryHeap<Reverse<MergeKey>>,
    key: [u8; LANE_CHAIN_KEY_BYTES],
    chain: &mut AnswerChain,
) -> Result<(), ScopedSyncError> {
    while let Some((_, operation_id)) = chain.ahead.pop_front() {
        let Some(operation) = store
            .room_scoped_durable_operation(chain.lane_scope, operation_id)
            .map_err(ScopedRoomError::from)?
        else {
            continue;
        };
        for parent in operation.unsigned.id_body.causal_parents.as_slice() {
            if peer.knows(parent) {
                continue;
            }
            let Some(place) = index::content_place(store, *parent)? else {
                continue;
            };
            if place.lane_scope == chain.lane_scope
                && place.chain_key() != key
                && want_chain(wanted, &place, *parent, false)
            {
                work.push(place.chain_key());
            }
        }
        fronts.push(Reverse(merge_key(key, &operation)));
        chain.front = Some(operation);
        return Ok(());
    }
    if chain.truncated {
        work.push(key);
    }
    Ok(())
}

/// ADR 0055 plan slice S46g: where an operation of a lane chain sorts when
/// chains merge -- by creation time, then chain, then position.
type MergeKey = (u64, [u8; LANE_CHAIN_KEY_BYTES], u64, RoomOperationId);

/// Where `operation`, of the lane chain `chain`, sorts when chains merge.
fn merge_key(chain: [u8; LANE_CHAIN_KEY_BYTES], operation: &SignedRoomScopedOperation) -> MergeKey {
    let body = &operation.unsigned.id_body;
    (
        body.created_at_ms,
        chain,
        body.author_seq,
        operation.unsigned.operation_id,
    )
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
    serve_want_rounds_for_test(
        app,
        room_id,
        peer_account_id,
        queue,
        peer_heads,
        &[operation_ids.to_vec()],
    )
    .await
}

/// Test-only (ADR 0055 plan slice S46g): [`serve_want_ops_for_test`] for
/// `rounds`, one `WantOps` each, answered in turn in one session.
#[cfg(test)]
pub(super) async fn serve_want_rounds_for_test(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    peer_heads: &[(RoomScopeIdBody, Vec<RoomOperationId>)],
    rounds: &[Vec<RoomOperationId>],
) -> Result<(), ScopedSyncError> {
    let mut peer = PeerKnowledge::default();
    for (scope, heads) in peer_heads {
        let scope_id = derive_room_scope_id(scope)?;
        peer.note_held(heads.iter().copied());
        peer.note_scope_heads(scope_id, scope.kind, 0, heads);
        for head in heads {
            if let Some(operation) = app
                .store()
                .room_scoped_durable_operation(scope_id, *head)
                .map_err(ScopedRoomError::from)?
            {
                peer.note_operation_position(scope_id, &operation);
            }
        }
    }
    for operation_ids in rounds {
        serve_want_ops(
            app,
            room_id,
            peer_account_id,
            queue,
            &mut peer,
            operation_ids,
        )
        .await?;
    }
    Ok(())
}

/// Test-only (R6-I-04): one session's `WantOps` answers, each over the
/// queue it is handed, with how many scopes' walks the session holds after.
#[cfg(test)]
#[derive(Default)]
pub(super) struct WantSessionForTest(PeerKnowledge);

#[cfg(test)]
impl WantSessionForTest {
    pub(super) async fn serve(
        &mut self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer_account_id: AccountId,
        queue: &WriterQueue,
        operation_ids: &[RoomOperationId],
    ) -> Result<(), ScopedSyncError> {
        serve_want_ops(
            app,
            room_id,
            peer_account_id,
            queue,
            &mut self.0,
            operation_ids,
        )
        .await
    }

    pub(super) fn walks(&self) -> usize {
        self.0.want_walks.len()
    }
}

/// Test-only (ADR 0055 plan slice S46g): serves `pulls`, frames of one
/// session's peer, in order ([`serve_topic_pull`]), as a session that served
/// nothing before them.
#[cfg(test)]
pub(super) fn serve_topic_pulls_for_test(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    pulls: Vec<RoomScopedTopicPull>,
) -> Result<(), ScopedSyncError> {
    let mut peer = PeerKnowledge::default();
    for pull in pulls {
        serve_topic_pull(app, room_id, peer_account_id, queue, &mut peer.served, pull)?;
    }
    Ok(())
}

/// Test-only: [`serve_topic_pulls_for_test`] as a session serves them, each off the async
/// workers in the bounded pull lane ([`serve_topic_pull_off_worker`]).
#[cfg(test)]
pub(super) async fn serve_topic_pulls_as_session_for_test(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    pulls: Vec<RoomScopedTopicPull>,
) -> Result<(), ScopedSyncError> {
    let mut peer = PeerKnowledge::default();
    for pull in pulls {
        serve_topic_pull_off_worker(app, room_id, peer_account_id, queue, &mut peer, pull).await?;
    }
    Ok(())
}

/// Test-only (ADR 0055 plan slice S46g): one session's topic pulls as their
/// requester, driven by hand over a queue from [`WriterQueue::new_for_test`],
/// registered with its room's repairs as a session over that queue (SR-A1).
#[cfg(test)]
pub(super) struct PullProbe {
    queue: WeakWriterQueue,
    peer: PeerKnowledge,
    repair: RepairSession,
}

#[cfg(test)]
impl PullProbe {
    /// A probe of `room_id` in `app`, as a session over `queue` would be.
    pub(super) fn new(app: &Arc<HubApp>, room_id: RoomId, queue: &WriterQueue) -> Self {
        let local_account_id = app
            .scoped_rooms()
            .local_account_id()
            .expect("the probe's app holds an account");
        Self {
            queue: queue.downgrade(),
            peer: PeerKnowledge::default(),
            repair: app
                .scoped_room_runtime
                .repairs()
                .join(room_id, local_account_id, queue, None),
        }
    }

    /// Asks for `part` of `topic` to be pulled ([`PeerKnowledge::want_pull`]).
    pub(super) fn want(&mut self, topic: RoomScopeId, part: RoomScopedTopicPullPart) {
        self.peer.want_pull(topic, part);
    }

    /// [`advance_pulls`].
    pub(super) fn advance(
        &mut self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        advance_pulls(app, room_id, queue, &self.repair, &mut self.peer)
    }

    /// One window of the pull of `topic` ended ([`handle_topic_pull_end`]).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn end(
        &mut self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer_account_id: AccountId,
        device: &DeviceKeyBundle,
        topic: RoomScopeId,
        sent: u16,
        complete: bool,
    ) {
        handle_topic_pull_end(
            app,
            room_id,
            peer_account_id,
            device,
            &self
                .queue
                .upgrade()
                .expect("the probe's writer queue is alive"),
            &self.repair,
            &mut self.peer,
            topic,
            sent,
            complete,
        );
    }

    /// The topics whose pulls run, each with its windows in flight.
    pub(super) fn running(&self) -> BTreeMap<RoomScopeId, usize> {
        self.peer
            .pulls
            .iter()
            .map(|(topic, pull)| (*topic, pull.windows.len()))
            .collect()
    }

    /// Whether a heads page of `scope` waits for a pull
    /// ([`PeerKnowledge::pull_blocked`]).
    pub(super) fn parks(
        &mut self,
        store: &Store,
        scope: &RoomScopeIdBody,
    ) -> Result<bool, ScopedSyncError> {
        let elsewhere = self.repair.pulls_elsewhere();
        self.peer
            .pull_blocked(store, scope, &mut BTreeMap::new(), &elsewhere)
    }
}

/// The next page of one scope's operations a `WantOps` answer owes its peer,
/// at most `room`, ancestors first, and whether more remains: `seeds`, the
/// requested operations, with every same-scope ancestor of theirs this device
/// holds that `peer` neither showed it holds, nor was sent, nor holds below
/// the heads it showed of the scope (`held`, see
/// [`PeerKnowledge::heads_closure`]). The walk reads at most
/// [`SCOPED_SYNC_WANT_WALK_READS`] operations an answer and goes on in the
/// next ([`WantWalk`]); what it has not settled yet waits, so whatever an
/// answer sends, the peer holds all it rests on.
fn missing_page(
    store: &Store,
    scope_id: RoomScopeId,
    seeds: Vec<SignedRoomScopedOperation>,
    peer: &mut PeerKnowledge,
    held: &BTreeSet<RoomOperationId>,
    room: usize,
) -> Result<(Vec<SignedRoomScopedOperation>, bool), ScopedSyncError> {
    let reader = store
        .room_scoped_durable_scope_reader(scope_id)
        .map_err(ScopedRoomError::from)?;
    let mut walk = peer.want_walks.remove(&scope_id).unwrap_or_default();
    let mut asked: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
    for seed in seeds {
        walk.seed(seed.unsigned.operation_id, same_scope_parents(&seed));
        asked.insert(seed.unsigned.operation_id, seed);
    }
    let known = |operation_id: &RoomOperationId| {
        !asked.contains_key(operation_id)
            && (peer.knows(operation_id) || held.contains(operation_id))
    };
    walk.advance(
        |operation_id| {
            Ok::<_, ScopedSyncError>(
                reader
                    .operation(operation_id)
                    .map_err(ScopedRoomError::from)?
                    .map(|operation| same_scope_parents(&operation)),
            )
        },
        known,
        SCOPED_SYNC_WANT_WALK_READS,
    )?;
    let (ids, more) = walk.page(known, room);
    let mut page = Vec::with_capacity(ids.len());
    for operation_id in ids {
        if let Some(operation) = asked.remove(&operation_id) {
            page.push(operation);
        } else if let Some(operation) = reader
            .operation(operation_id)
            .map_err(ScopedRoomError::from)?
        {
            page.push(operation);
        }
    }
    if !walk.is_finished() {
        peer.want_walks.insert(scope_id, walk);
    }
    Ok((page, more))
}

/// One scope's walk of its history for a peer's `WantOps` answers: a
/// depth-first walk from each requested operation in turn down its
/// same-scope parents, which settles an operation -- puts it on `ready` --
/// once every parent of it is settled or known to the peer, so `ready` is
/// always ancestors first. It reads at most a bounded number of operations
/// each answer ([`Self::advance`]) and goes on in the next, and only ever
/// holds operation ids.
#[derive(Default)]
pub(super) struct WantWalk {
    /// Requested operations not walked from yet, with their parents.
    seeds: VecDeque<(RoomOperationId, Vec<RoomOperationId>)>,
    /// The path being walked, each one a parent of the one below it, with
    /// the parents of it still to settle.
    path: Vec<(RoomOperationId, Vec<RoomOperationId>)>,
    /// Every operation the walk reached.
    reached: HashSet<RoomOperationId>,
    /// Settled operations, ancestors first, until the peer knows them.
    ready: VecDeque<RoomOperationId>,
    /// The ids in `seeds`, `path` and `ready`, kept in step with them, so a
    /// peer asking again for what is still being walked adds nothing.
    queued: HashSet<RoomOperationId>,
    on_path: HashSet<RoomOperationId>,
    in_ready: HashSet<RoomOperationId>,
}

impl WantWalk {
    /// Walks from `operation_id`, requested, next; one settled already is
    /// sent again.
    pub(super) fn seed(&mut self, operation_id: RoomOperationId, parents: Vec<RoomOperationId>) {
        if !self.reached.contains(&operation_id) {
            if self.queued.insert(operation_id) {
                self.seeds.push_back((operation_id, parents));
            }
        } else if !self.on_path.contains(&operation_id) && self.in_ready.insert(operation_id) {
            self.ready.push_back(operation_id);
        }
    }

    /// Walks on, reading at most `reads` operations with `parents_of`
    /// (`None` for one this device does not hold), and passing every one
    /// `known` says the peer holds. Returns how many it read.
    pub(super) fn advance<E>(
        &mut self,
        mut parents_of: impl FnMut(RoomOperationId) -> Result<Option<Vec<RoomOperationId>>, E>,
        known: impl Fn(&RoomOperationId) -> bool,
        reads: usize,
    ) -> Result<usize, E> {
        let Self {
            seeds,
            path,
            reached,
            ready,
            queued,
            on_path,
            in_ready,
        } = self;
        let mut read = 0;
        loop {
            if path.is_empty() {
                let Some((seed, parents)) = seeds.pop_front() else {
                    break;
                };
                queued.remove(&seed);
                if reached.insert(seed) {
                    on_path.insert(seed);
                    path.push((seed, parents));
                }
                continue;
            }
            let Some((_, parents)) = path.last_mut() else {
                break;
            };
            let next = loop {
                match parents.pop() {
                    Some(parent) if known(&parent) || reached.contains(&parent) => {}
                    other => break other,
                }
            };
            let Some(parent) = next else {
                if let Some((settled, _)) = path.pop() {
                    on_path.remove(&settled);
                    if in_ready.insert(settled) {
                        ready.push_back(settled);
                    }
                }
                continue;
            };
            if read == reads {
                if let Some((_, parents)) = path.last_mut() {
                    parents.push(parent);
                }
                break;
            }
            read += 1;
            reached.insert(parent);
            if let Some(grandparents) = parents_of(parent)? {
                on_path.insert(parent);
                path.push((parent, grandparents));
            }
        }
        Ok(read)
    }

    /// The next at most `room` settled operations the peer does not know
    /// yet, ancestors first, and whether more remains to send or walk. What
    /// it returns stays until the peer knows it, so a page the writer
    /// refused goes again.
    pub(super) fn page(
        &mut self,
        known: impl Fn(&RoomOperationId) -> bool,
        room: usize,
    ) -> (Vec<RoomOperationId>, bool) {
        let in_ready = &mut self.in_ready;
        self.ready.retain(|operation_id| {
            let keep = !known(operation_id);
            if !keep {
                in_ready.remove(operation_id);
            }
            keep
        });
        let page: Vec<RoomOperationId> = self.ready.iter().take(room).copied().collect();
        let more = self.ready.len() > page.len() || !self.path.is_empty() || !self.seeds.is_empty();
        (page, more)
    }

    /// Whether nothing is left to walk, and everything settled was paged.
    fn is_finished(&self) -> bool {
        self.path.is_empty() && self.seeds.is_empty() && self.ready.is_empty()
    }

    /// R6-I-04: whether nothing is left to walk and `known` holds all it
    /// settled -- its last page went -- so the walk, with every operation it
    /// reached, is done.
    fn spent(&self, known: impl Fn(&RoomOperationId) -> bool) -> bool {
        self.path.is_empty() && self.seeds.is_empty() && self.ready.iter().all(known)
    }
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

/// The operations of `scope_id` this device holds that are one of `roots` or
/// an ancestor of one, the nearest first, at most
/// [`SCOPED_SYNC_WANT_WALK_READS`] of them: what a `WantOps` answer passes as
/// held there. Past the bound, an older one it did not reach is walked as
/// missing and may go again, which the peer drops as held.
fn scope_ancestors(
    store: &Store,
    scope_id: RoomScopeId,
    roots: Vec<RoomOperationId>,
) -> Result<BTreeSet<RoomOperationId>, ScopedSyncError> {
    let mut reached = BTreeSet::new();
    let mut walk = VecDeque::from(roots);
    let reader = store
        .room_scoped_durable_scope_reader(scope_id)
        .map_err(ScopedRoomError::from)?;
    let mut reads = 0;
    while let Some(operation_id) = walk.pop_front() {
        if reached.contains(&operation_id) {
            continue;
        }
        if reads == SCOPED_SYNC_WANT_WALK_READS {
            break;
        }
        reads += 1;
        let found = reader
            .operation(operation_id)
            .map_err(ScopedRoomError::from)?
            .map(|operation| same_scope_parents(&operation));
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
/// [`send_ops_admitted`]). SR-A1: what the admission leaves missing goes to
/// the room's repairs ([`want_missing`]) -- an operation lying far past its
/// chain's tip left to its chain's range by admission itself, once its
/// signature verified -- and what the push brought settles the repairs that
/// asked for it ([`RepairSession::arrived`]). PB-A: the admission runs off
/// the async workers ([`process_inbound_push_off_workers`]).
#[allow(clippy::too_many_arguments)]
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
    repair: &RepairSession,
) -> Result<(), ScopedSyncError> {
    #[cfg(feature = "scale-lab")]
    repair.lab_received(&ops);
    #[cfg(feature = "swarm-hooks")]
    crate::swarm_hooks::note_pull_answer(
        ops.len(),
        ops.iter()
            .map(|operation| operation.unsigned.id_body.operation_body.len())
            .chain(objects.iter().map(|object| object.ciphertext.len()))
            .sum::<usize>() as u64,
    );
    peer.note_held(ops.iter().map(|operation| operation.unsigned.operation_id));
    for operation in &ops {
        if operation.unsigned.id_body.scope.kind == RoomScopeKind::WRITER_LANE {
            let scope_id = derive_room_scope_id(&operation.unsigned.id_body.scope)?;
            peer.note_operation_position(scope_id, operation);
        }
    }
    #[cfg(test)]
    repair.note_pulled(&ops, &objects);
    let received: Vec<RoomOperationId> = ops
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let answers_nudge = gossip.answers_nudge(&ops);
    let supplied = !ops.is_empty();
    // ADR 0055 plan slice S46g (O3): a publication this device holds without
    // its channel object, which the push now carries -- an objects-only
    // pull's answer -- goes to admission all the same, which stores the
    // object.
    let refills = held_without_objects(app.store(), &ops, &objects)?;
    let mut ops = gossip.unknown_operations(app.store(), ops)?;
    ops.extend(refills);
    if supplied && ops.is_empty() {
        // All held already: nothing this arrival changed.
        repair.arrived(&received, &[]);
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
    // S6: an operation waiting in the pending buffer that this push lets in
    // is progress too, though the push did not carry it.
    let pending_before = app.scoped_room_runtime.update_pending(room_id, |entries| {
        entries
            .iter()
            .map(|entry| entry.operation.unsigned.operation_id)
            .collect::<BTreeSet<_>>()
    });
    let arrival = admission::ScopedArrival::Pulled {
        origin: Some(peer_account_id),
    };
    let offered = ops.len();
    let outcome = process_inbound_push_off_workers(
        app,
        room_id,
        ops,
        objects,
        arrival,
        chase_budget,
        |scope| gossip.peer_may_read_scope(scope),
        |operation| gossip.is_arriving(operation),
    )
    .await
    .inspect_err(|error| {
        // What a local wait left unadmitted is asked for again: no pull
        // running meanwhile counts as a catch-up.
        if waits_locally(error) {
            app.scoped_room_runtime.note_pending_drops(room_id, offered);
        }
    })?;
    // ADR 0055 plan slice M11c: the room's duplicate table records these
    // verdicts too, so a later push or announcement of an operation left
    // pending or rejected here goes no further.
    gossip.settle(&[], Some(&outcome.report));
    send_ops_admitted(queue, delivery, &outcome.report)?;
    request_admitted_bundle_headers(app, room_id, queue, peer, &outcome.report)?;
    if answers_nudge {
        let asked: Vec<RoomOperationId> = outcome
            .missing
            .iter()
            .chain(&outcome.parked_references)
            .copied()
            .collect();
        if !asked.is_empty() {
            gossip.note_nudge_pulls(&asked);
        }
    }
    want_missing(app, gossip, repair, peer, &outcome)?;
    let (held, stored) = arrival_changes(&received, &outcome.report);
    repair.arrived(&held, &stored);
    note_pull_stored(peer, &received, &pending_before, &outcome.report)?;
    // ADR 0055 plan slice S27a: this session's own peer is exactly who
    // delivered the operations that just landed on `unknown_author_authorities`
    // -- see the module doc's "Account authority relay" for why that makes
    // it the right (and only) peer this round asks.
    request_authorities(
        app,
        room_id,
        queue,
        outcome.unknown_author_authorities,
        authority_relay,
    )?;
    Ok(())
}

/// H1: counts, for the topic pull each belongs to, the operations of
/// `received` that `report` newly admitted: a window's progress. S6: an
/// operation that was pending before this push and is admitted now counts
/// too, since the push did not have to carry it to make it progress.
fn note_pull_stored(
    peer: &mut PeerKnowledge,
    received: &[RoomOperationId],
    pending_before: &BTreeSet<RoomOperationId>,
    report: &admission::ScopedAdmissionReport,
) -> Result<(), ScopedSyncError> {
    if peer.pulls.is_empty() {
        return Ok(());
    }
    let received: BTreeSet<&RoomOperationId> = received.iter().collect();
    for admitted in &report.newly_admitted {
        if !received.contains(&admitted.operation_id)
            && !pending_before.contains(&admitted.operation_id)
        {
            continue;
        }
        if let Some(topic) = derive_room_scoped_gossip_topic(&admitted.scope)?
            && let Some(pull) = peer.pulls.get_mut(&topic)
        {
            pull.stored = pull.stored.saturating_add(1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod pull_progress_tests {
    use super::*;

    /// S6: an operation that waited in the pending buffer and is admitted by
    /// a push that did not carry it still counts as its pull's progress.
    #[test]
    fn newly_left_pending_counts_as_pull_progress() {
        let room_id = RoomId::from_bytes([0x31; 32]);
        let channel_id = RoomChannelId::from_bytes([0x32; 32]);
        let scope = authoring::channel_scope(room_id, channel_id);
        let topic = derive_room_scoped_gossip_topic(&scope).unwrap().unwrap();
        let operation_id = RoomOperationId::from_bytes([0x33; 32]);
        let mut peer = PeerKnowledge::default();
        peer.pulls.insert(
            topic,
            OutgoingPull {
                part: RoomScopedTopicPullPart::ALL,
                opening_round: None,
                windows: VecDeque::from([1]),
                complete: false,
                progressed: tokio::time::Instant::now(),
                drops: 0,
                stored: 0,
                then_lanes: false,
            },
        );
        let report = admission::ScopedAdmissionReport {
            newly_admitted: vec![admission::ScopedNewlyAdmitted {
                operation_id,
                scope,
                author_account_id: AccountId::from_bytes([0x34; 32]),
            }],
            ..Default::default()
        };
        note_pull_stored(&mut peer, &[], &BTreeSet::from([operation_id]), &report).unwrap();
        assert_eq!(peer.pulls[&topic].stored, 1);
    }
}

/// ADR 0055 plan slice S46g (O3): of `ops`, the publications this device
/// stores without their channel objects whose objects `objects` carries.
fn held_without_objects(
    store: &Store,
    ops: &[SignedRoomScopedOperation],
    objects: &[RoomScopedObjectPush],
) -> Result<Vec<SignedRoomScopedOperation>, ScopedSyncError> {
    if objects.is_empty() {
        return Ok(Vec::new());
    }
    let carried: BTreeSet<ChannelObjectCommitmentDigest> = objects
        .iter()
        .filter_map(|object| derive_channel_object_commitment_digest(&object.commitment).ok())
        .collect();
    let mut refills = Vec::new();
    for operation in ops {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE
            || index::content_place(store, operation.unsigned.operation_id)?.is_none()
        {
            continue;
        }
        let Ok(publication) = decode_scoped_channel_publication(operation) else {
            continue;
        };
        let Ok(digest) = derive_channel_object_commitment_digest(&publication.commitment) else {
            continue;
        };
        if carried.contains(&digest)
            && !store
                .room_scoped_object_exists(digest)
                .map_err(ScopedRoomError::from)?
        {
            refills.push(operation.clone());
        }
    }
    Ok(refills)
}

/// M4: of `received`, the operations one arrival brought, those this device
/// holds once `report`'s admission ran -- all but what it rejected -- and
/// those that admission itself newly stored or left pending: only these
/// changed what this device holds ([`RepairSession::arrived`]).
fn arrival_changes(
    received: &[RoomOperationId],
    report: &admission::ScopedAdmissionReport,
) -> (Vec<RoomOperationId>, Vec<RoomOperationId>) {
    let rejected: BTreeSet<RoomOperationId> = report
        .rejected
        .iter()
        .map(|rejection| rejection.operation_id)
        .collect();
    let changed: BTreeSet<RoomOperationId> = report
        .newly_admitted
        .iter()
        .map(|admitted| admitted.operation_id)
        .chain(report.newly_pending.iter().copied())
        .collect();
    let held = received
        .iter()
        .copied()
        .filter(|id| !rejected.contains(id))
        .collect();
    let stored = received
        .iter()
        .copied()
        .filter(|id| changed.contains(id))
        .collect();
    (held, stored)
}

/// ADR 0055 plan slice M11c: serves one `GossipPush` (see the module doc's
/// step 6). A push on a topic this session's peer may not
/// read is dropped silently. [`gossip::SessionGossip::triage`] keeps every
/// operation this device already knows away from admission; the rest are
/// admitted as an eager push from the peer -- step 4's chase and authority
/// relay included -- with their verdicts recorded, and the push's
/// duplicates go to the room's driver, which prunes the peer from the
/// topic's tree for them. What the admission newly admitted of the peer's own
/// is acknowledged to it (plan slice M07e1, [`send_ops_admitted`]). SR-A1: as
/// in [`handle_ops_push`], what the admission leaves missing goes to the
/// room's repairs; an operation admission left to its chain's range is
/// forgotten by the duplicate table, never recorded rejected.
#[allow(clippy::too_many_arguments)]
async fn handle_gossip_push(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    gossip: &gossip::SessionGossip,
    repair: &RepairSession,
    delivery: &delivery::SessionDelivery,
    topic: RoomScopeId,
    entries: Vec<RoomScopedGossipPushEntry>,
    objects: Vec<RoomScopedObjectPush>,
    chase_budget: &mut ChaseBudget,
    authority_relay: &mut AuthorityRelayState,
    peer: &mut PeerKnowledge,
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
        let ops: Vec<_> = fresh.into_iter().map(|entry| entry.operation).collect();
        #[cfg(feature = "scale-lab")]
        repair.lab_received(&ops);
        let arrival = admission::ScopedArrival::Pushed {
            from: peer_account_id,
            rounds,
        };
        // PB-A: the marks triage made are settled whatever becomes of this
        // session while its admission runs off the async workers.
        let marks = SettleGuard::new(gossip, in_flight.clone());
        let result = process_inbound_push_off_workers(
            app,
            room_id,
            ops,
            objects,
            arrival,
            chase_budget,
            |scope| gossip.peer_may_read_scope(scope),
            |operation| gossip.is_arriving(operation),
        )
        .await;
        marks.settle(result.as_ref().ok().map(|outcome| &outcome.report));
        let outcome = result?;
        send_ops_admitted(queue, delivery, &outcome.report)?;
        request_admitted_bundle_headers(app, room_id, queue, peer, &outcome.report)?;
        want_missing(app, gossip, repair, peer, &outcome)?;
        // As in `handle_ops_push`: the peer that pushed them is the one to
        // ask.
        request_authorities(
            app,
            room_id,
            queue,
            outcome.unknown_author_authorities,
            authority_relay,
        )?;
        let (held, stored) = arrival_changes(&in_flight, &outcome.report);
        repair.arrived(&held, &stored);
    }
    gossip.report_duplicates(topic, triage).await;
    Ok(())
}

/// SR-A1: hands what one admission of this session's peer's push left
/// missing (`outcome`) to the room's repairs: each writer-lane chain's
/// previous position a pending operation waits for as a range of the chain,
/// whatever this session's chase budget allows, one gossip is bringing only
/// once its grace passed; and every other reference the chase asks for, a
/// governance scope's before content, by id. This session's peer is asked
/// first for what the chase would have asked it. P-FORWARD-COMPAT: what the
/// peer sent that this build does not know is never asked for again.
fn want_missing(
    app: &Arc<HubApp>,
    gossip: &gossip::SessionGossip,
    repair: &RepairSession,
    peer: &PeerKnowledge,
    outcome: &InboundOpsPushOutcome,
) -> Result<(), ScopedSyncError> {
    // The chase's own, and every parked reference its bounds left out: a
    // parked operation never waits for the next digest round.
    let missing: BTreeSet<RoomOperationId> = outcome
        .missing
        .iter()
        .chain(&outcome.parked_references)
        .filter(|operation_id| peer.may_ask(operation_id))
        .copied()
        .collect();
    // SR-A1 (m3): every chain gap goes to repair, whether or not this
    // session's chase budget let it ask -- bar one whose missing position
    // waits in the pending buffer itself, whose own gap lies lower.
    let waiting: BTreeSet<RoomOperationId> = outcome
        .report
        .pending
        .iter()
        .map(|pending| pending.operation_id)
        .collect();
    let gaps: Vec<&admission::ScopedLaneGap> = outcome
        .report
        .lane_gaps
        .iter()
        .filter(|gap| !waiting.contains(&gap.operation_id) && peer.may_ask(&gap.operation_id))
        .collect();
    // RH: a chain held nothing of in a channel still backfilling waits for
    // its seed, neither asked from its start nor chased by id.
    let book = app.scoped_room_runtime.history_backfill();
    let mut repaired = Vec::with_capacity(gaps.len());
    for gap in &gaps {
        let held_cold = book.holds_cold(
            app,
            gap.scope.room_id,
            &gap.scope,
            gap.device_id,
            gap.device_generation,
        )?;
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::sync_trace_enabled() {
            super::sync_trace::state(
                Some(gap.scope.room_id),
                gap.scope.channel_id,
                "lane_repair_gate",
                &(
                    crate::swarm_hooks::sync_trace_hex(gap.operation_id.as_bytes()),
                    gap.seq,
                    held_cold,
                ),
            );
            if held_cold {
                book.trace_state(
                    app,
                    gap.scope.room_id,
                    gap.scope.channel_id,
                    "history_cold_snapshot",
                );
                if let (Some(channel), Some(author)) =
                    (gap.scope.channel_id, gap.scope.subject_account_id)
                    && let Ok(lane) = derive_room_scope_id(&gap.scope)
                {
                    let _ = book.target_chain(
                        gap.scope.room_id,
                        channel,
                        lane,
                        gap.device_id,
                        gap.device_generation,
                        author,
                        tokio::time::Instant::now(),
                    );
                }
            }
        }
        if !held_cold {
            repaired.push(*gap);
        }
    }
    repair.want_lanes(
        app.store(),
        &repaired,
        |gap| missing.contains(&gap.operation_id),
        |operation_id| gossip.is_arriving(operation_id),
    )?;
    if missing.is_empty() {
        return Ok(());
    }
    let ranged: BTreeSet<RoomOperationId> = gaps.iter().map(|gap| gap.operation_id).collect();
    let mut scopes: BTreeMap<RoomOperationId, RoomScopeIdBody> = BTreeMap::new();
    for pending in &outcome.report.pending {
        if let admission::ScopedAdmissionPendingReason::MissingReference {
            missing: references,
        } = &pending.reason
        {
            scopes.extend(
                references
                    .iter()
                    .map(|(scope, operation_id)| (*operation_id, *scope)),
            );
        }
    }
    repair.want_operations(
        missing
            .difference(&ranged)
            .map(|operation_id| (scopes.get(operation_id).copied(), *operation_id)),
    );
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

/// Plan slice M07e1 (ADR 0055 decision 57): acknowledges to this
/// session's peer what admitting one of its pushes newly admitted of the
/// peer's own operations in its writer lanes -- `report`'s commit has
/// returned, so never a pending, rejected or duplicate operation -- as
/// `OpsAdmitted` frames on the control class (module doc step 8). Nothing
/// when the peer is the local account itself.
///
/// A relayed commit returns before its operations are on disk (ADR 0055
/// plan slice PB-B), so the acknowledgement waits in the writer queue until
/// the relayed flusher's next flush holds them (SP-4, `super::writer`): a
/// crash before then loses the acknowledgement with them, and the peer never
/// shows delivered what this side lost.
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
/// (`rounds_without_progress`, reset on any progress) and the number of
/// chase rounds this session ran in its current anti-entropy interval
/// (`total_rounds`), both starting afresh with each interval, plus which
/// still-pending operations this session's peer pushed (`pushed_pending`),
/// the only ones whose missing references are charged to it. One instance
/// lives for a whole session, threaded through every `handle_ops_push` call
/// by [`run_scoped_sync_loop`].
#[derive(Default)]
pub(super) struct ChaseBudget {
    rounds_without_progress: u32,
    total_rounds: u32,
    /// SYNC-ROBUST: when the counts above started, on the tokio clock.
    interval_start: Option<tokio::time::Instant>,
    /// Operations this peer pushed that the room's pending buffer still
    /// holds; pruned to that buffer on every push, so never larger than it.
    pushed_pending: BTreeSet<RoomOperationId>,
    /// ADR 0055 plan slice S46g: the creates this session asked its peer for
    /// because a stored touch names them ([`missing_touch_targets`]), at
    /// most [`SCOPED_SYNC_MAX_TOUCH_TARGETS`].
    touch_targets: BTreeSet<RoomOperationId>,
}

impl ChaseBudget {
    /// Records one chase round's outcome and returns whether its chase may
    /// go out: `false` once either bound is past, until the next
    /// [`SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`] starts both counts afresh.
    /// SYNC-ROBUST: past a bound the chase backs off rather than ending the
    /// session -- a peer this far behind is loaded, not proven broken, and
    /// the interval's digests and pulls repair what the chase would have.
    /// `admitted_anything` is true iff [`admission::ScopedAdmissionReport::admitted`]
    /// was non-empty for that round -- the caller's own evidence of
    /// progress, never re-derived here.
    fn record_round(&mut self, admitted_anything: bool) -> bool {
        let now = tokio::time::Instant::now();
        let fresh = self.interval_start.is_none_or(|start| {
            now.saturating_duration_since(start) >= SCOPED_SYNC_ANTI_ENTROPY_INTERVAL
        });
        if fresh {
            self.interval_start = Some(now);
            self.rounds_without_progress = 0;
            self.total_rounds = 0;
        }
        self.total_rounds = self.total_rounds.saturating_add(1);
        self.rounds_without_progress = if admitted_anything {
            0
        } else {
            self.rounds_without_progress.saturating_add(1)
        };
        self.rounds_without_progress <= SCOPED_SYNC_MAX_UNKNOWN_REFERENCE_ROUNDS
            && self.total_rounds <= SCOPED_SYNC_MAX_TOTAL_CHASE_ROUNDS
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
#[derive(Debug)]
pub(super) struct PendingAuthorityRequest {
    pub(super) nonce: RoomScopedAuthorityRequestNonce,
    /// The answer's pages so far, held to the scoped authority contract.
    pub(super) assembly: RoomScopedAuthorityAssembly,
    /// The answer's room in the app's authority reception budget, from its
    /// first page on.
    pub(super) reservation: Option<super::authority_budget::AuthorityReservation>,
}

impl PendingAuthorityRequest {
    /// `pub(super)` (unlike most of this module's private helpers) so
    /// `sync_tests` can build one directly to drive
    /// [`handle_authority_response_page`]/[`handle_authority_unavailable`]
    /// without a real outstanding request.
    pub(super) fn new(nonce: RoomScopedAuthorityRequestNonce) -> Self {
        Self {
            nonce,
            assembly: RoomScopedAuthorityAssembly::new(),
            reservation: None,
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
    /// #6: the last account outside the room's members [`request_authorities`] asked for;
    /// its next call goes on after it, so those take turns.
    pub(super) turn_after: Option<AccountId>,
}

/// Plan slice P1: what one session learned of its peer -- the operations the
/// peer showed it holds, which trim this side's `WantOps` answers
/// ([`serve_want_ops`]), and which of the peer's heads rounds this side
/// prompted, which tells a nudge apart ([`Self::unprompted_heads`]). Lives
/// for the session, like [`ChaseBudget`].
#[derive(Default)]
struct PeerKnowledge {
    opening: Opening,
    /// ADR 0062 N1: this session's opening completed once already.
    opening_settled: bool,
    /// SW-18: until when this session serves its peer content, marked on
    /// each permit granted ([`serve_attachment_permit_request`]).
    serving: ServingWindow,
    /// P6-S1: the peer's attachment permit request budget.
    permit_requests: super::attachment_permit::PermitRequestBucket,
    /// RH: the history pages served to this session beyond its rate.
    history_budget: HistoryBudget,
    /// #51: the reaction states this session may still be answered.
    reaction_answers: super::reaction_sync::AnswerBudget,
    /// Polls: the vote pages this session may still be answered.
    poll_answers: super::poll_sync::AnswerBudget,
    /// Polls: the cursors of this session's poll catch-up.
    poll_continuations: BTreeMap<
        RoomScopeId,
        (
            tokio::time::Instant,
            hub_core::room_scoped_session::RoomScopedPollCursor,
        ),
    >,
    reaction_continuations: BTreeMap<
        RoomScopeId,
        (
            tokio::time::Instant,
            hub_core::room_scoped_session::RoomScopedReactionContinuation,
        ),
    >,
    history_session: Option<HistorySession>,
    bundle_headers: super::key_bundle::Headers,
    bundle_due: BTreeSet<(tokio::time::Instant, [u8; 32])>,
    bundle_retries: BTreeMap<[u8; 32], (tokio::time::Instant, u8)>,
    bundle_scan_after: Option<hub_core::ids::RoomChannelId>,
    bundle_refill_due: Option<tokio::time::Instant>,
    /// ROOM-D01 holders: the one whole-bundle fetch this session runs for a
    /// holder device (`super::key_bundle_holders`).
    holder_fetch: Option<super::key_bundle_holders::HolderFetch>,
    /// Bundles this peer did not serve a holder fetch of: not asked of it
    /// again in this session. At most one per line the scan walks.
    holder_skipped: BTreeSet<[u8; 32]>,
    /// Operations the peer named in its heads or announcements or sent in
    /// its pushes -- all of them admitted there, so their ancestors too --
    /// at most [`SCOPED_SYNC_PEER_HELD_CAPACITY`], the oldest leaving first.
    held: HashSet<RoomOperationId>,
    /// `held` by when each was first noted, oldest first.
    held_order: VecDeque<RoomOperationId>,
    /// P-FORWARD-COMPAT: operations the peer sent that this build does not
    /// know, at most [`SCOPED_SYNC_PEER_NOT_UNDERSTOOD_CAPACITY`], the oldest
    /// leaving first. This session asks the peer for none of them again.
    not_understood: HashSet<RoomOperationId>,
    /// `not_understood` by when each was first noted, oldest first.
    not_understood_order: VecDeque<RoomOperationId>,
    /// At most `SCOPED_SYNC_MAX_TRACKED_HEADS` scopes the peer sent heads for,
    /// with whether the latest round was unprompted and when it began. Untracked scopes
    /// at capacity are nudges unless answering a recent digest; earlier rounds stay tracked.
    heads_rounds: BTreeMap<RoomScopeId, (bool, tokio::time::Instant)>,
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
    /// Per scope, the walk of its history this side's `WantOps` answers go
    /// on with ([`WantWalk`]), until it sent the peer all it found.
    want_walks: BTreeMap<RoomScopeId, WantWalk>,
    /// ADR 0055 plan slice S37d: per scope, the heads this side asked the
    /// peer for and does not hold yet, and when it last asked.
    wanted: BTreeMap<RoomScopeId, (tokio::time::Instant, BTreeSet<RoomOperationId>)>,
    /// ADR 0055 plan slice S37d: heads pages not asked for yet, by scope and
    /// page, while what their scope rests on still arrives
    /// ([`Self::pull_blocked`], [`release_parked_heads`]); at most
    /// [`SCOPED_SYNC_MAX_PARKED_HEADS`].
    parked: BTreeMap<(RoomScopeId, u16), (RoomScopeIdBody, Vec<RoomOperationId>)>,
    /// ADR 0055 plan slice S46g: per lane chain, the greatest position the
    /// peer showed it holds, in its heads or pushes.
    positions: ChainPositions,
    /// ADR 0055 plan slice S46g: per lane chain, the greatest position this
    /// side sent the peer in `WantOps` answers, which tells a chase.
    sent_positions: ChainPositions,
    /// ADR 0055 plan slice S46g: per topic, how many of its heads this side
    /// lacked since it last sent the peer the topic's digest; at most
    /// [`SCOPED_SYNC_MAX_WANTED_PULLS`] topics.
    unknown_heads: BTreeMap<RoomScopeId, usize>,
    /// ADR 0055 plan slice S46g: the topic pulls this side asked its peer
    /// for, at most [`SCOPED_SYNC_MAX_PULLS`].
    pulls: BTreeMap<RoomScopeId, OutgoingPull>,
    /// ADR 0055 plan slice S46g: the topics waiting to be pulled, with the
    /// part and since when; at most [`SCOPED_SYNC_MAX_WANTED_PULLS`].
    wanted_pulls: BTreeMap<RoomScopeId, (RoomScopedTopicPullPart, tokio::time::Instant)>,
    /// ADR 0055 plan slice S46g: per topic, the last publication -- its
    /// creation time and id -- its current pass of objects-only pulls
    /// named; the next pull names those past it.
    objects_named: BTreeMap<RoomScopeId, (u64, RoomOperationId)>,
    /// ADR 0055 plan slice S46g: the topics whose pass of objects-only pulls
    /// named every publication, until the next anti-entropy tick
    /// ([`Self::retry_objects`]).
    objects_exhausted: BTreeSet<RoomScopeId>,
    /// ADR 0055 plan slice S46g: the topic pulls this side serves its peer,
    /// at most [`SCOPED_SYNC_MAX_PULLS`].
    served: BTreeMap<RoomScopeId, ServedPull>,
}

/// ADR 0055 plan slice S46g: one topic pull this side asked its peer for
/// (see the module doc's "Topic pulls").
struct OutgoingPull {
    part: RoomScopedTopicPullPart,
    /// Exactly the peer catalog round this pull may cover on completion.
    opening_round: Option<RoomScopedAuthorityRequestNonce>,
    /// The size of each window asked for and not ended yet, oldest first.
    windows: VecDeque<u16>,
    /// An end said nothing of the pull remains; once the windows still in
    /// flight end, the pull is done.
    complete: bool,
    /// When it last asked for a window or saw one end.
    progressed: tokio::time::Instant,
    /// How many operations the room's pending buffer had dropped as it
    /// started ([`registry::ScopedRoomRuntime::pending_drops`]).
    drops: u64,
    /// H1: how many operations of its topic this session's peer brought and
    /// this device newly stored since a window last ended: what a window's
    /// progress is judged by, never the `sent` its end declares.
    stored: usize,
    /// Webxdc S6r2: an `ALL` pull of an opened app room, served as its
    /// authority part alone, whose lanes are pulled once it ends.
    then_lanes: bool,
}

/// ADR 0055 plan slice S46g: one lane or governance chain a served pull goes
/// on along -- its scope's id, the author's device and its generation.
type PullChain = (RoomScopeId, DeviceId, u32);

/// ADR 0055 plan slice S46g: where a served pull goes on after on one chain
/// -- the position sent last, or the requester's tip there; `None` for the
/// operation while nothing at that position is known sent or held.
type PullCursor = (u64, Option<RoomOperationId>);

/// ADR 0055 plan slice S46g: one topic pull this side serves its peer.
struct ServedPull {
    part: RoomScopedTopicPullPart,
    /// When its first tips page came.
    started: tokio::time::Instant,
    /// The requester's tips, as its pages arrive.
    tips: Vec<RoomScopedTopicPullTip>,
    /// The tips page the pull takes next.
    next_page: u16,
    /// Whether its last tips page came: its windows are served.
    ready: bool,
    objects_from: Option<u64>,
    objects_until: Option<u64>,
    /// Per chain, where the pull goes on after, which each part's order
    /// starts from.
    cursors: BTreeMap<PullChain, PullCursor>,
    /// The authority part's operations still to send, in order, once it
    /// started ([`authority_order`]); empty once sent whole.
    authority: Option<VecDeque<(RoomScopeId, RoomOperationId)>>,
    /// The lanes part's merge, once it started.
    lanes: Option<LaneMerge>,
}

/// ADR 0055 plan slice S46g (the review's M5): per lane chain, the greatest
/// of some positions, for at most [`SCOPED_SYNC_MAX_TRACKED_CHAINS`]
/// chains, the least recently used leaving first. `pub(super)` for
/// `pull_tests`.
#[derive(Default)]
pub(super) struct ChainPositions {
    /// Per chain, its position and when it was last used.
    positions: HashMap<[u8; LANE_CHAIN_KEY_BYTES], ((u64, RoomOperationId), u64)>,
    /// The chains by when each was last used, the least recent first.
    used: BTreeMap<u64, [u8; LANE_CHAIN_KEY_BYTES]>,
    clock: u64,
}

impl ChainPositions {
    /// Raises `chain`'s position to `seq`.
    #[cfg(test)]
    pub(super) fn raise(&mut self, chain: [u8; LANE_CHAIN_KEY_BYTES], seq: u64) {
        self.raise_cursor(chain, (seq, RoomOperationId::from_bytes([0; 32])));
    }

    fn raise_cursor(&mut self, chain: [u8; LANE_CHAIN_KEY_BYTES], cursor: (u64, RoomOperationId)) {
        let position = self
            .get_cursor(&chain)
            .map_or(cursor, |position| position.max(cursor));
        self.put(chain, position);
    }

    /// `chain`'s position; `None` for a chain not tracked.
    #[cfg(test)]
    pub(super) fn get(&mut self, chain: &[u8; LANE_CHAIN_KEY_BYTES]) -> Option<u64> {
        self.get_cursor(chain).map(|cursor| cursor.0)
    }

    fn get_cursor(&mut self, chain: &[u8; LANE_CHAIN_KEY_BYTES]) -> Option<(u64, RoomOperationId)> {
        let (position, used) = self.positions.get_mut(chain)?;
        self.used.remove(used);
        self.clock += 1;
        *used = self.clock;
        self.used.insert(self.clock, *chain);
        Some(*position)
    }

    fn clear(&mut self) {
        self.positions.clear();
        self.used.clear();
    }

    fn put(&mut self, chain: [u8; LANE_CHAIN_KEY_BYTES], position: (u64, RoomOperationId)) {
        self.clock += 1;
        if let Some((_, used)) = self.positions.insert(chain, (position, self.clock)) {
            self.used.remove(&used);
        }
        self.used.insert(self.clock, chain);
        while self.positions.len() > SCOPED_SYNC_MAX_TRACKED_CHAINS
            && let Some((_, oldest)) = self.used.pop_first()
        {
            self.positions.remove(&oldest);
        }
    }
}

impl PeerKnowledge {
    /// P-FORWARD-COMPAT: notes that the peer sent `operations`, which this
    /// build does not know.
    fn note_not_understood(&mut self, operations: &[RoomOperationId]) {
        for operation in operations {
            if self.not_understood.insert(*operation) {
                self.not_understood_order.push_back(*operation);
            }
        }
        while self.not_understood.len() > SCOPED_SYNC_PEER_NOT_UNDERSTOOD_CAPACITY
            && let Some(oldest) = self.not_understood_order.pop_front()
        {
            self.not_understood.remove(&oldest);
        }
    }

    /// P-FORWARD-COMPAT: whether this session may ask its peer for
    /// `operation`: not one the peer sent that this build does not know.
    fn may_ask(&self, operation: &RoomOperationId) -> bool {
        !self.not_understood.contains(operation)
    }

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

    /// R6-I-04: drops the walk of each of `scopes` that is
    /// [`WantWalk::spent`], once the writer took an answer whole: a page it
    /// refused is never known, so its walk stays to send it again.
    fn retire_want_walks(&mut self, scopes: &[RoomScopeId]) {
        for scope in scopes {
            if self
                .want_walks
                .get(scope)
                .is_some_and(|walk| walk.spent(|operation| self.knows(operation)))
            {
                self.want_walks.remove(scope);
            }
        }
    }

    /// ADR 0055 plan slice S37d: notes `heads`, page `page` of the peer's
    /// heads round of `scope_id`: the first page starts the round afresh.
    /// At most [`SCOPED_SYNC_MAX_TRACKED_HEADS`] heads a scope, and as many
    /// scopes, are kept.
    fn note_scope_heads(
        &mut self,
        scope_id: RoomScopeId,
        kind: RoomScopeKind,
        page: u16,
        heads: &[RoomOperationId],
    ) {
        // Writer lanes use chain positions, not governance heads closures. Do not
        // let a large channel's lanes fill the slots needed by later governance scopes.
        if kind == RoomScopeKind::WRITER_LANE {
            return;
        }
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
    /// no walk each. Governance scopes alone: a writer lane is answered per
    /// chain (ADR 0055 plan slice S46g).
    fn heads_closure(
        &mut self,
        store: &Store,
        scope_id: RoomScopeId,
    ) -> Result<Arc<BTreeSet<RoomOperationId>>, ScopedSyncError> {
        let heads = self.scope_heads.get(&scope_id).cloned().unwrap_or_default();
        if let Some(cached) = self.held_closures.get(&scope_id) {
            let fresh = cached.built_at.elapsed() < SCOPED_SYNC_ANTI_ENTROPY_INTERVAL;
            if fresh || (cached.heads == heads && !any_held(store, scope_id, &cached.provisional)?)
            {
                return Ok(Arc::clone(&cached.held));
            }
        }
        let held = scope_ancestors(store, scope_id, heads.iter().copied().collect())?;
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
        self.sent_positions.clear();
    }

    /// ADR 0055 plan slice S46g: notes that the peer holds `operation`, of
    /// the scope `scope_id`: for a writer-lane operation, its chain's
    /// position at least.
    fn note_operation_position(
        &mut self,
        scope_id: RoomScopeId,
        operation: &SignedRoomScopedOperation,
    ) {
        let body = &operation.unsigned.id_body;
        if body.scope.kind != RoomScopeKind::WRITER_LANE {
            return;
        }
        let chain = lane_chain_key(
            scope_id,
            body.author_device_id,
            body.author_device_generation,
        );
        self.positions
            .raise_cursor(chain, (body.author_seq, operation.unsigned.operation_id));
    }

    /// ADR 0055 plan slice S46g: notes that this side sent the peer the
    /// position `seq` of the lane chain `chain` in a `WantOps` answer.
    fn note_sent_position(
        &mut self,
        chain: [u8; LANE_CHAIN_KEY_BYTES],
        seq: u64,
        operation_id: RoomOperationId,
    ) {
        self.sent_positions.raise_cursor(chain, (seq, operation_id));
    }

    /// ADR 0055 plan slice S46g: the greatest position on the lane chain
    /// `chain` the peer showed it holds, where the answer to a chase of the
    /// chain goes on from; `None` for a chain this session tracks nothing
    /// of.
    fn shown_position(
        &mut self,
        chain: &[u8; LANE_CHAIN_KEY_BYTES],
    ) -> Option<(u64, RoomOperationId)> {
        self.positions.get_cursor(chain)
    }

    /// ADR 0055 plan slice S46g: counts `unknown` more heads of `topic` this
    /// side lacks, and whether they now number more than a pull is worth. A
    /// topic past the first [`SCOPED_SYNC_MAX_WANTED_PULLS`] counted is not
    /// counted, so a peer naming topics without end grows nothing.
    fn lacks_heads(&mut self, topic: RoomScopeId, unknown: usize) -> bool {
        if !self.unknown_heads.contains_key(&topic)
            && self.unknown_heads.len() >= SCOPED_SYNC_MAX_WANTED_PULLS
        {
            return false;
        }
        let lacked = self.unknown_heads.entry(topic).or_insert(0);
        *lacked = lacked.saturating_add(unknown);
        *lacked > SCOPED_SYNC_PULL_UNKNOWN_HEADS
    }

    /// ADR 0055 plan slice S46g (the review's M6): starts anew, from its
    /// first publication without its object, every topic whose pass of
    /// objects-only pulls named every one: the peer may have come to hold
    /// what it lacked, or to judge this device's history wider. Run on each
    /// anti-entropy tick.
    fn retry_objects(&mut self) {
        for topic in std::mem::take(&mut self.objects_exhausted) {
            self.objects_named.remove(&topic);
        }
    }

    /// ADR 0055 plan slice S46g: asks for `part` of `topic` to be pulled,
    /// unless a pull of it runs or waits already, or too many wait
    /// ([`advance_pulls`] starts it).
    fn want_pull(&mut self, topic: RoomScopeId, part: RoomScopedTopicPullPart) {
        if self.pulls.contains_key(&topic)
            || self.wanted_pulls.contains_key(&topic)
            || self.wanted_pulls.len() >= SCOPED_SYNC_MAX_WANTED_PULLS
        {
            return;
        }
        self.wanted_pulls
            .insert(topic, (part, tokio::time::Instant::now()));
    }

    /// ADR 0055 plan slice S46g: whether a pull of `topic`'s operations --
    /// not of objects alone -- runs or waits to run.
    fn pulling(&self, topic: &RoomScopeId) -> bool {
        let operations = |part: RoomScopedTopicPullPart| part != RoomScopedTopicPullPart::OBJECTS;
        self.pulls
            .get(topic)
            .is_some_and(|pull| operations(pull.part))
            || self
                .wanted_pulls
                .get(topic)
                .is_some_and(|(part, _)| operations(*part))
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
    /// scope, so each is read once however many pages wait on it. SR-A1:
    /// `elsewhere` names the topics other sessions of the room pull, whose
    /// pulls bring them here as this session's own would.
    fn pull_blocked(
        &mut self,
        store: &Store,
        scope: &RoomScopeIdBody,
        checked: &mut BTreeMap<RoomScopeId, bool>,
        elsewhere: &BTreeSet<RoomScopeId>,
    ) -> Result<bool, ScopedSyncError> {
        let space = authoring::space_scope(scope.room_id);
        // ADR 0055 plan slice S46g: a pull brings the operations of its
        // topic, and a channel's rest on the Space's while that is pulled.
        if let Some(topic) = derive_room_scoped_gossip_topic(scope)? {
            let pulled = |topic: &RoomScopeId| self.pulling(topic) || elsewhere.contains(topic);
            let space_pulled = scope.kind != RoomScopeKind::SPACE_GOVERNANCE
                && pulled(&derive_room_scope_id(&space)?);
            if space_pulled || pulled(&topic) {
                return Ok(true);
            }
        }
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

    /// Notes that this side sent the peer a heads digest of `topic` now,
    /// which starts counting the topic's heads it lacks afresh (ADR 0055
    /// plan slice S46g).
    fn digest_sent(&mut self, topic: RoomScopeId) {
        self.digests_sent.insert(topic, tokio::time::Instant::now());
        self.unknown_heads.remove(&topic);
    }

    /// Whether the peer's heads of `scope_id`, a scope of `topic`, at `page`
    /// are unprompted -- taken for a nudge (see [`gossip`]'s "Pulled
    /// operations"): not the peer's first heads of the scope in this
    /// session, as its opening round or a newly visible scope sends, and not
    /// the answer to a digest of the topic this side sent within
    /// [`SCOPED_SYNC_DIGEST_ANSWER_WINDOW`] -- the scope's first round since
    /// that digest went out. Tracked scopes answer a digest once: since the opening
    /// round sends every topic's digest (ADR 0055 plan slice S46g), their later nudges
    /// remain nudges. A later page belongs to its round's first. At capacity, an
    /// untracked scope is prompted throughout the digest answer window; otherwise it
    /// is a nudge. Overflow scopes are never inserted or used to evict tracked scopes.
    fn unprompted_heads(
        &mut self,
        scope_id: RoomScopeId,
        topic: Option<RoomScopeId>,
        page: u16,
    ) -> bool {
        let previous = self.heads_rounds.get(&scope_id).copied();
        if page > 0
            && let Some((unprompted, _)) = previous
        {
            return unprompted;
        }
        let now = tokio::time::Instant::now();
        let answers_digest = topic
            .and_then(|topic| self.digests_sent.get(&topic))
            .is_some_and(|sent| {
                now.saturating_duration_since(*sent) < SCOPED_SYNC_DIGEST_ANSWER_WINDOW
                    && previous.is_none_or(|(_, began)| began < *sent)
            });
        if previous.is_none() && self.heads_rounds.len() >= SCOPED_SYNC_MAX_TRACKED_HEADS {
            return !answers_digest;
        }
        let unprompted = previous.is_some() && !answers_digest;
        self.heads_rounds.insert(scope_id, (unprompted, now));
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
    /// Every reference a pending operation waits for that this session's
    /// peer may bring -- the chase's and those its bounds left out -- which
    /// the room's repairs ask for at once ([`want_missing`]).
    pub(super) parked_references: BTreeSet<RoomOperationId>,
    pub(super) unknown_author_authorities: BTreeSet<AccountId>,
    pub(super) report: admission::ScopedAdmissionReport,
}

/// Admits one inbound `OpsPush` batch and reports the outcome
/// [`handle_ops_push`] acts on: [`process_inbound_push`] for a batch pulled
/// from this session's peer, `peer_reads` saying which scopes that peer may
/// read and `arriving` which operations gossip is bringing. `pub(super)` so
/// `sync_tests` can drive the round bounds directly without a full network
/// round trip per round. PB-A: test-only, admitting on the calling thread; a
/// session admits off the async workers ([`process_inbound_push_off_workers`]).
#[cfg(test)]
// The test adapter preserves the production peer, chase budget and two independent read predicates.
#[allow(clippy::too_many_arguments)]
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
/// PB-A: test-only, as [`process_inbound_ops_push`] is.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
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
    let (carried_targets, store_objects) = prepare_inbound(&ops, objects, chase_budget);
    // ADR 0055 plan slice S26: this batch's own origin is exactly this
    // session's own authenticated peer -- who pushed it -- which `arrival`
    // names, never the origin-less arrival of the plain `admit_batch`. See
    // `super::registry::ScopedLiveAdmission::origin`'s own doc for what the
    // gossip driver does with it.
    let report = app
        .scoped_rooms()
        .admit_batch_with_arrival(room_id, ops, store_objects, arrival)
        .map_err(ScopedSyncError::App)?;
    let admission = InboundAdmission::of_report(report);
    inbound_outcome(
        app,
        admission,
        &carried_targets,
        chase_budget,
        &peer_reads,
        &arriving,
    )
}

/// PB-A (Phase B item 1): what the test-only `process_inbound_push` does, as
/// a session runs it -- the admission off the async workers
/// ([`admit_inbound`]), and only the outcome here, from what the admission
/// reports.
#[allow(clippy::too_many_arguments)]
async fn process_inbound_push_off_workers(
    app: &Arc<HubApp>,
    room_id: RoomId,
    ops: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedObjectPush>,
    arrival: admission::ScopedArrival,
    chase_budget: &mut ChaseBudget,
    peer_reads: impl Fn(&RoomScopeIdBody) -> bool,
    arriving: impl Fn(&RoomOperationId) -> bool,
) -> Result<InboundOpsPushOutcome, ScopedSyncError> {
    let (carried_targets, store_objects) = prepare_inbound(&ops, objects, chase_budget);
    let admission = admit_inbound(app, room_id, ops, store_objects, arrival).await?;
    #[cfg(feature = "swarm-hooks")]
    if crate::swarm_hooks::sync_trace_enabled() {
        let hex = crate::swarm_hooks::sync_trace_hex;
        let pending: Vec<_> = admission
            .still_pending
            .iter()
            .take(256)
            .map(|id| hex(id.as_bytes()))
            .collect();
        let foreign: Vec<_> = admission
            .foreign
            .iter()
            .take(256)
            .map(|id| hex(id.as_bytes()))
            .collect();
        let awaited: Vec<_> = admission
            .awaited_authors
            .iter()
            .take(256)
            .map(|id| hex(id.as_bytes()))
            .collect();
        super::sync_trace::state(
            Some(room_id),
            None,
            "admission_shared_pending",
            &(pending, foreign, awaited, admission.still_pending.len()),
        );
    }
    let outcome = inbound_outcome(
        app,
        admission,
        &carried_targets,
        chase_budget,
        &peer_reads,
        &arriving,
    )?;
    #[cfg(feature = "swarm-hooks")]
    if crate::swarm_hooks::sync_trace_enabled() {
        let hex = crate::swarm_hooks::sync_trace_hex;
        let admitted: Vec<_> = outcome
            .report
            .admitted
            .iter()
            .take(256)
            .map(|id| hex(id.as_bytes()))
            .collect();
        let pending: Vec<_> = outcome
            .report
            .pending
            .iter()
            .take(256)
            .map(|pending| {
                let missing: Vec<_> = match &pending.reason {
                    admission::ScopedAdmissionPendingReason::MissingReference { missing } => {
                        missing
                            .iter()
                            .take(256)
                            .map(|(_, id)| hex(id.as_bytes()))
                            .collect()
                    }
                    _ => Vec::new(),
                };
                (
                    hex(pending.operation_id.as_bytes()),
                    &pending.reason,
                    missing,
                )
            })
            .collect();
        let missing: Vec<_> = outcome
            .missing
            .iter()
            .take(256)
            .map(|id| hex(id.as_bytes()))
            .collect();
        super::sync_trace::state(
            Some(room_id),
            None,
            "admission_outcome",
            &(
                admitted,
                pending,
                missing,
                &outcome.report.lane_gaps,
                outcome.report.pending.len(),
            ),
        );
    }
    Ok(outcome)
}

/// Notes `ops`, one batch this session's peer sent, as pushed by it for the
/// chase ([`ChaseBudget`]), and returns what each writer-lane one touches
/// with `objects` as admission takes them. PERF1: the creates the batch's
/// touches name are read off its operations before admission takes them, so
/// the chase reads no content row for what the batch carried.
fn prepare_inbound(
    ops: &[SignedRoomScopedOperation],
    objects: Vec<RoomScopedObjectPush>,
    chase_budget: &mut ChaseBudget,
) -> (
    BTreeMap<RoomOperationId, Option<RoomOperationId>>,
    Vec<RoomScopedAdmissionObject>,
) {
    chase_budget
        .pushed_pending
        .extend(ops.iter().map(|operation| operation.unsigned.operation_id));
    let carried_targets = ops
        .iter()
        .filter(|operation| operation.unsigned.id_body.scope.kind == RoomScopeKind::WRITER_LANE)
        .map(|operation| {
            (
                operation.unsigned.operation_id,
                index::touch_target(operation),
            )
        })
        .collect();
    let store_objects = objects
        .into_iter()
        .map(|object| RoomScopedAdmissionObject {
            commitment: object.commitment,
            ciphertext: object.ciphertext.into_inner(),
        })
        .collect();
    (carried_targets, store_objects)
}

/// PB-A: what one inbound batch's admission reports to the session that
/// sent it.
struct InboundAdmission {
    report: admission::ScopedAdmissionReport,
    /// Every operation the room's pending buffer holds once the admission
    /// ran, which a queued group's report does not all name: it names what
    /// it touched.
    still_pending: BTreeSet<RoomOperationId>,
    /// What each operation the admission newly admitted touches, where the
    /// admission read it; the rest is read off the content index.
    touch_targets: BTreeMap<RoomOperationId, Option<RoomOperationId>>,
    /// PB-A (review m1, m2): the operations of the report that arrived over
    /// another session, co-grouped: that session's to chase, and no progress
    /// of this one's.
    foreign: BTreeSet<RoomOperationId>,
    /// PB-A: every author whose authority what the buffer holds waits on,
    /// whatever the report names (`admission::GroupAdmission::awaited_authors`).
    awaited_authors: BTreeSet<AccountId>,
}

impl InboundAdmission {
    /// A direct admission's: its report names every operation the buffer
    /// holds, all of them this session's to chase.
    #[cfg(test)]
    fn of_report(report: admission::ScopedAdmissionReport) -> Self {
        let still_pending = report
            .pending
            .iter()
            .map(|pending| pending.operation_id)
            .collect();
        Self {
            report,
            still_pending,
            touch_targets: BTreeMap::new(),
            foreign: BTreeSet::new(),
            awaited_authors: BTreeSet::new(),
        }
    }
}

/// PB-A (Phase B item 1): admits one batch this session's peer sent in its
/// room's admission queue (`admission::admit_queued`), off the async workers
/// on tokio's blocking pool, together with what the room's other sessions
/// handed it meanwhile, so neither the room's lock nor the store's commit
/// ever holds a worker thread. The session awaits the outcome, so its own
/// batches keep their order. An admission that panicked ends the session as
/// a panicked task would.
async fn admit_inbound(
    app: &Arc<HubApp>,
    room_id: RoomId,
    ops: Vec<SignedRoomScopedOperation>,
    objects: Vec<RoomScopedAdmissionObject>,
    arrival: admission::ScopedArrival,
) -> Result<InboundAdmission, ScopedSyncError> {
    let own = arrival.origin();
    let submission = admission::AdmissionSubmission {
        operations: ops,
        objects,
        arrival,
    };
    let group = admission::admit_queued(app, room_id, submission)
        .await
        .map_err(|error| match error {
            admission::QueuedAdmissionError::Admission(error) => ScopedSyncError::App(error),
            admission::QueuedAdmissionError::WorkerGone => ScopedSyncError::TaskPanicked,
        })?;
    let foreign = group
        .origins
        .iter()
        .filter(|(_, origin)| Some(**origin) != own)
        .map(|(operation_id, _)| *operation_id)
        .collect();
    Ok(InboundAdmission {
        report: group.report.clone(),
        still_pending: group.pending_ids.clone(),
        touch_targets: group.touch_targets.clone(),
        foreign,
        awaited_authors: group.awaited_authors.clone(),
    })
}

/// PB-A: the in-flight marks one gossip push made in its room's duplicate
/// table ([`gossip::SessionGossip::triage`]), settled with its admission's
/// report once that came -- or forgotten, should the session be dropped
/// while its admission runs off the async workers, so no mark outlives the
/// session that made it.
struct SettleGuard<'a> {
    gossip: &'a gossip::SessionGossip,
    in_flight: Vec<RoomOperationId>,
    settled: bool,
}

impl<'a> SettleGuard<'a> {
    fn new(gossip: &'a gossip::SessionGossip, in_flight: Vec<RoomOperationId>) -> Self {
        Self {
            gossip,
            in_flight,
            settled: false,
        }
    }

    /// Settles the marks with `report`, `None` when the admission failed.
    fn settle(mut self, report: Option<&admission::ScopedAdmissionReport>) {
        self.settled = true;
        self.gossip.settle(&self.in_flight, report);
    }
}

impl Drop for SettleGuard<'_> {
    fn drop(&mut self) {
        if !self.settled {
            self.gossip.settle(&self.in_flight, None);
        }
    }
}

/// The outcome one inbound batch's `admission` leaves this session to act
/// on (see the test-only `process_inbound_push`): the references to chase,
/// charged as that function's doc says, and the authors whose authority to
/// ask for.
/// PB-A: a queued group's report names only the pending operations it
/// touched; whether the buffer holds a reference is read off
/// `still_pending`, which names them all.
fn inbound_outcome(
    app: &Arc<HubApp>,
    admission: InboundAdmission,
    carried_targets: &BTreeMap<RoomOperationId, Option<RoomOperationId>>,
    chase_budget: &mut ChaseBudget,
    peer_reads: &impl Fn(&RoomScopeIdBody) -> bool,
    arriving: &impl Fn(&RoomOperationId) -> bool,
) -> Result<InboundOpsPushOutcome, ScopedSyncError> {
    let InboundAdmission {
        mut report,
        still_pending,
        mut touch_targets,
        foreign,
        awaited_authors,
    } = admission;
    let local_account_id = app
        .scoped_rooms()
        .local_account_id()
        .map_err(ScopedSyncError::App)?;
    chase_budget
        .pushed_pending
        .retain(|operation_id| still_pending.contains(operation_id));
    // PB-A: a chain gap whose missing position waits in the pending buffer
    // itself is no gap to repair -- its own gap lies lower -- whether or not
    // the admission's report names it.
    report
        .lane_gaps
        .retain(|gap| !still_pending.contains(&gap.operation_id));
    touch_targets.extend(
        carried_targets
            .iter()
            .map(|(operation_id, target)| (*operation_id, *target)),
    );

    let mut missing_ids: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut earlier_missing_ids: BTreeSet<RoomOperationId> = BTreeSet::new();
    // PB-A: every author whose authority what the buffer holds waits on,
    // whatever the report names, as a report of the whole buffer named them
    // before: this session's peer is asked too, so the session that brought
    // such an operation, which may have ended since, never asks alone.
    let mut unknown_author_authorities: BTreeSet<AccountId> = awaited_authors;
    for pending in &report.pending {
        // PB-A (review m1): what arrived over another session of the group
        // is that session's to chase.
        if foreign.contains(&pending.operation_id)
            && !chase_budget.pushed_pending.contains(&pending.operation_id)
        {
            continue;
        }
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
        }
    }
    // SYNC-ROBUST: past its bounds the chase backs off for the rest of the
    // interval instead of ending the session (see `ChaseBudget`). PB-A
    // (review m2): only what did not arrive over another session of the
    // group is progress here.
    let progressed = report
        .admitted
        .iter()
        .any(|operation_id| !foreign.contains(operation_id));
    let parked_references: BTreeSet<RoomOperationId> =
        missing_ids.union(&earlier_missing_ids).copied().collect();
    if !missing_ids.is_empty() && !chase_budget.record_round(progressed) {
        missing_ids.clear();
        earlier_missing_ids.clear();
    }
    let targets = missing_touch_targets(
        app.store(),
        &report,
        &touch_targets,
        chase_budget,
        &still_pending,
        peer_reads,
        arriving,
    )?;
    // This peer's own references first, then the others while the
    // selector has room, then the creates newly stored touches name; a
    // `WantOps` selector must be ascending, so the chosen set is sorted
    // only once chosen.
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
    let room_left = ROOM_SCOPED_SESSION_WANT_OPERATIONS - wanted.len();
    wanted.extend(
        targets
            .into_iter()
            .filter(|target| !missing_ids.contains(target))
            .take(room_left),
    );

    Ok(InboundOpsPushOutcome {
        missing: wanted.into_iter().collect(),
        parked_references,
        unknown_author_authorities,
        report,
    })
}

/// ADR 0055 plan slice S46g (the S46d review's minor 5): the creates the
/// edits, reactions and tombstones `report` newly stored name and this
/// device does not store. A touch never waits for the create it names
/// (design section 4.1), so nothing else asks for one: each is asked for
/// once a session, at most [`SCOPED_SYNC_MAX_TOUCH_TARGETS`] of them, and
/// only for a touch on a lane the peer may read (`peer_reads`). One still
/// pending here, or that gossip is bringing (`arriving`), is not asked for.
/// `carried_targets` names what each writer-lane operation the batch
/// carried touches (PERF1); one the pending buffer released is read off its
/// content row.
fn missing_touch_targets(
    store: &Store,
    report: &admission::ScopedAdmissionReport,
    carried_targets: &BTreeMap<RoomOperationId, Option<RoomOperationId>>,
    chase_budget: &mut ChaseBudget,
    still_pending: &BTreeSet<RoomOperationId>,
    peer_reads: &impl Fn(&RoomScopeIdBody) -> bool,
    arriving: &impl Fn(&RoomOperationId) -> bool,
) -> Result<BTreeSet<RoomOperationId>, ScopedSyncError> {
    let mut targets = BTreeSet::new();
    for admitted in &report.newly_admitted {
        if chase_budget.touch_targets.len() >= SCOPED_SYNC_MAX_TOUCH_TARGETS {
            break;
        }
        if admitted.scope.kind != RoomScopeKind::WRITER_LANE || !peer_reads(&admitted.scope) {
            continue;
        }
        let target = match carried_targets.get(&admitted.operation_id) {
            Some(target) => *target,
            None => {
                index::content_place(store, admitted.operation_id)?.and_then(|place| place.target)
            }
        };
        let Some(target) = target else {
            continue;
        };
        if chase_budget.touch_targets.contains(&target)
            || still_pending.contains(&target)
            || arriving(&target)
            || index::content_place(store, target)?.is_some()
        {
            continue;
        }
        chase_budget.touch_targets.insert(target);
        targets.insert(target);
    }
    Ok(targets)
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

/// [`ops_push_frames_for`]'s frames for a peer sent every operation's
/// object, each within the frame's own bounds. `pub(super)` for the removal
/// notice (`super::join`), which writes them itself.
pub(super) fn ops_push_frames(
    store: &Store,
    ops: Vec<SignedRoomScopedOperation>,
) -> Result<Vec<RoomScopedFrame>, ScopedSyncError> {
    ops_push_frames_for(store, ops, |_| Ok(true))
}

/// Packs `ops`, a `WantOps` response ([`serve_want_ops`]) or a pull's
/// window ([`serve_pull_window`]), into as few
/// [`RoomScopedFrameKind::OpsPush`] frames as possible while respecting
/// every per-kind bound
/// (`ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS`,
/// `ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH`), starting a fresh frame whenever
/// the next operation (and its own object) would overflow either of them.
/// An operation's channel object goes with it only when `sends_object` says
/// the peer reads it (ADR 0055 plan slice S46g, O3).
fn ops_push_frames_for(
    store: &Store,
    ops: Vec<SignedRoomScopedOperation>,
    mut sends_object: impl FnMut(&SignedRoomScopedOperation) -> Result<bool, ScopedSyncError>,
) -> Result<Vec<RoomScopedFrame>, ScopedSyncError> {
    let mut frames = Vec::new();
    let mut current_ops: Vec<SignedRoomScopedOperation> = Vec::new();
    let mut current_objects: Vec<RoomScopedObjectPush> = Vec::new();

    for operation in ops {
        let object = if operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
            && sends_object(&operation)?
        {
            resolve_object_for_operation(store, &operation)?
        } else {
            None
        };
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
            ext: OpsPushExt::default(),
        },
    })
}

/// P-RANGED-HISTORY D3: names `not_held`, the asked chains this side holds
/// only from a floor, in the last of `frames`, the answer to one `WantOps`
/// -- or in an `OpsPush` of its own when the answer carries nothing else.
fn name_not_held(
    frames: &mut Vec<RoomScopedFrame>,
    not_held: Vec<RoomScopedNotHeld>,
) -> Result<(), ScopedSyncError> {
    if not_held.is_empty() {
        return Ok(());
    }
    let chains = RoomScopedNotHeldChains::new(not_held)?;
    if frames.is_empty() {
        frames.push(ops_push_frame(&mut Vec::new(), &mut Vec::new())?);
    }
    if let Some(RoomScopedFrame {
        kind: RoomScopedFrameKind::OpsPush { ext, .. },
        ..
    }) = frames.last_mut()
    {
        ext.not_held_below = Some(chains);
    }
    Ok(())
}

/// Reads one frame within `deadline`, without the operations it carries that
/// this build does not know, which the read names
/// ([`decode_room_scoped_frame`]). A frame whose kind or own critical field
/// this build does not know (P-FORWARD-COMPAT D6) reads as
/// [`RoomScopedFrameKind::Unknown`] with its tag, which the loop answers;
/// anything else that does not decode is malformed.
async fn read_next_frame(
    recv: &mut ScopedRecvStream,
    deadline: Duration,
) -> Result<RoomScopedFrameRead, ScopedSyncError> {
    let frame = hub_net::read_frame_generic(recv, &[MessageType::RoomScoped], deadline).await?;
    match decode_room_scoped_frame(frame.body()) {
        Ok(read) => Ok(read),
        Err(CanonicalWireError::Unknown(_)) => {
            // The frame's version, then its kind's tag, each a varint.
            let ((_, tag), _) = postcard::take_from_bytes::<(u16, u16)>(frame.body())
                .map_err(|_| ScopedSyncError::Protocol("an unknown frame's tag does not read"))?;
            Ok(RoomScopedFrameRead {
                frame: Some(RoomScopedFrame {
                    version: WireVersion::new(),
                    kind: RoomScopedFrameKind::Unknown { tag },
                }),
                not_understood: Vec::new(),
            })
        }
        Err(error) => Err(error.into()),
    }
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
        // SYNC-ROBUST: the only closes a session sends besides `DONE` --
        // no load of any kind ends a session (`super::writer`'s module doc).
        ScopedSyncError::Protocol(_) | ScopedSyncError::Canonical(_) => {
            Some(RoomScopedCloseCode::PROTOCOL)
        }
        ScopedSyncError::App(_)
        | ScopedSyncError::Link(_)
        | ScopedSyncError::Frame(_)
        | ScopedSyncError::Limit(_)
        | ScopedSyncError::ClosedByPeer { .. }
        | ScopedSyncError::LinkClosed(_)
        | ScopedSyncError::TaskPanicked
        | ScopedSyncError::StopTimedOut
        | ScopedSyncError::StoreReopened => None,
    }
}

fn history_original_available(
    store: &Store,
    operation: &SignedRoomScopedOperation,
) -> Result<bool, ScopedSyncError> {
    let body = &operation.unsigned.id_body;
    let scope = derive_room_scope_id(&body.scope)?;
    let floor = store
        .room_scoped_lane_floor(scope, body.author_device_id, body.author_device_generation)
        .map_err(ScopedRoomError::from)?;
    if floor.is_some_and(|floor| body.author_seq < floor.seq) {
        return Ok(false);
    }
    Ok(store
        .room_scoped_durable_operation(scope, operation.unsigned.operation_id)
        .map_err(ScopedRoomError::from)?
        .as_ref()
        == Some(operation))
}

/// RH3: whether a `HistoryPull` is served ([`serve_history_pull`]).
const HISTORY_PULL_SERVING: bool = true;
/// The page bytes one session is served per second, and how far it may run
/// ahead of that: one page of the largest size. Its own pacing
/// (`super::history_backfill`'s per-Space rate) stays below it.
const HISTORY_SERVE_RATE: u64 = 512 * 1024;
const HISTORY_SERVE_BURST: u64 = hub_core::limits::ROOM_SCOPED_SESSION_HISTORY_PAGE_BYTES as u64;
/// The index rows one page reads at most, whatever the channel's size.
const HISTORY_SERVE_WORK: usize = 4096;

/// RH: the history page bytes one session was served beyond its rate.
#[derive(Default)]
struct HistoryBudget {
    debt: u64,
    at: Option<tokio::time::Instant>,
}

impl HistoryBudget {
    /// Whether a page may go now: what was served ran at most
    /// [`HISTORY_SERVE_BURST`] ahead of [`HISTORY_SERVE_RATE`].
    fn ready(&mut self, now: tokio::time::Instant) -> bool {
        if let Some(at) = self.at {
            let elapsed = now.saturating_duration_since(at).as_nanos();
            let credit = (elapsed.saturating_mul(u128::from(HISTORY_SERVE_RATE)) / 1_000_000_000)
                .min(u128::from(u64::MAX)) as u64;
            self.debt = self.debt.saturating_sub(credit);
        }
        self.at = Some(now);
        self.debt <= HISTORY_SERVE_BURST
    }

    fn spend(&mut self, bytes: u64) {
        self.debt = self.debt.saturating_add(bytes);
    }
}

/// About what one page's operations and objects cost on the wire: their
/// bodies and a generous fixed share for each one's signature, ids and
/// framing. Only paces serving, so it is never encoded to be measured.
fn history_page_cost(
    operations: &[SignedRoomScopedOperation],
    objects: &[RoomScopedObjectPush],
) -> u64 {
    let operations: u64 = operations
        .iter()
        .map(|operation| operation.unsigned.id_body.operation_body.len() as u64 + 512)
        .sum();
    let objects: u64 = objects
        .iter()
        .map(|object| object.ciphertext.len() as u64 + 256)
        .sum();
    operations.saturating_add(objects)
}

/// A peer's `HistoryPull`: a page while [`HISTORY_PULL_SERVING`]. A pull its
/// session's budget or this device's own permission work holds back is not
/// answered yet, and the asker asks again; anything else that leaves no page
/// is answered `Unsupported` at once, which keeps the full-history fallback.
fn answer_history_pull(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account: AccountId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    pull: hub_core::room_scoped_session::RoomScopedHistoryPull,
) -> Result<(), ScopedSyncError> {
    let served = HISTORY_PULL_SERVING
        && match serve_history_pull(app, room_id, peer_account, queue, peer, pull) {
            Ok(()) => true,
            Err(_error @ ScopedSyncError::App(ScopedRoomError::Pending { .. })) => {
                #[cfg(feature = "swarm-hooks")]
                super::sync_trace::state(Some(room_id), None, "history_serve_pending", &_error);
                true
            }
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "history page unavailable; preserve full-history fallback"
                );
                false
            }
        };
    if !served {
        let _queued = queue.enqueue_required(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::Unsupported { kind: 54 },
        })?;
    }
    Ok(())
}

/// One history page's operation runs as the responder built them, before
/// objects and the frame: the page's operations in run order, the floors
/// naming each run's first (seeded) operation, its `next`, and `within` when
/// its last run stopped inside a segment.
/// A segment read after `within`: its operations, whether it completed, and
/// the last position served when it did not.
type HistorySegmentAfter = (
    Vec<SignedRoomScopedOperation>,
    bool,
    Option<(u64, RoomOperationId)>,
);

struct HistoryPageParts {
    operations: Vec<SignedRoomScopedOperation>,
    seeds: Vec<hub_core::room_scoped_session::RoomScopedHistoryFloor>,
    next: Option<(u64, RoomOperationId)>,
    within: Option<(u64, RoomOperationId)>,
}

impl HistoryPageParts {
    fn empty() -> Self {
        Self {
            operations: Vec::new(),
            seeds: Vec::new(),
            next: None,
            within: None,
        }
    }
}

/// The chain a stored writer-lane operation at `place` lies in.
fn history_chain_of(place: &index::ContentPlace) -> index::HistoryChainRef {
    index::HistoryChainRef {
        lane_scope: place.lane_scope,
        device_id: place.device_id,
        device_generation: place.device_generation,
    }
}

/// Whether `scope` names a writer lane of `channel` this device holds (W3),
/// so a chain pull can never make a responder serve another channel's
/// history. An asker derives the lane from governance and may name one
/// nobody opened yet, which is no fault: such a pull, like one of another
/// channel's lane, is answered with an empty page.
fn holds_history_chain(
    store: &Store,
    room_id: RoomId,
    channel: RoomChannelId,
    scope: RoomScopeId,
) -> Result<bool, ScopedSyncError> {
    let Some(lane) = store
        .room_scoped_known_scope(room_id, scope)
        .map_err(ScopedRoomError::from)?
        .filter(|lane| lane.kind == RoomScopeKind::WRITER_LANE && lane.channel_id == Some(channel))
    else {
        return Ok(false);
    };
    if derive_room_scope_id(&lane).map_err(ScopedRoomError::from)? != scope {
        return Err(ScopedSyncError::Protocol(
            "history chain scope does not derive itself",
        ));
    }
    Ok(true)
}

/// The ORIGINAL operation at `(seq, operation)` of `chain`, checked against
/// this device's durable row and its own floor.
fn history_operation(
    store: &Store,
    chain: &index::HistoryChainRef,
    seq: u64,
    operation_id: RoomOperationId,
) -> Result<SignedRoomScopedOperation, ScopedSyncError> {
    let operation = store
        .room_scoped_durable_operation(chain.lane_scope, operation_id)
        .map_err(ScopedRoomError::from)?
        .ok_or(ScopedSyncError::Protocol(
            "history position lacks ORIGINAL operation",
        ))?;
    if operation.unsigned.id_body.author_seq != seq
        || !history_original_available(store, &operation)?
    {
        return Err(ScopedSyncError::Protocol(
            "history ORIGINAL/floor changed during page",
        ));
    }
    Ok(operation)
}

/// The floor a seeded run starting at `operation` names: its chain, signed
/// position and operation id.
fn history_floor(
    operation: &SignedRoomScopedOperation,
) -> Result<hub_core::room_scoped_session::RoomScopedHistoryFloor, ScopedSyncError> {
    let body = &operation.unsigned.id_body;
    Ok(hub_core::room_scoped_session::RoomScopedHistoryFloor {
        chain: hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
            &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
                version: WireVersion::new(),
                scope: body.scope,
                account_id: body.author_account_id,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            },
        )?,
        seq: body.author_seq,
        operation_id: operation.unsigned.operation_id,
    })
}

/// The segment of `chain` starting at its anchor `(anchor_seq, anchor_op)`
/// and ending right below `end_seq` (the next recorded anchor) or at its
/// tip: up to `limit` operations, and whether it all fit.
fn read_history_segment(
    store: &Store,
    chain: &index::HistoryChainRef,
    anchor_seq: u64,
    anchor_op: RoomOperationId,
    end_seq: u64,
    limit: usize,
    work: &mut usize,
) -> Result<(Vec<SignedRoomScopedOperation>, bool), ScopedSyncError> {
    let mut operations = vec![history_operation(store, chain, anchor_seq, anchor_op)?];
    let mut current = (anchor_seq, anchor_op);
    loop {
        if operations.len() >= limit {
            return Ok(
                match index::history_successor(store, chain, current.0, current.1, work)? {
                    Some((seq, _)) if seq < end_seq => (operations, false),
                    _ => (operations, true),
                },
            );
        }
        let Some((seq, operation_id)) =
            index::history_successor(store, chain, current.0, current.1, work)?
        else {
            return Ok((operations, true));
        };
        if seq >= end_seq {
            return Ok((operations, true));
        }
        operations.push(history_operation(store, chain, seq, operation_id)?);
        current = (seq, operation_id);
    }
}

/// The rest of a segment after `(from_seq, from_op)` up to `end_seq` or the
/// tip: up to `limit` operations, whether the segment completed, and the
/// last position served when it did not.
fn read_history_segment_after(
    store: &Store,
    chain: &index::HistoryChainRef,
    from_seq: u64,
    from_op: RoomOperationId,
    end_seq: u64,
    limit: usize,
    work: &mut usize,
) -> Result<HistorySegmentAfter, ScopedSyncError> {
    let mut operations = Vec::new();
    let mut current = (from_seq, from_op);
    loop {
        if operations.len() >= limit {
            return Ok(
                match index::history_successor(store, chain, current.0, current.1, work)? {
                    Some((seq, _)) if seq < end_seq => (operations, false, Some(current)),
                    _ => (operations, true, None),
                },
            );
        }
        let Some((seq, operation_id)) =
            index::history_successor(store, chain, current.0, current.1, work)?
        else {
            return Ok((operations, true, None));
        };
        if seq >= end_seq {
            return Ok((operations, true, None));
        }
        operations.push(history_operation(store, chain, seq, operation_id)?);
        current = (seq, operation_id);
    }
}

/// Whether a segment ending below `end_seq` may be served under `since`: only
/// the tail (no next anchor), or a segment whose next recorded anchor was
/// created after the window's start, the one segment that crosses it.
fn history_segment_within_since(
    store: &Store,
    chain: &index::HistoryChainRef,
    end_seq: u64,
    since: u64,
    work: &mut usize,
) -> Result<bool, ScopedSyncError> {
    if end_seq == u64::MAX {
        return Ok(true);
    }
    let Some((seq, _, created_at_ms)) =
        index::history_anchor_at_or_below(store, chain, end_seq, work)?
    else {
        return Ok(false);
    };
    Ok(seq == end_seq && created_at_ms > since)
}

/// Serves the rest of the segment `within` names, upward to its end (W2).
/// A page that stops before the end carries `within` at its last position;
/// either way its `next` is the segment's anchor, so the pass goes on
/// strictly below it. A segment below the window is not served.
fn serve_history_within(
    store: &Store,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
    channel: RoomChannelId,
    since: u64,
    limit: usize,
    work: &mut usize,
) -> Result<Option<HistoryPageParts>, ScopedSyncError> {
    let Some((within_seq, within_op)) = pull.ext.within else {
        return Ok(None);
    };
    let Some(place) = index::content_place(store, within_op)? else {
        return Ok(None);
    };
    if place.channel_id != channel || place.seq != within_seq {
        return Ok(None);
    }
    let chain = history_chain_of(&place);
    if let Some((scope, device, generation)) = pull.ext.chain
        && (scope, device, generation)
            != (chain.lane_scope, chain.device_id, chain.device_generation)
    {
        return Ok(None);
    }
    let floor = store
        .room_scoped_lane_floor(chain.lane_scope, chain.device_id, chain.device_generation)
        .map_err(ScopedRoomError::from)?;
    let floor_seq = floor.map_or(0, |floor| floor.seq);
    if within_seq < floor_seq {
        return Ok(None);
    }
    let Some((anchor_seq, anchor_op, anchor_time)) =
        index::history_anchor_at_or_below(store, &chain, within_seq, work)?
    else {
        return Ok(None);
    };
    if anchor_seq < floor_seq || anchor_seq > within_seq {
        return Ok(None);
    }
    let end =
        index::history_next_anchor_after(store, &chain, anchor_seq, work)?.unwrap_or(u64::MAX);
    if !history_segment_within_since(store, &chain, end, since, work)? {
        return Ok(None);
    }
    let (operations, complete, last) =
        read_history_segment_after(store, &chain, within_seq, within_op, end, limit, work)?;
    Ok(Some(HistoryPageParts {
        operations,
        seeds: Vec::new(),
        next: Some((anchor_time, anchor_op)),
        within: if complete { None } else { last },
    }))
}

/// Serves one chain alone (W3, G3, G7): its tail segment when `before` is
/// `None`, the segment below the anchor `before` names otherwise, or, with
/// `within`, the rest of that segment. One run a page, seeded and named in
/// `floors`. A chain this device holds nothing of, or knows no anchor of,
/// yields an empty page, as the caller answers for a scope it holds as no
/// writer lane of the channel.
fn serve_history_chain(
    store: &Store,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
    channel: RoomChannelId,
    since: u64,
    limit: usize,
    work: &mut usize,
) -> Result<HistoryPageParts, ScopedSyncError> {
    let Some((scope, device, generation)) = pull.ext.chain else {
        return Ok(HistoryPageParts::empty());
    };
    let chain = index::HistoryChainRef {
        lane_scope: scope,
        device_id: device,
        device_generation: generation,
    };
    let floor = store
        .room_scoped_lane_floor(scope, device, generation)
        .map_err(ScopedRoomError::from)?;
    let floor_seq = floor.map_or(0, |floor| floor.seq);
    let anchor = match pull.before {
        Some((_, operation_id)) => {
            let Some(place) = index::content_place(store, operation_id)? else {
                return Ok(HistoryPageParts::empty());
            };
            if place.channel_id != channel
                || place.lane_scope != scope
                || place.device_id != device
                || place.device_generation != generation
            {
                return Ok(HistoryPageParts::empty());
            }
            let Some(seq) = place.seq.checked_sub(1) else {
                return Ok(HistoryPageParts::empty());
            };
            index::history_anchor_at_or_below(store, &chain, seq, work)?
        }
        None => {
            let Some((tip_seq, _)) = index::lane_chain_tip(store, scope, device, generation)?
            else {
                return Ok(HistoryPageParts::empty());
            };
            index::history_anchor_at_or_below(store, &chain, tip_seq, work)?
        }
    };
    let Some((anchor_seq, anchor_op, anchor_time)) = anchor else {
        return Ok(HistoryPageParts::empty());
    };
    if anchor_seq < floor_seq {
        return Ok(HistoryPageParts::empty());
    }
    let end =
        index::history_next_anchor_after(store, &chain, anchor_seq, work)?.unwrap_or(u64::MAX);
    if !history_segment_within_since(store, &chain, end, since, work)? {
        return Ok(HistoryPageParts::empty());
    }
    let (operations, complete) =
        read_history_segment(store, &chain, anchor_seq, anchor_op, end, limit, work)?;
    let older = if complete {
        index::history_anchor_at_or_below(store, &chain, anchor_seq.saturating_sub(1), work)?
    } else {
        None
    };
    let next = if !complete || older.is_some() {
        Some((anchor_time, anchor_op))
    } else {
        None
    };
    let within = if complete {
        None
    } else {
        operations.last().map(|operation| {
            (
                operation.unsigned.id_body.author_seq,
                operation.unsigned.operation_id,
            )
        })
    };
    let seeds = if operations.is_empty() {
        Vec::new()
    } else {
        vec![history_floor(&operations[0])?]
    };
    Ok(HistoryPageParts {
        operations,
        seeds,
        next,
        within,
    })
}

/// One run as the newest-first walk builds it: its chain, its ascending
/// operations and the anchor its seed names.
struct HistoryRun {
    operations: Vec<SignedRoomScopedOperation>,
    seed: hub_core::room_scoped_session::RoomScopedHistoryFloor,
}

/// Serves order 1 (P-RANGED-HISTORY, 2026-11-16): every chain segment whose
/// recorded anchor was created strictly after `since`, newest first. Segments
/// of one chain that link merge into one run; one that does not reach the
/// run above it -- it ends on a fork's other branch -- starts the next page,
/// so a run never leaves its chain's link. A segment that does
/// not fit ends the page before it unless the page is empty, which then
/// serves as much as fits and carries `within`. `next` is the lowest anchor
/// whose segment the page started, or `None` once none above `since` is
/// left.
fn serve_history_walk(
    store: &Store,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
    since: u64,
    limit: usize,
    work: &mut usize,
) -> Result<HistoryPageParts, ScopedSyncError> {
    let mut runs: Vec<HistoryRun> = Vec::new();
    let mut run_of_chain: BTreeMap<index::HistoryChainRef, usize> = BTreeMap::new();
    let mut below = pull.before;
    let mut lowest_started = None;
    let mut partial_next = None;
    let mut partial_within = None;
    let mut exhausted = false;
    let mut work_out = false;
    // The lowest anchor whose floor was inspected: where a page the work
    // bound ended goes on when it served no run.
    let mut last_scanned = None;
    let mut buffer: std::collections::VecDeque<index::HistoryAnchorTime> =
        std::collections::VecDeque::new();
    let mut count = 0usize;
    loop {
        if count >= limit {
            break;
        }
        let anchor = loop {
            if let Some(anchor) = buffer.pop_front() {
                break Some(anchor);
            }
            if exhausted {
                break None;
            }
            let rows = match index::history_anchor_times(store, pull.topic, since, below, 16, work)
            {
                Ok(rows) => rows,
                // M5: the bound ends the page here; the cursor keeps the
                // lowest anchor inspected, never an Unsupported answer.
                Err(ScopedRoomError::ActionAdmissionUnavailable) => {
                    work_out = true;
                    break None;
                }
                Err(error) => return Err(error.into()),
            };
            if rows.is_empty() {
                exhausted = true;
                break None;
            }
            below = rows
                .last()
                .map(|anchor| (anchor.created_at_ms, anchor.operation_id));
            buffer.extend(rows);
        };
        let Some(anchor) = anchor else {
            exhausted = !work_out;
            break;
        };
        // M5: every inspected anchor and its floor read is charged, so a peer
        // whose floors lie above the requested window cannot scan thousands
        // of them for free; the page ends at the lowest one inspected.
        if index::spend(work).is_err() {
            break;
        }
        let floor = store
            .room_scoped_lane_floor(
                anchor.chain.lane_scope,
                anchor.chain.device_id,
                anchor.chain.device_generation,
            )
            .map_err(ScopedRoomError::from)?;
        if index::spend(work).is_err() {
            break;
        }
        if anchor.seq < floor.map_or(0, |floor| floor.seq) {
            last_scanned = Some((anchor.created_at_ms, anchor.operation_id));
            continue;
        }
        let end = match index::history_next_anchor_after(store, &anchor.chain, anchor.seq, work) {
            Ok(end) => end.unwrap_or(u64::MAX),
            Err(ScopedRoomError::ActionAdmissionUnavailable) => break,
            Err(error) => return Err(error.into()),
        };
        let remaining = limit - count;
        let (segment, complete) = match read_history_segment(
            store,
            &anchor.chain,
            anchor.seq,
            anchor.operation_id,
            end,
            remaining,
            work,
        ) {
            Ok(segment) => segment,
            Err(ScopedSyncError::App(ScopedRoomError::ActionAdmissionUnavailable)) => break,
            Err(error) => return Err(error),
        };
        last_scanned = Some((anchor.created_at_ms, anchor.operation_id));
        if !complete {
            if runs.is_empty() {
                let last = segment.last().map(|operation| {
                    (
                        operation.unsigned.id_body.author_seq,
                        operation.unsigned.operation_id,
                    )
                });
                let seed = history_floor(&segment[0])?;
                runs.push(HistoryRun {
                    operations: segment,
                    seed,
                });
                partial_next = Some((anchor.created_at_ms, anchor.operation_id));
                partial_within = last;
            }
            break;
        }
        let top = segment
            .last()
            .map(|operation| operation.unsigned.operation_id);
        let adjacent = run_of_chain.get(&anchor.chain).is_some_and(|index| {
            runs[*index]
                .operations
                .first()
                .is_some_and(|operation| operation.unsigned.id_body.previous_operation_id == top)
        });
        match run_of_chain.get(&anchor.chain).copied() {
            Some(index) if adjacent => {
                let added = segment.len();
                let seed = history_floor(&segment[0])?;
                let run = &mut runs[index];
                let mut merged = segment;
                merged.append(&mut run.operations);
                run.operations = merged;
                run.seed = seed;
                count += added;
            }
            Some(_) => break,
            None => {
                if runs.len() >= ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS {
                    break;
                }
                let added = segment.len();
                let seed = history_floor(&segment[0])?;
                run_of_chain.insert(anchor.chain, runs.len());
                runs.push(HistoryRun {
                    operations: segment,
                    seed,
                });
                count += added;
            }
        }
        lowest_started = Some((anchor.created_at_ms, anchor.operation_id));
    }
    let mut operations = Vec::new();
    let mut seeds = Vec::new();
    for run in runs {
        operations.extend(run.operations);
        seeds.push(run.seed);
    }
    let next = if partial_next.is_some() {
        partial_next
    } else if exhausted {
        None
    } else {
        // A page with runs continues at its lowest seed; a page with none
        // (the scan only met anchors below the responder's floors) continues
        // below the lowest anchor it inspected.
        lowest_started.or(last_scanned)
    };
    Ok(HistoryPageParts {
        operations,
        seeds,
        next,
        within: partial_within,
    })
}

/// Test-only: [`serve_history_walk`] with a chosen work budget, returning how
/// many operations the page carries and its continuation.
#[cfg(test)]
pub(super) fn serve_history_walk_for_test(
    store: &Store,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
    since: u64,
    limit: usize,
    work: usize,
) -> Result<(usize, Option<(u64, RoomOperationId)>), ScopedSyncError> {
    let mut work = work;
    let parts = serve_history_walk(store, pull, since, limit, &mut work)?;
    Ok((parts.operations.len(), parts.next))
}

/// Test-only: [`serve_history_tails`] with a chosen work budget, returning
/// how many operations the page carries and its continuation.
#[cfg(test)]
pub(super) fn serve_history_tails_for_test(
    store: &Store,
    room_id: RoomId,
    channel: RoomChannelId,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
    since: u64,
    limit: usize,
    work: usize,
) -> Result<(usize, Option<(u64, RoomOperationId)>), ScopedSyncError> {
    let mut work = work;
    let parts = serve_history_tails(store, room_id, channel, pull, since, limit, &mut work)?;
    Ok((parts.operations.len(), parts.next))
}

/// Serves order 2 (P-RANGED-HISTORY, 2026-11-16): per chain in the fixed
/// walk order, the one segment that starts at or before `since` and runs to
/// the next recorded anchor above its seed (or its tip). `before` stays a
/// chain position `(seq, operation)`. The work bound ends the page at the
/// last position it served -- or at the last skipped chain's tip when it
/// served nothing -- never an `Unsupported` that disables ranged history.
fn serve_history_tails(
    store: &Store,
    room_id: RoomId,
    channel: RoomChannelId,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
    since: u64,
    limit: usize,
    work: &mut usize,
) -> Result<HistoryPageParts, ScopedSyncError> {
    let mut current = None;
    if let Some((seq, operation_id)) = pull.before
        && let Some(place) = index::content_place(store, operation_id)?
        && place.channel_id == channel
        && place.seq == seq
    {
        let chain = index::HistoryChain::of(&place);
        match index::history_seed_below(store, &chain.reference(), since, work) {
            Ok(Some((seed_seq, _))) => {
                match index::history_next_anchor_after(store, &chain.reference(), seed_seq, work) {
                    Ok(cap) => {
                        let cap = cap.unwrap_or(u64::MAX);
                        current = Some(if seq >= seed_seq && seq < cap {
                            (chain, seq, operation_id, cap)
                        } else {
                            // The cursor is at or above this chain's run: the
                            // page continues after the chain.
                            (chain, seq, operation_id, 0)
                        });
                    }
                    Err(ScopedRoomError::ActionAdmissionUnavailable) => {
                        return Ok(HistoryPageParts {
                            operations: Vec::new(),
                            seeds: Vec::new(),
                            next: pull.before,
                            within: None,
                        });
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            // The chain has no seed below the window: skip it next time too.
            Ok(None) => current = Some((chain, seq, operation_id, 0)),
            Err(ScopedRoomError::ActionAdmissionUnavailable) => {
                return Ok(HistoryPageParts {
                    operations: Vec::new(),
                    seeds: Vec::new(),
                    next: pull.before,
                    within: None,
                });
            }
            Err(error) => return Err(error.into()),
        }
    }
    let mut operations = Vec::new();
    let mut seeds = Vec::new();
    let mut complete = false;
    let mut next = None;
    while operations.len() < limit {
        let step = match history_page_step(store, room_id, channel, since, current, work) {
            Ok(step) => step,
            Err(ScopedRoomError::ActionAdmissionUnavailable) => {
                next = next.or(pull.before);
                break;
            }
            Err(error) => return Err(error.into()),
        };
        match step {
            HistoryPageStep::Serve(chain, seq, operation_id, seed, cap) => {
                if seed && seeds.len() == ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS {
                    break;
                }
                let operation = history_operation(store, &chain.reference(), seq, operation_id)?;
                if seed {
                    seeds.push(history_floor(&operation)?);
                }
                operations.push(operation);
                current = Some((chain, seq, operation_id, cap));
                next = Some((seq, operation_id));
            }
            HistoryPageStep::Paused(skip) => {
                next = next.or_else(|| skip.map(|(_, (seq, operation_id))| (seq, operation_id)));
                break;
            }
            HistoryPageStep::Done => {
                complete = true;
                break;
            }
        }
    }
    Ok(HistoryPageParts {
        operations,
        seeds,
        next: if complete { None } else { next },
        within: None,
    })
}

/// One order-2 step: serve a position, or stop where the work bound ended
/// the page with the last chain known to have no seed below the window.
enum HistoryPageStep {
    Serve(index::HistoryChain, u64, RoomOperationId, bool, u64),
    Paused(Option<(index::HistoryChain, (u64, RoomOperationId))>),
    Done,
}

/// The position an order-2 page serves after `current`, the last one served:
/// the next position on `current`'s chain while it stays below the run's cap
/// (the next recorded anchor above its seed), else the seed of the next
/// chain that has an anchor at or before `since`, marked `true`, else `Done`
/// once the channel's last chain is done. A `Paused` step names the last
/// chain the scan skipped because it has no seed below the window.
fn history_page_step(
    store: &Store,
    room_id: RoomId,
    channel: RoomChannelId,
    since: u64,
    current: Option<(index::HistoryChain, u64, RoomOperationId, u64)>,
    work: &mut usize,
) -> Result<HistoryPageStep, ScopedRoomError> {
    if let Some((chain, seq, operation_id, cap)) = current
        && cap != 0
    {
        match index::history_successor(store, &chain.reference(), seq, operation_id, work) {
            Ok(Some((next_seq, next_op))) if next_seq < cap => {
                return Ok(HistoryPageStep::Serve(chain, next_seq, next_op, false, cap));
            }
            Ok(_) => {}
            Err(ScopedRoomError::ActionAdmissionUnavailable) => {
                return Ok(HistoryPageStep::Paused(None));
            }
            Err(error) => return Err(error),
        }
    }
    let mut after = current.map(|(chain, ..)| chain);
    let mut skip = None;
    loop {
        let (chain, tip) =
            match index::history_next_chain_with_tip(store, room_id, channel, after, work) {
                Ok(Some(found)) => found,
                Ok(None) => return Ok(HistoryPageStep::Done),
                Err(ScopedRoomError::ActionAdmissionUnavailable) => {
                    return Ok(HistoryPageStep::Paused(skip));
                }
                Err(error) => return Err(error),
            };
        match index::history_seed_below(store, &chain.reference(), since, work) {
            Ok(Some((seq, operation_id))) => {
                let cap =
                    match index::history_next_anchor_after(store, &chain.reference(), seq, work) {
                        Ok(cap) => cap.unwrap_or(u64::MAX),
                        Err(ScopedRoomError::ActionAdmissionUnavailable) => {
                            return Ok(HistoryPageStep::Paused(skip));
                        }
                        Err(error) => return Err(error),
                    };
                return Ok(HistoryPageStep::Serve(chain, seq, operation_id, true, cap));
            }
            Ok(None) => {
                skip = Some((chain, tip));
                after = Some(chain);
            }
            Err(ScopedRoomError::ActionAdmissionUnavailable) => {
                return Ok(HistoryPageStep::Paused(skip));
            }
            Err(error) => return Err(error),
        }
    }
}

/// The page `pull` answers with for `peer_account`, its charged cost and the
/// index work it spent, before anything is queued.
fn build_history_page(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account: AccountId,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
) -> Result<
    (
        hub_core::room_scoped_session::RoomScopedHistoryPage,
        u64,
        usize,
    ),
    ScopedSyncError,
> {
    // Resolve this topic by one durable point read; never enumerate every
    // channel/member lane in the room.
    let channel_scope = app
        .store()
        .room_scoped_known_scope(room_id, pull.topic)
        .map_err(ScopedRoomError::from)?
        .filter(|scope| {
            scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
                && derive_room_scope_id(scope).ok() == Some(pull.topic)
        })
        .ok_or(ScopedSyncError::Protocol("unknown history channel topic"))?;
    let channel = channel_scope
        .channel_id
        .ok_or(ScopedSyncError::Protocol("history channel missing"))?;
    let state = governance::state(app, room_id)?;
    if !lanes_visible(&state, channel, peer_account)
        || state
            .channel_permissions(peer_account, channel)
            .is_none_or(|mask| {
                !mask.contains(hub_core::room_permissions::RoomPermissions::VIEW_CHANNEL)
            })
    {
        return Err(ScopedSyncError::Protocol(
            "history topic is not currently readable",
        ));
    }
    index::require_scope_permission_fresh(app.store(), room_id, channel)?;
    let from = objects::channel_objects_from(app, room_id, peer_account, channel)?.ok_or(
        ScopedSyncError::Protocol("history topic lacks read entitlement"),
    )?;
    let since = pull.since_ms.max(from);
    let store = app.store();
    let limit = usize::from(pull.max_ops).min(ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH);
    let mut work = HISTORY_SERVE_WORK;
    let order = pull.ext.order.ok_or(ScopedSyncError::Protocol(
        "history pull names no serving order",
    ))?;
    if !matches!(order, 1 | 2) {
        return Err(ScopedSyncError::Protocol(
            "history pull names an unknown serving order",
        ));
    }
    let parts = if let Some((scope, _, _)) = pull.ext.chain {
        if !holds_history_chain(store, room_id, channel, scope)? {
            HistoryPageParts::empty()
        } else if pull.ext.within.is_some() {
            serve_history_within(store, pull, channel, since, limit, &mut work)?
                .unwrap_or_else(HistoryPageParts::empty)
        } else {
            serve_history_chain(store, pull, channel, since, limit, &mut work)?
        }
    } else if pull.ext.within.is_some() {
        serve_history_within(store, pull, channel, since, limit, &mut work)?
            .unwrap_or_else(HistoryPageParts::empty)
    } else if order == 1 {
        serve_history_walk(store, pull, since, limit, &mut work)?
    } else {
        serve_history_tails(store, room_id, channel, pull, since, limit, &mut work)?
    };
    let operations = parts.operations;
    let mut seeds = parts.seeds;
    // A page's floors are strictly ascending by chain (shape check).
    seeds.sort_unstable_by_key(|seed| seed.chain);
    let mut entitlement = objects::ObjectEntitlement::new(peer_account);
    let mut objects = Vec::new();
    for operation in &operations {
        if operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
            && entitlement.sends(app, room_id, operation)?
            && let Some(object) = resolve_object_for_operation(store, operation)?
        {
            objects.push(object);
        }
    }
    let cost = history_page_cost(&operations, &objects);
    let page = hub_core::room_scoped_session::RoomScopedHistoryPage {
        topic: pull.topic,
        operations: RoomScopedOpsList::new(operations)?,
        objects: RoomScopedObjectBatch::new(objects)?,
        next: parts.next,
        floors: hub_core::bounded::BoundedVec::new(seeds)?,
        ext: hub_core::room_scoped_session::RoomScopedHistoryExt {
            request_nonce: pull.ext.request_nonce,
            within: parts.within,
            ..Default::default()
        },
    };
    Ok((page, cost, HISTORY_SERVE_WORK.saturating_sub(work)))
}

/// The scale lab's first-screen measurement: the page a peer would receive
/// and the index work spent to build it, with no queue and no budget.
#[cfg(feature = "scale-lab")]
pub(crate) fn lab_history_page(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account: AccountId,
    pull: &hub_core::room_scoped_session::RoomScopedHistoryPull,
) -> Result<(hub_core::room_scoped_session::RoomScopedHistoryPage, usize), ScopedSyncError> {
    let (page, _, spent) = build_history_page(app, room_id, peer_account, pull)?;
    Ok((page, spent))
}

/// One page of `pull`'s channel (P-RANGED-HISTORY, the join history window),
/// read afresh from the store: no merge or page is kept between requests.
///
/// Order 1 walks the channel's recorded anchors newest first by creation
/// time (W1), each segment read up its chain to the position below the next
/// anchor; order 2 serves each chain's one segment that crosses the window's
/// start; a pull with `chain` serves that chain alone (W3), and `within`
/// finishes a segment a page stopped inside (W2). A page carries at most
/// `max_ops` operations, names every run's seed in `floors`, and continues
/// at most one run. Reading one costs a bounded number of index rows
/// ([`HISTORY_SERVE_WORK`]).
fn serve_history_pull(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account: AccountId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    pull: hub_core::room_scoped_session::RoomScopedHistoryPull,
) -> Result<(), ScopedSyncError> {
    #[cfg(any(test, feature = "swarm-hooks"))]
    let _timer = super::metrics::Timer::start(super::metrics::Phase::HistoryServe);
    if !peer.history_budget.ready(tokio::time::Instant::now()) {
        return Err(ScopedRoomError::Pending { missing: 0 }.into());
    }
    let (page, cost, _spent) = build_history_page(app, room_id, peer_account, &pull)?;
    // #51: the page's messages' reaction states follow it.
    let targets: Vec<RoomOperationId> =
        page.operations
            .as_slice()
            .iter()
            .filter(|operation| {
                hub_core::channel_publication::decode_scoped_channel_publication(operation)
                    .is_ok_and(|publication| {
                        publication.kind
                        == hub_core::channel_publication::ChannelPublicationKind::MESSAGE_CREATED
                    })
            })
            .map(|operation| operation.unsigned.operation_id)
            .collect();
    if queue.enqueue_bulk(RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::HistoryPage(page),
    })? {
        peer.history_budget.spend(cost);
        let targets: Vec<_> = targets.into_iter().map(|target| (target, None)).collect();
        super::reaction_sync::serve(
            app,
            room_id,
            peer_account,
            queue,
            pull.topic,
            &targets,
            &mut peer.reaction_answers,
            None,
        );
    }
    Ok(())
}

#[cfg(test)]
pub(super) struct HistoryServeProbe(PeerKnowledge);
#[cfg(test)]
impl HistoryServeProbe {
    pub(super) fn new() -> Self {
        Self(PeerKnowledge::default())
    }
    /// What the session's frame handler answers a pull with.
    pub(super) fn answer(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        peer: AccountId,
        queue: &WriterQueue,
        pull: hub_core::room_scoped_session::RoomScopedHistoryPull,
    ) -> Result<(), ScopedSyncError> {
        answer_history_pull(app, room, peer, queue, &mut self.0, pull)
    }
    /// Charges the session's serving budget as if `bytes` of pages went out.
    pub(super) fn charge(&mut self, bytes: u64) {
        self.0.history_budget.spend(bytes);
    }
    pub(super) fn request(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        peer: AccountId,
        queue: &WriterQueue,
        pull: hub_core::room_scoped_session::RoomScopedHistoryPull,
    ) -> Result<(), ScopedSyncError> {
        serve_history_pull(app, room, peer, queue, &mut self.0, pull)
    }
}

fn ask_bundle_header(
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    epoch: hub_room::ScopedChannelKeyEpoch,
    action: hub_core::room_scoped_control::ChannelKeyEpochAnnouncementAction,
    grantor: hub_core::channel_epoch_key_grant::KeyGrantor,
) -> Result<(), ScopedSyncError> {
    let commitment = action.ext.key_bundle.ok_or(ScopedSyncError::Protocol(
        "bundle request lacks ORIGINAL commitment",
    ))?;
    ask_bundle_header_for(queue, peer, epoch, commitment, Some(action), Some(grantor))
}

/// A request for an epoch whose ORIGINAL this device does not hold: the
/// commitment comes from trusted checkpoint/stub state, and the header's
/// grantor is checked against the epoch's issuer.
fn ask_bundle_header_bare(
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    epoch: hub_room::ScopedChannelKeyEpoch,
    commitment: hub_core::room_scoped_control::ChannelKeyBundleCommitment,
) -> Result<(), ScopedSyncError> {
    ask_bundle_header_for(queue, peer, epoch, commitment, None, None)
}

fn ask_bundle_header_for(
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    epoch: hub_room::ScopedChannelKeyEpoch,
    commitment: hub_core::room_scoped_control::ChannelKeyBundleCommitment,
    action: Option<hub_core::room_scoped_control::ChannelKeyEpochAnnouncementAction>,
    grantor: Option<hub_core::channel_epoch_key_grant::KeyGrantor>,
) -> Result<(), ScopedSyncError> {
    let hash = commitment.hash;
    if peer.bundle_headers.contains_key(&hash) || peer.bundle_headers.len() >= 32 {
        return Ok(());
    }
    let parts = hub_core::room_scoped_session::RoomScopedKeyBundleParts::new(vec![0])?;
    if queue.enqueue_bulk(RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::KeyBundleFetch { hash, parts },
    })? {
        peer.bundle_headers.insert(
            hash,
            super::key_bundle::Pending {
                epoch,
                action,
                commitment,
                grantor,
                header: None,
            },
        );
        schedule_bundle_retry(peer, hash, tokio::time::Instant::now(), 0);
    }
    Ok(())
}

fn request_current_bundle_headers(
    app: &Arc<HubApp>,
    room: RoomId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
) -> Result<(), ScopedSyncError> {
    // A genuine session/opening event starts a bounded scan. Idle sessions
    // never enumerate channels just to discover work.
    peer.bundle_scan_after = None;
    peer.bundle_refill_due = Some(tokio::time::Instant::now());
    refill_bundle_headers(app, room, queue, peer, tokio::time::Instant::now())
}

fn refill_bundle_headers(
    app: &Arc<HubApp>,
    room: RoomId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    now: tokio::time::Instant,
) -> Result<(), ScopedSyncError> {
    if peer.bundle_refill_due.is_none() || peer.bundle_headers.len() >= 32 {
        return Ok(());
    }
    let state = governance::state(app, room)?;
    if state.is_archived() {
        app.store()
            .delete_room_scoped_key_bundles(room)
            .map_err(ScopedRoomError::from)?;
        peer.bundle_refill_due = None;
        return Ok(());
    }
    let local = app.scoped_rooms().local_account_id()?;
    let holder = super::key_bundle_holders::is_holder(app, &state, local);
    let mut walked = 0;
    let mut exhausted = true;
    for (channel, _) in state.channels_after(peer.bundle_scan_after).take(64) {
        if peer.bundle_headers.len() >= 32 {
            exhausted = false;
            break;
        }
        walked += 1;
        if state.is_channel_archived(channel) {
            // An archived channel keeps no custody: its own line's bundles
            // leave here and are not scanned for fetches.
            if state.channel_line(channel) == Some(channel) {
                app.store()
                    .delete_room_scoped_key_bundles_of_line(room, channel)
                    .map_err(ScopedRoomError::from)?;
            }
            peer.bundle_scan_after = Some(channel);
            continue;
        }
        // Candidate advancement is safe for absent/ineligible records, but
        // never for a request the writer refused: keep its exact position.
        let Some(epoch) = super::key_bundle::current_sealing_epoch(&state, channel) else {
            peer.bundle_scan_after = Some(channel);
            continue;
        };
        let line = epoch.epoch_id_body.channel_id;
        let eligible = if state.is_space_line_epoch(epoch.epoch_id) {
            state.membership(local)
        } else {
            state.channel_lane_basis(line, local)
        };
        if eligible.is_none() {
            peer.bundle_scan_after = Some(channel);
            continue;
        }
        // ROOM-D01 holders: a holder fetches the whole bundle, and takes its
        // own part from it once it is complete. A bundle larger than the
        // line's member devices justify is left to the reader path instead.
        if holder
            && let Some(commitment) = epoch.key_bundle
            && app
                .store()
                .room_scoped_key_bundle_part(&commitment.hash, 0)
                .map_err(ScopedRoomError::from)?
                .is_none()
            && !peer.holder_skipped.contains(&commitment.hash)
            && u64::from(commitment.bytes)
                <= super::key_bundle_holders::held_bundle_budget(&state, line).max_bundle_bytes()
        {
            if peer.holder_fetch.is_some() {
                // One whole-bundle fetch per session: the scan resumes here
                // once it ends.
                peer.bundle_refill_due = None;
                return Ok(());
            }
            let max_bytes =
                super::key_bundle_holders::held_bundle_budget(&state, line).max_bundle_bytes();
            start_holder_fetch(app, queue, peer, epoch.clone(), commitment, max_bytes, now)?;
            if peer.holder_fetch.is_none() {
                peer.bundle_refill_due = Some(now + Duration::from_secs(1));
                return Ok(());
            }
            peer.bundle_scan_after = Some(channel);
            continue;
        }
        if app
            .store()
            .room_scoped_key_part(room, line, epoch.epoch_id)
            .map_err(ScopedRoomError::from)?
            .is_some()
        {
            peer.bundle_scan_after = Some(channel);
            continue;
        }
        if let Some((action, grantor)) = super::key_bundle::original(app, &state, epoch)? {
            let hash = action
                .ext
                .key_bundle
                .expect("original requires commitment")
                .hash;
            ask_bundle_header(queue, peer, epoch.clone(), action, grantor)?;
            if !peer.bundle_headers.contains_key(&hash) {
                peer.bundle_refill_due = Some(now + Duration::from_secs(1));
                return Ok(());
            }
        } else if let Some(commitment) = epoch.key_bundle {
            // A checkpoint- or stub-delivered epoch: its trusted state names
            // the bundle, so the reader can still ask any holder for its own
            // part.
            ask_bundle_header_bare(queue, peer, epoch.clone(), commitment)?;
            if !peer.bundle_headers.contains_key(&commitment.hash) {
                peer.bundle_refill_due = Some(now + Duration::from_secs(1));
                return Ok(());
            }
        }
        peer.bundle_scan_after = Some(channel);
    }
    // A full bounded page needs another continuation even without looking at
    // a 65th channel. One final empty seek is cheaper than skipping the tail.
    peer.bundle_refill_due = if exhausted && walked < 64 {
        None
    } else {
        Some(now + Duration::from_millis(1))
    };
    Ok(())
}

// At most 32 deadlines; one timer wakes at the earliest one. No per-pending
// polling, dedicated channel scan on a tick, or wire-level timeout meaning.
fn next_bundle_due(peer: &PeerKnowledge) -> Option<tokio::time::Instant> {
    let retry = peer.bundle_due.first().map(|(due, _)| *due);
    let refill = peer
        .bundle_refill_due
        .filter(|_| peer.bundle_headers.len() < 32);
    let holder = peer.holder_fetch.as_ref().map(|fetch| fetch.due);
    retry.into_iter().chain(refill).chain(holder).min()
}
async fn wait_bundle_due(due: Option<tokio::time::Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending::<()>().await,
    }
}
fn schedule_bundle_retry(
    peer: &mut PeerKnowledge,
    hash: [u8; 32],
    now: tokio::time::Instant,
    attempts: u8,
) {
    if let Some((due, _)) = peer.bundle_retries.remove(&hash) {
        peer.bundle_due.remove(&(due, hash));
    }
    let due = now + Duration::from_secs(8u64 << attempts.min(3));
    peer.bundle_retries.insert(hash, (due, attempts));
    peer.bundle_due.insert((due, hash));
}
fn release_bundle_request(peer: &mut PeerKnowledge, hash: [u8; 32]) {
    peer.bundle_headers.remove(&hash);
    if let Some((due, _)) = peer.bundle_retries.remove(&hash) {
        peer.bundle_due.remove(&(due, hash));
    }
}
fn drive_bundle_due(
    app: &Arc<HubApp>,
    room: RoomId,
    device: &DeviceKeyBundle,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    now: tokio::time::Instant,
) -> Result<(), ScopedSyncError> {
    drive_holder_fetch(app, room, device, queue, peer, now)?;
    // Removing a pending item always removes its exact deadline as well.
    // Fresh ORIGINAL, current membership and device authority are checked
    // before every retry; transport metadata cannot extend entitlement.
    for _ in 0..32 {
        let Some((due, hash)) = peer
            .bundle_due
            .first()
            .copied()
            .filter(|(due, _)| *due <= now)
        else {
            break;
        };
        let attempts = peer.bundle_retries.get(&hash).map(|(_, n)| *n).unwrap_or(0);
        let pending = peer
            .bundle_headers
            .get(&hash)
            .expect("deadline has pending request");
        let valid = super::key_bundle::pending_epoch(app, room, hash, pending)?;
        let state = governance::state(app, room)?;
        let local = app.scoped_rooms().local_account_id()?;
        let line = pending.epoch.epoch_id_body.channel_id;
        let member = if state.is_space_line_epoch(pending.epoch.epoch_id) {
            state.membership(local)
        } else {
            state.channel_lane_basis(line, local)
        };
        let authority = app.scoped_rooms().local_account_authority(room);
        let active = match authority {
            Ok(authority) => hub_viewbase::served_devices(
                authority.current_manifest(),
                authority.governance_envelopes(),
            )
            .iter()
            .any(|entry| {
                entry.device_id == device.device_id()
                    && entry.device_generation == device.generation()
            }),
            Err(ScopedRoomError::AuthorityUnavailable { .. }) => false,
            Err(other) => return Err(other.into()),
        };
        if valid.is_none() || member.is_none() || !active || attempts >= 3 {
            // This peer holds no part of a bundle this device still needs:
            // dial a holder (`super::key_bundle_holders`), the sealer last,
            // the way a mention notice dials an unreached account. With only
            // five outbound sessions in a 5,000-member Space, waiting for
            // session rotation to meet a holder could take hours. The session
            // opening asks for the part again; an existing session or dial is
            // not repeated, and the room's session cap still bounds the dial.
            if valid.is_some() && member.is_some() && active {
                dial_bundle_holder(app, &state, local, device, &pending.epoch, hash);
            }
            release_bundle_request(peer, hash);
            continue;
        }
        let index = match pending.header.as_ref() {
            None => 0,
            Some(header) => match header.chunk_for(device.device_id()) {
                Some(index) => u16::try_from(index + 1)
                    .map_err(|_| ScopedSyncError::Protocol("bundle part index overflow"))?,
                None => {
                    release_bundle_request(peer, hash);
                    continue;
                }
            },
        };
        let parts = hub_core::room_scoped_session::RoomScopedKeyBundleParts::new(vec![index])?;
        let accepted = queue.enqueue_bulk(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::KeyBundleFetch { hash, parts },
        })?;
        // A refused queue advances neither attempt nor request phase. Only
        // its wake time moves, preventing a busy loop against backpressure.
        peer.bundle_due.remove(&(due, hash));
        if accepted {
            schedule_bundle_retry(peer, hash, now, attempts + 1);
        } else {
            let due = now + Duration::from_secs(1);
            peer.bundle_retries.insert(hash, (due, attempts));
            peer.bundle_due.insert((due, hash));
        }
    }
    refill_bundle_headers(app, room, queue, peer, now)
}

fn request_admitted_bundle_headers(
    app: &Arc<HubApp>,
    room: RoomId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    report: &admission::ScopedAdmissionReport,
) -> Result<(), ScopedSyncError> {
    // A successfully committed source Original can resolve a previously
    // missing loss body without changing its cached semantic state.
    if report.newly_admitted.iter().any(|item| {
        matches!(
            item.scope.kind,
            RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::CHANNEL_AUTHORITY
        )
    }) {
        governance::forget_unavailable_device_exposure(app, room)?;
    }
    if !report
        .newly_admitted
        .iter()
        .any(|item| item.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
    {
        return Ok(());
    }
    peer.bundle_scan_after = None;
    peer.bundle_refill_due = Some(tokio::time::Instant::now());
    let state = governance::state(app, room)?;
    let local = app.scoped_rooms().local_account_id()?;
    if super::key_bundle_holders::is_holder(app, &state, local) {
        // A holder's scan, due now, fetches the whole bundle instead.
        return Ok(());
    }
    for admitted in &report.newly_admitted {
        if admitted.scope.kind != RoomScopeKind::CHANNEL_AUTHORITY {
            continue;
        }
        let scope = derive_room_scope_id(&admitted.scope)?;
        let Some(operation) = app
            .store()
            .room_scoped_durable_operation(scope, admitted.operation_id)
            .map_err(ScopedRoomError::from)?
        else {
            continue;
        };
        if let Ok(hub_core::room_scoped_control::DecodedRoomScopedControlAction::ChannelKeyEpoch(
            action,
        )) = hub_core::room_scoped_control::decode_room_scoped_control_action(&operation)
            && action.ext.key_bundle.is_some()
        {
            let epoch_id = hub_core::channel_key_epoch::derive_channel_key_epoch_id(&action.epoch)?;
            if let Some(epoch) = state.channel_key_epoch_by_id(action.epoch.channel_id, epoch_id)
                && let Some((original, grantor)) = super::key_bundle::original(app, &state, epoch)?
            {
                ask_bundle_header(queue, peer, epoch.clone(), original, grantor)?;
            }
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "The bounded part is bound to its room, signed writer, peer continuation, hash and index."
)]
fn receive_own_bundle_part(
    app: &Arc<HubApp>,
    room: RoomId,
    device: &DeviceKeyBundle,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    hash: [u8; 32],
    index: u16,
    bytes: &[u8],
) -> Result<(), ScopedSyncError> {
    let Some(pending) = peer.bundle_headers.get(&hash) else {
        return Ok(());
    };
    let Some((epoch, action, grantor)) =
        super::key_bundle::pending_epoch(app, room, hash, pending)?
    else {
        release_bundle_request(peer, hash);
        refill_bundle_headers(app, room, queue, peer, tokio::time::Instant::now())?;
        return Ok(());
    };
    if index == 0 {
        // A repeated header is not progress and must not keep an unavailable
        // chunk's slot alive forever by resetting its retry deadline.
        if peer
            .bundle_headers
            .get(&hash)
            .is_some_and(|pending| pending.header.is_some())
        {
            return Ok(());
        }
        let Ok(header) = decode_canonical_body::<hub_core::key_bundle::KeyBundleHeader>(bytes)
        else {
            return Ok(());
        };
        let verified = match (action.as_ref(), grantor) {
            (Some(action), Some(grantor)) => {
                super::key_bundle::verified_header(&header, bytes, &epoch, action, grantor)
            }
            _ => super::key_bundle::verified_header_for_commitment(
                &header,
                bytes,
                &epoch,
                &pending.commitment,
                None,
            ),
        };
        if !verified {
            return Ok(());
        }
        let Some(chunk) = header.chunk_for(device.device_id()) else {
            release_bundle_request(peer, hash);
            refill_bundle_headers(app, room, queue, peer, tokio::time::Instant::now())?;
            return Ok(());
        };
        let part = u16::try_from(chunk + 1)
            .map_err(|_| ScopedSyncError::Protocol("bundle part index overflow"))?;
        let parts = hub_core::room_scoped_session::RoomScopedKeyBundleParts::new(vec![part])?;
        if queue.enqueue_bulk(RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::KeyBundleFetch { hash, parts },
        })? && let Some(pending) = peer.bundle_headers.get_mut(&hash)
        {
            pending.header = Some(header);
            schedule_bundle_retry(peer, hash, tokio::time::Instant::now(), 0);
        }
        return Ok(());
    }
    let Some(header) = peer
        .bundle_headers
        .get(&hash)
        .and_then(|pending| pending.header.as_ref())
    else {
        return Ok(());
    };
    let chunk_index = usize::from(index - 1);
    if header.chunk_for(device.device_id()) != Some(chunk_index) {
        return Ok(());
    }
    let Ok(chunk) = decode_canonical_body::<hub_core::key_bundle::KeyBundleChunk>(bytes) else {
        return Ok(());
    };
    let Some(part) =
        super::key_bundle::own_part(header, &chunk, chunk_index, bytes, device.device_id())
    else {
        return Ok(());
    };
    let state = governance::state(app, room)?;
    let key = match (action.as_ref(), grantor) {
        (Some(_), Some(_)) => super::key_bundle::open_part(app, device, &state, &epoch, &part)?,
        _ => super::key_bundle::open_part_with_commitment(
            app,
            device,
            &state,
            &epoch,
            &part,
            &pending.commitment,
        )?,
    };
    let Some(key) = key else {
        return Ok(());
    };
    super::key_bundle::note_verified_own_chunk(app, &state, &epoch, header, &chunk, bytes)?;
    keep_own_part(app, room, &epoch, header.line_id, &part, key)?;
    // HPKE and key commitment were checked against the effective ORIGINAL,
    // not merely a transport receipt. The resolver rechecks ORIGINAL before
    // any cached key is used; stored ciphertext also survives restart.
    release_bundle_request(peer, hash);
    refill_bundle_headers(app, room, queue, peer, tokio::time::Instant::now())?;
    Ok(())
}

#[cfg(test)]
pub(super) struct BundleReadProbe(PeerKnowledge);
#[cfg(test)]
impl BundleReadProbe {
    pub(super) fn new() -> Self {
        Self(PeerKnowledge::default())
    }
    pub(super) fn request(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        request_current_bundle_headers(app, room, queue, &mut self.0)
    }
    pub(super) fn retry_due(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        device: &DeviceKeyBundle,
        queue: &WriterQueue,
        now: tokio::time::Instant,
    ) -> Result<(), ScopedSyncError> {
        drive_bundle_due(app, room, device, queue, &mut self.0, now)
    }
    pub(super) fn next_due(&self) -> Option<tokio::time::Instant> {
        next_bundle_due(&self.0)
    }
    pub(super) fn pending_count(&self) -> usize {
        self.0.bundle_headers.len()
    }
    pub(super) fn holder_active(&self) -> bool {
        self.0.holder_fetch.is_some()
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "The test receiver binds exact room, author, writer queue and part identity to its continuation."
    )]
    pub(super) fn receive(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        device: &DeviceKeyBundle,
        queue: &WriterQueue,
        hash: [u8; 32],
        index: u16,
        bytes: &[u8],
    ) -> Result<(), ScopedSyncError> {
        receive_bundle_part(app, room, device, queue, &mut self.0, hash, index, bytes)
    }
}

#[cfg(test)]
pub(super) fn serve_bundle_parts_for_test(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    queue: &WriterQueue,
    hash: [u8; 32],
    parts: &[u16],
) -> Result<(), ScopedSyncError> {
    serve_key_bundle_parts_now(app, room_id, peer_account_id, queue, hash, parts)
}

struct HistorySession {
    app: std::sync::Weak<HubApp>,
    room: RoomId,
    id: u64,
}
impl HistorySession {
    fn new(app: &Arc<HubApp>, room: RoomId, peer: AccountId) -> Self {
        let id = app.scoped_room_runtime.history_backfill().register(
            room,
            peer,
            tokio::time::Instant::now(),
        );
        Self {
            app: Arc::downgrade(app),
            room,
            id,
        }
    }
}
impl Drop for HistorySession {
    fn drop(&mut self) {
        if let Some(app) = self.app.upgrade() {
            app.scoped_room_runtime
                .history_backfill()
                .unregister(self.room, self.id);
        }
    }
}

async fn wait_history_due(due: Option<tokio::time::Instant>) {
    if let Some(due) = due {
        tokio::time::sleep_until(due).await;
    } else {
        std::future::pending::<()>().await;
    }
}

/// Drives this session's ranged history ([`drive_ranged_history_store`]),
/// then asks its peer for what a page that cannot land yet waits on: its
/// authors' authorities, as an ordinary admission's pending operations are
/// asked for ([`request_authorities`]), and the governance it references,
/// through the room's repairs. A page is never buffered, so no other
/// admission asks for them; once they arrive the parked page is tried again
/// ([`super::history_backfill::Book::source_event`]).
fn drive_ranged_history(
    app: &Arc<HubApp>,
    room: RoomId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    repair: &RepairSession,
    authority_relay: &mut AuthorityRelayState,
) -> Result<(), ScopedSyncError> {
    let waits = crate::run_store_work(|| drive_ranged_history_store(app, room, queue, peer))?;
    request_authorities(app, room, queue, waits.authors, authority_relay)?;
    repair.want_operations(
        waits
            .references
            .into_iter()
            .map(|(scope, operation_id)| (Some(scope), operation_id)),
    );
    Ok(())
}

/// What the page a history drive parked waits on that this session's peer
/// may bring ([`drive_ranged_history`]): the authors whose authority it
/// lacks, and the governance operations it references.
#[derive(Debug, Default)]
struct HistoryWaits {
    authors: BTreeSet<AccountId>,
    references: Vec<(RoomScopeIdBody, RoomOperationId)>,
}

impl HistoryWaits {
    /// What `pending`, a waiting page's own operations, wait on. A writer
    /// lane's position is the pass's own to bring -- a chain this device
    /// holds nothing of waits for its seed -- never asked for by id, and the
    /// local account's own authority lags only until account sync brings
    /// it, as [`inbound_outcome`] says.
    fn of(
        app: &Arc<HubApp>,
        pending: &[admission::ScopedAdmissionPending],
        peer: &PeerKnowledge,
    ) -> Result<Self, ScopedSyncError> {
        let local = app
            .scoped_rooms()
            .local_account_id()
            .map_err(ScopedSyncError::App)?;
        let mut waits = Self::default();
        let mut asked = BTreeSet::new();
        for pending in pending {
            match &pending.reason {
                admission::ScopedAdmissionPendingReason::UnknownAuthorAuthority { account_id } => {
                    waits.authors.insert(*account_id);
                }
                admission::ScopedAdmissionPendingReason::StaleAuthorAuthority { account_id } => {
                    if *account_id != local {
                        waits.authors.insert(*account_id);
                    }
                }
                admission::ScopedAdmissionPendingReason::MissingReference { missing } => {
                    for (scope, operation_id) in missing {
                        if scope.kind != RoomScopeKind::WRITER_LANE
                            && peer.may_ask(operation_id)
                            && asked.insert(*operation_id)
                        {
                            waits.references.push((*scope, *operation_id));
                        }
                    }
                }
            }
        }
        Ok(waits)
    }
}

fn drive_ranged_history_store(
    app: &Arc<HubApp>,
    room: RoomId,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
) -> Result<HistoryWaits, ScopedSyncError> {
    let Some(id) = peer.history_session.as_ref().map(|session| session.id) else {
        return Ok(HistoryWaits::default());
    };
    let book = app.scoped_room_runtime.history_backfill();
    book.rearm(app, room)?;
    book.mirror_walk(app, room);
    if book.idle(room) {
        return Ok(HistoryWaits::default());
    }
    let now = tokio::time::Instant::now();
    book.source_event(app, room)?;
    #[cfg(feature = "swarm-hooks")]
    book.trace_state(app, room, None, "history_drive");
    if let Some((request, held)) = book.take_ready(room, id, now) {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::HistoryReceive);
        let admissible = match super::history_backfill::validate_page(
            app,
            room,
            &request,
            &held.page,
            &held.not_understood,
        ) {
            Ok(admissible) => admissible,
            Err(error @ ScopedSyncError::App(ScopedRoomError::Pending { .. })) => {
                #[cfg(feature = "swarm-hooks")]
                super::sync_trace::state(
                    Some(room),
                    Some(request.channel),
                    "history_validate_pending",
                    &(request.session, request.nonce, &error),
                );
                let current_window = app
                    .store()
                    .room_scoped_history_window(room)
                    .map_err(ScopedRoomError::from)?;
                let current_cursor = app
                    .store()
                    .room_scoped_backfill_cursor(room, request.channel)
                    .map_err(ScopedRoomError::from)?;
                if current_window != request.window
                    || (request.chain.is_none() && current_cursor != request.cursor)
                    || super::history_backfill::to_start(app, room, current_window) != request.full
                {
                    book.settled(room, id, request.nonce, false, &[]);
                } else {
                    // Reuse entitled objects-only transport. A missing object
                    // is availability, not an empty-page completion.
                    peer.want_pull(request.topic, RoomScopedTopicPullPart::OBJECTS);
                    book.park(app, room, &request, held, now, &error)?;
                }
                return Ok(HistoryWaits::default());
            }
            Err(error) => return Err(error),
        };
        // A peer that cannot link a run now skips it and the cursor falls;
        // the chain pull fills any hole it leaves.
        let chain_job = request.job;
        let chain_next = held.page.next;
        let chain_within = held.page.ext.within;
        let chain_ops = held.page.operations.len();
        let objects = held
            .page
            .objects
            .as_slice()
            .iter()
            .map(|object| RoomScopedAdmissionObject {
                commitment: object.commitment.clone(),
                ciphertext: object.ciphertext.as_slice().to_vec(),
            })
            .collect();
        match app.scoped_rooms().admit_history_page(
            room,
            request.peer,
            admissible.operations,
            objects,
            admissible.context,
        ) {
            Ok(admission::HistoryPageAdmission::Landed) => {
                if let Some(job) = chain_job {
                    book.chain_admitted(
                        app,
                        room,
                        job,
                        id,
                        request.since,
                        chain_next,
                        chain_within,
                        chain_ops,
                    )?;
                    book.settled(room, id, request.nonce, false, &[]);
                } else {
                    // The cursor as it landed: under `All` a finished pass
                    // leaves none.
                    let done = app
                        .store()
                        .room_scoped_backfill_cursor(room, request.channel)
                        .map_err(ScopedRoomError::from)?
                        .is_none_or(|cursor| cursor.done);
                    book.settled(room, id, request.nonce, done, held.page.floors.as_slice());
                    if done {
                        book.finished_pass(app, room, request.channel, id, request.since)?;
                    }
                }
                #[cfg(feature = "swarm-hooks")]
                book.trace_state(app, room, Some(request.channel), "history_admit_ok");
            }
            // Its sources (governance, authority, an anchor's heads) are
            // not all here yet: the page waits for them, which this session
            // asks its peer for, then for another session
            // ([`super::history_backfill::Book::park`]).
            Ok(admission::HistoryPageAdmission::Waits(pending)) => {
                #[cfg(feature = "swarm-hooks")]
                super::sync_trace::state(
                    Some(room),
                    Some(request.channel),
                    "history_admit_pending",
                    &(request.session, request.nonce, &pending),
                );
                let waits = HistoryWaits::of(app, &pending, peer)?;
                // The first operation waiting, or none: this device's state.
                let why = pending.first().map(|waiting| &waiting.reason);
                book.park(app, room, &request, held, now, &why)?;
                return Ok(waits);
            }
            Err(error) => return Err(error.into()),
        }
    }
    for topic in book.fallback(room) {
        peer.want_pull(topic, RoomScopedTopicPullPart::ALL);
    }
    // A mirror's next channels, once a settled page left none selected.
    book.mirror_walk(app, room);
    let _accepted = book.request(app, room, id, queue, tokio::time::Instant::now())?;
    Ok(HistoryWaits::default())
}

/// A history session's reading side, driven by hand. Its peer's authority
/// requests go to the queue it is driven with, as a session's do; the
/// governance it would ask the room's repairs for is kept
/// ([`Self::wanted_references`]).
#[cfg(test)]
pub(super) struct HistoryReadProbe(
    PeerKnowledge,
    AuthorityRelayState,
    Vec<(RoomScopeIdBody, RoomOperationId)>,
);
#[cfg(test)]
impl HistoryReadProbe {
    pub(super) fn new(app: &Arc<HubApp>, room: RoomId, peer: AccountId) -> Self {
        Self(
            PeerKnowledge {
                history_session: Some(HistorySession::new(app, room, peer)),
                ..Default::default()
            },
            AuthorityRelayState::default(),
            Vec::new(),
        )
    }
    /// [`drive_ranged_history`], bar the room's repairs.
    fn run(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        let waits =
            crate::run_store_work(|| drive_ranged_history_store(app, room, queue, &mut self.0))?;
        request_authorities(app, room, queue, waits.authors, &mut self.1)?;
        self.2.extend(waits.references);
        Ok(())
    }
    /// The governance a parked page's waits asked the room's repairs for.
    pub(super) fn wanted_references(&self) -> &[(RoomScopeIdBody, RoomOperationId)] {
        &self.2
    }
    pub(super) fn select(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        channel: RoomChannelId,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        assert!(
            app.scoped_room_runtime
                .history_backfill()
                .select(room, channel, 0)?
        );
        self.run(app, room, queue)
    }
    pub(super) fn receive(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        queue: &WriterQueue,
        page: hub_core::room_scoped_session::RoomScopedHistoryPage,
    ) -> Result<bool, ScopedSyncError> {
        self.receive_with_not_understood(app, room, queue, page, Vec::new())
    }
    /// [`Self::receive`] with the operations the tolerant read left out.
    pub(super) fn receive_with_not_understood(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        queue: &WriterQueue,
        page: hub_core::room_scoped_session::RoomScopedHistoryPage,
        not_understood: Vec<RoomOperationId>,
    ) -> Result<bool, ScopedSyncError> {
        let id = self.0.history_session.as_ref().unwrap().id;
        let accepted = app.scoped_room_runtime.history_backfill().receive(
            room,
            id,
            page,
            not_understood,
            tokio::time::Instant::now(),
        )?;
        self.run(app, room, queue)?;
        Ok(accepted)
    }
    pub(super) fn due(&self, app: &Arc<HubApp>, room: RoomId) -> Option<tokio::time::Instant> {
        app.scoped_room_runtime.history_backfill().next_due(
            room,
            self.0.history_session.as_ref().unwrap().id,
            tokio::time::Instant::now(),
        )
    }
    pub(super) fn drive(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        self.run(app, room, queue)
    }
    pub(super) fn unsupported(&mut self, app: &Arc<HubApp>, room: RoomId) {
        app.scoped_room_runtime
            .history_backfill()
            .unsupported(room, self.0.history_session.as_ref().unwrap().id);
    }
}

#[cfg(test)]
mod local_wait_tests {
    use super::*;
    use hub_store::PeerGovernanceStoreError;

    /// SYNC-ROBUST: only this device's own unfinished work keeps the session;
    /// a protocol violation, a closed link and a missing Space end it as ever.
    #[tokio::test(start_paused = true)]
    async fn only_a_local_wait_keeps_the_session_and_holds_its_timed_steps_off() {
        for waiting in [
            ScopedRoomError::Pending { missing: 0 },
            ScopedRoomError::ActionAdmissionUnavailable,
            ScopedRoomError::PeerGovernance(PeerGovernanceStoreError::FrontierChanged),
            ScopedRoomError::PeerGovernance(PeerGovernanceStoreError::RefreshInProgress),
        ] {
            let mut wait = LocalWait::default();
            let now = tokio::time::Instant::now();
            assert_eq!(wait.until(now), None);
            let kept = wait.keep::<()>("test", Err(waiting.into()));
            assert!(matches!(kept, Ok(None)), "the session goes on");
            let until = wait.until(now).expect("the timed steps hold off");
            assert_eq!(until, now + SCOPED_SYNC_LOCAL_WAIT);
            assert_eq!(wait.until(until), None, "and are due again after");
        }
        for ending in [
            ScopedSyncError::Protocol("a peer's violation"),
            ScopedSyncError::TaskPanicked,
            ScopedSyncError::App(ScopedRoomError::SpaceNotFound {
                room_id: RoomId::from_bytes([1; 32]),
            }),
            ScopedSyncError::App(ScopedRoomError::PeerGovernance(
                PeerGovernanceStoreError::InvalidEvidence,
            )),
        ] {
            let mut wait = LocalWait::default();
            assert!(wait.keep::<()>("test", Err(ending)).is_err());
            assert_eq!(wait.until(tokio::time::Instant::now()), None);
        }
        let mut wait = LocalWait::default();
        assert!(matches!(wait.keep("test", Ok(7)), Ok(Some(7))));
        assert_eq!(wait.until(tokio::time::Instant::now()), None);
    }

    /// Two sessions relaying one account's authority at once: the merge that
    /// lost runs again on what the other left, a bounded number of times,
    /// and any other failure is final at once.
    #[test]
    fn a_merge_another_writer_overtook_runs_again_within_a_bound() {
        let mut runs = 0;
        let merged = crate::scoped_room::merge_over_changes(|| {
            runs += 1;
            if runs < 3 {
                Err(PeerGovernanceStoreError::FrontierChanged)
            } else {
                Ok(runs)
            }
        });
        assert!(matches!(merged, Ok(3)));
        let mut runs = 0;
        let lost = crate::scoped_room::merge_over_changes::<()>(|| {
            runs += 1;
            Err(PeerGovernanceStoreError::FrontierChanged)
        });
        assert!(matches!(
            lost,
            Err(PeerGovernanceStoreError::FrontierChanged)
        ));
        assert_eq!(runs, 4);
        let mut runs = 0;
        let refused = crate::scoped_room::merge_over_changes::<()>(|| {
            runs += 1;
            Err(PeerGovernanceStoreError::InvalidEvidence)
        });
        assert!(refused.is_err());
        assert_eq!(runs, 1);
    }
}

#[cfg(test)]
mod heads_round_tests {
    use super::*;

    #[test]
    fn many_empty_heads_frames_keep_session_scope_bookkeeping_bounded() {
        let mut peer = PeerKnowledge::default();
        let mut last = None;
        for index in 1..=SCOPED_SYNC_MAX_TRACKED_HEADS * 8 {
            let mut channel = [0; 32];
            channel[..8].copy_from_slice(&(index as u64).to_be_bytes());
            let scope = RoomScopeIdBody {
                version: hub_core::wire::WireVersion::new(),
                kind: RoomScopeKind::CHANNEL_AUTHORITY,
                room_id: RoomId::from_bytes([1; 32]),
                channel_id: Some(hub_core::ids::RoomChannelId::from_bytes(channel)),
                subject_account_id: None,
                authority_grant_id: None,
            };
            scope.validate_shape().unwrap();
            let scope_id = derive_room_scope_id(&scope).unwrap();
            let topic = derive_room_scoped_gossip_topic(&scope).unwrap();
            // The same bookkeeping an empty Heads page runs in handle_heads,
            // before returning without operation lookups or authority checks.
            peer.unprompted_heads(scope_id, topic, 0);
            peer.note_scope_heads(scope_id, RoomScopeKind::CHANNEL_AUTHORITY, 0, &[]);
            assert!(peer.heads_rounds.len() <= SCOPED_SYNC_MAX_TRACKED_HEADS);
            assert!(peer.scope_heads.len() <= SCOPED_SYNC_MAX_TRACKED_HEADS);
            last = Some((scope_id, topic));
        }
        assert_eq!(peer.heads_rounds.len(), SCOPED_SYNC_MAX_TRACKED_HEADS);
        let (scope_id, topic) = last.unwrap();
        for _ in 0..SCOPED_SYNC_MAX_TRACKED_HEADS * 2 {
            assert!(peer.unprompted_heads(scope_id, topic, 0));
            assert!(peer.unprompted_heads(scope_id, topic, 1));
            peer.note_scope_heads(scope_id, RoomScopeKind::CHANNEL_AUTHORITY, 0, &[]);
        }
        assert_eq!(peer.heads_rounds.len(), SCOPED_SYNC_MAX_TRACKED_HEADS);
        assert_eq!(peer.scope_heads.len(), SCOPED_SYNC_MAX_TRACKED_HEADS);
    }
    #[test]
    fn an_honest_peer_with_many_writer_lanes_keeps_early_rounds_and_limits_later_nudges() {
        let mut peer = PeerKnowledge::default();
        let mut tracked = Vec::new();
        for index in 1..=SCOPED_SYNC_MAX_TRACKED_HEADS + 128 {
            let mut writer = [0; 32];
            writer[..8].copy_from_slice(&(index as u64).to_be_bytes());
            let scope = RoomScopeIdBody {
                version: hub_core::wire::WireVersion::new(),
                kind: RoomScopeKind::WRITER_LANE,
                room_id: RoomId::from_bytes([1; 32]),
                channel_id: Some(hub_core::ids::RoomChannelId::from_bytes([2; 32])),
                subject_account_id: Some(AccountId::from_bytes(writer)),
                authority_grant_id: Some(RoomOperationId::from_bytes(writer)),
            };
            scope.validate_shape().unwrap();
            let id = derive_room_scope_id(&scope).unwrap();
            let nudge = peer.unprompted_heads(id, None, 0);
            if index <= SCOPED_SYNC_MAX_TRACKED_HEADS {
                assert!(!nudge);
                tracked.push(id);
            } else {
                assert!(
                    nudge,
                    "untracked overflow must not amplify pulls into fan-out"
                );
                assert!(!peer.heads_rounds.contains_key(&id));
                assert!(peer.unprompted_heads(id, None, 1));
            }
            peer.note_scope_heads(id, scope.kind, 0, &[]);
        }
        let first_key = *tracked.iter().min().unwrap();
        assert!(peer.heads_rounds.contains_key(&first_key));
        assert!(peer.unprompted_heads(first_key, None, 0));
        assert_eq!(peer.heads_rounds.len(), SCOPED_SYNC_MAX_TRACKED_HEADS);
        assert!(peer.scope_heads.is_empty());
        let governance = RoomScopeId::from_bytes([8; 32]);
        let head = RoomOperationId::from_bytes([9; 32]);
        peer.note_scope_heads(governance, RoomScopeKind::CHANNEL_AUTHORITY, 0, &[head]);
        assert!(peer.scope_heads[&governance].contains(&head));
    }
    #[tokio::test(start_paused = true)]
    async fn overflow_heads_answering_a_recent_digest_are_prompted_without_insertion() {
        let mut peer = PeerKnowledge::default();
        for index in 1..=SCOPED_SYNC_MAX_TRACKED_HEADS {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
            peer.unprompted_heads(RoomScopeId::from_bytes(bytes), None, 0);
        }
        let scope = RoomScopeId::from_bytes([0xff; 32]);
        let topic = RoomScopeId::from_bytes([0xfe; 32]);
        peer.digests_sent.insert(topic, tokio::time::Instant::now());
        assert!(!peer.unprompted_heads(scope, Some(topic), 0));
        assert!(!peer.unprompted_heads(scope, Some(topic), 1));
        assert_eq!(peer.heads_rounds.len(), SCOPED_SYNC_MAX_TRACKED_HEADS);
        assert!(!peer.heads_rounds.contains_key(&scope));
        tokio::time::advance(
            SCOPED_SYNC_DIGEST_ANSWER_WINDOW + std::time::Duration::from_millis(1),
        )
        .await;
        assert!(peer.unprompted_heads(scope, Some(topic), 0));
        assert_eq!(peer.heads_rounds.len(), SCOPED_SYNC_MAX_TRACKED_HEADS);
        assert!(!peer.heads_rounds.contains_key(&scope));
    }

    /// P-FORWARD-COMPAT: an operation the peer sent that this build does not
    /// know is never asked of the peer again -- by a heads round, a chase or
    /// an announcement -- so a window holding one is not pulled over and
    /// over; the record is bounded, the oldest leaving first.
    #[test]
    fn operations_not_understood_are_asked_for_no_more_within_a_bound() {
        let mut peer = PeerKnowledge::default();
        let id = |index: usize| {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
            RoomOperationId::from_bytes(bytes)
        };
        assert!(peer.may_ask(&id(1)));
        peer.note_not_understood(&[id(1), id(2), id(1)]);
        assert!(!peer.may_ask(&id(1)));
        assert!(!peer.may_ask(&id(2)));
        assert!(peer.may_ask(&id(3)));
        assert_eq!(peer.not_understood_order.len(), 2);
        let more: Vec<_> = (3..=SCOPED_SYNC_PEER_NOT_UNDERSTOOD_CAPACITY + 1)
            .map(id)
            .collect();
        peer.note_not_understood(&more);
        assert_eq!(
            peer.not_understood.len(),
            SCOPED_SYNC_PEER_NOT_UNDERSTOOD_CAPACITY
        );
        assert_eq!(
            peer.not_understood_order.len(),
            SCOPED_SYNC_PEER_NOT_UNDERSTOOD_CAPACITY
        );
        assert!(peer.may_ask(&id(1)), "the oldest left first");
        assert!(!peer.may_ask(&id(2)));
        assert!(!peer.may_ask(&id(SCOPED_SYNC_PEER_NOT_UNDERSTOOD_CAPACITY + 1)));
    }
}

#[cfg(test)]
mod arrival_changes_tests {
    use super::*;
    use crate::scoped_room::admission::{
        ScopedAdmissionPending, ScopedAdmissionPendingReason, ScopedAdmissionRejectReason,
        ScopedAdmissionRejection, ScopedAdmissionReport, ScopedNewlyAdmitted,
    };

    /// R5: of an arrival, only what admission newly admitted or newly left
    /// pending counts as stored; a repeat of an operation the buffer held
    /// already does not.
    #[test]
    fn only_newly_pending_and_newly_admitted_count_as_stored() {
        let id = |byte: u8| RoomOperationId::from_bytes([byte; 32]);
        let pending = |byte: u8| ScopedAdmissionPending {
            operation_id: id(byte),
            reason: ScopedAdmissionPendingReason::MissingReference { missing: vec![] },
        };
        let scope = RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        };
        let report = ScopedAdmissionReport {
            admitted: vec![id(1)],
            pending: vec![pending(2), pending(3)],
            rejected: vec![ScopedAdmissionRejection {
                operation_id: id(4),
                reason: ScopedAdmissionRejectReason::WrongRoom,
            }],
            newly_admitted: vec![ScopedNewlyAdmitted {
                operation_id: id(1),
                scope,
                author_account_id: AccountId::from_bytes([9; 32]),
            }],
            newly_pending: vec![id(2)],
            lane_gaps: vec![],
        };
        let received = [id(1), id(2), id(3), id(4)];
        let (held, stored) = arrival_changes(&received, &report);
        assert_eq!(held, vec![id(1), id(2), id(3)]);
        assert_eq!(stored, vec![id(1), id(2)], "a held repeat is not stored");
    }
}

/// Keeps this device's verified own part of `epoch` and its opened key, and
/// tells the UI the channel can read.
fn keep_own_part(
    app: &Arc<HubApp>,
    room: RoomId,
    epoch: &hub_room::ScopedChannelKeyEpoch,
    line: hub_core::ids::RoomChannelId,
    part: &hub_store::RoomScopedKeyPart,
    key: hub_crypto::ChannelEpochKey,
) -> Result<(), ScopedSyncError> {
    app.store()
        .put_room_scoped_key_part(room, line, epoch.epoch_id, part)
        .map_err(ScopedRoomError::from)?;
    app.scoped_room_runtime.note_seal_written(room);
    app.scoped_room_runtime
        .cache_channel_epoch_key(epoch.epoch_id, key);
    // Holders review finding 6: a newer Space root this device now holds
    // covers the older roots' own parts once their grace is over.
    if let Ok(state) = governance::state(app, room)
        && let Some(now_ms) = super::session_runtime::current_time_ms()
        && let Err(error) =
            super::audience_keys::prune_covered_root_parts(app, &state, epoch, now_ms)
    {
        tracing::debug!(room = ?room, ?error, "scoped key parts: pruning covered roots failed");
    }
    let account = app.scoped_rooms().local_account_id()?;
    let _ = app.publish_state_invalidation(
        account,
        [crate::StateInvalidationScope::SpaceChannel {
            room_id: room,
            channel_id: line,
        }],
    );
    Ok(())
}

/// Asks for a holder of `hash` this device's session peers did not serve
/// (`super::key_bundle_holders::holder_to_dial`): other holders first, the
/// sealer last.
fn dial_bundle_holder(
    app: &Arc<HubApp>,
    state: &hub_room::GovernanceState,
    local: AccountId,
    device: &DeviceKeyBundle,
    epoch: &hub_room::ScopedChannelKeyEpoch,
    hash: [u8; 32],
) {
    let introductions = app.scoped_room_runtime.introductions();
    let round = introductions.next_bundle_round(hash);
    if let Some(account) = super::key_bundle_holders::holder_to_dial(
        state,
        local,
        device.device_id(),
        epoch,
        hash,
        round,
    ) {
        introductions.request(local, state.room_id(), vec![account]);
    }
}

/// Routes one served bundle part: to this session's whole-bundle fetch when
/// it is for that bundle, else to this device's own-part request.
#[expect(
    clippy::too_many_arguments,
    reason = "The bounded part is bound to its room, signed writer, peer continuation, hash and index."
)]
fn receive_bundle_part(
    app: &Arc<HubApp>,
    room: RoomId,
    device: &DeviceKeyBundle,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    hash: [u8; 32],
    index: u16,
    bytes: &[u8],
) -> Result<(), ScopedSyncError> {
    if peer
        .holder_fetch
        .as_ref()
        .is_some_and(|fetch| fetch.hash() == hash)
    {
        return receive_holder_part(app, room, device, queue, peer, index, bytes);
    }
    receive_own_bundle_part(app, room, device, queue, peer, hash, index, bytes)
}

/// Starts this session's whole-bundle fetch of `epoch`'s bundle: asks the
/// peer for the header. Nothing starts when the device already runs
/// [`super::key_bundle_holders::MAX_CONCURRENT_HOLDER_FETCHES`] fetches or the
/// queue refuses the ask.
fn start_holder_fetch(
    app: &Arc<HubApp>,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    epoch: hub_room::ScopedChannelKeyEpoch,
    commitment: hub_core::room_scoped_control::ChannelKeyBundleCommitment,
    max_bytes: u64,
    now: tokio::time::Instant,
) -> Result<(), ScopedSyncError> {
    let Some(slot) = app.scoped_room_runtime.holder_fetch_slots().take() else {
        return Ok(());
    };
    let parts = hub_core::room_scoped_session::RoomScopedKeyBundleParts::new(vec![0])?;
    if queue.enqueue_bulk(RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::KeyBundleFetch {
            hash: commitment.hash,
            parts,
        },
    })? {
        let deadline = now + super::key_bundle_holders::HOLDER_FETCH_PATIENCE;
        peer.holder_fetch = Some(super::key_bundle_holders::HolderFetch {
            epoch,
            commitment,
            header: None,
            chunks: Vec::new(),
            received: 0,
            asked: Vec::new(),
            deadline,
            due: deadline,
            max_bytes,
            _slot: slot,
        });
    }
    Ok(())
}

/// Asks for the fetch's next batch of chunks, if one is due. A refused ask
/// is retried a second later. The fetch's total deadline never moves.
fn ask_holder_batch(
    queue: &WriterQueue,
    fetch: &mut super::key_bundle_holders::HolderFetch,
    now: tokio::time::Instant,
) -> Result<(), ScopedSyncError> {
    let batch = fetch.next_batch();
    if batch.is_empty() {
        return Ok(());
    }
    let parts = hub_core::room_scoped_session::RoomScopedKeyBundleParts::new(batch)?;
    if queue.enqueue_bulk(RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::KeyBundleFetch {
            hash: fetch.hash(),
            parts,
        },
    })? {
        fetch.due = fetch.deadline;
    } else {
        fetch.asked.clear();
        fetch.due = (now + Duration::from_secs(1)).min(fetch.deadline);
    }
    Ok(())
}

/// One part of this session's whole-bundle fetch: the header is checked
/// against the epoch's commitment and issuer, each chunk against the header;
/// the complete bundle is held, and this device's own part taken from it.
fn receive_holder_part(
    app: &Arc<HubApp>,
    room: RoomId,
    device: &DeviceKeyBundle,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    index: u16,
    bytes: &[u8],
) -> Result<(), ScopedSyncError> {
    let now = tokio::time::Instant::now();
    let Some(fetch) = peer.holder_fetch.as_mut() else {
        return Ok(());
    };
    if index == 0 {
        if fetch.header.is_some() {
            return Ok(());
        }
        let Ok(header) = decode_canonical_body::<hub_core::key_bundle::KeyBundleHeader>(bytes)
        else {
            return Ok(());
        };
        if !super::key_bundle::verified_header_for_commitment(
            &header,
            bytes,
            &fetch.epoch,
            &fetch.commitment,
            None,
        ) {
            return Ok(());
        }
        if !fetch.accept_header(header, bytes.to_vec()) {
            return Ok(());
        }
    } else if !fetch.accept_chunk(usize::from(index - 1), bytes) {
        return Ok(());
    }
    if let Some(bundle) = fetch.complete() {
        let Some(fetch) = peer.holder_fetch.take() else {
            return Ok(());
        };
        finish_holder_fetch(app, room, device, &fetch, &bundle)?;
        peer.bundle_refill_due = Some(now);
        return refill_bundle_headers(app, room, queue, peer, now);
    }
    ask_holder_batch(queue, fetch, now)
}

/// Holds a complete, checked bundle and keeps this device's own part of it.
fn finish_holder_fetch(
    app: &Arc<HubApp>,
    room: RoomId,
    device: &DeviceKeyBundle,
    fetch: &super::key_bundle_holders::HolderFetch,
    bundle: &hub_core::key_bundle::KeyBundle,
) -> Result<(), ScopedSyncError> {
    let line = bundle.header.line_id;
    let state = governance::state(app, room)?;
    if state.is_archived() || state.is_channel_archived(line) {
        app.store()
            .delete_room_scoped_key_bundles_of_line(room, line)
            .map_err(ScopedRoomError::from)?;
        return Ok(());
    }
    let budget = super::key_bundle_holders::held_bundle_budget(&state, line);
    let _held = app
        .store()
        .put_room_scoped_key_bundle(
            room,
            line,
            bundle,
            u64::from(fetch.epoch.epoch_id_body.epoch),
            budget,
        )
        .map_err(ScopedRoomError::from)?;
    let Some(index) = bundle.header.chunk_for(device.device_id()) else {
        return Ok(());
    };
    let bytes = &bundle.chunks[index];
    let Ok(chunk) = decode_canonical_body::<hub_core::key_bundle::KeyBundleChunk>(bytes) else {
        return Ok(());
    };
    let Some(part) =
        super::key_bundle::own_part(&bundle.header, &chunk, index, bytes, device.device_id())
    else {
        return Ok(());
    };
    if app
        .store()
        .room_scoped_key_part(room, line, fetch.epoch.epoch_id)
        .map_err(ScopedRoomError::from)?
        .is_some()
    {
        return Ok(());
    }
    let Some(key) = super::key_bundle::open_part_with_commitment(
        app,
        device,
        &state,
        &fetch.epoch,
        &part,
        &fetch.commitment,
    )?
    else {
        return Ok(());
    };
    keep_own_part(app, room, &fetch.epoch, line, &part, key)
}

/// The whole-bundle fetch's deadline: a batch the queue refused is asked
/// again; a peer that stopped answering is given up on for this bundle, and
/// a holder is dialed instead.
fn drive_holder_fetch(
    app: &Arc<HubApp>,
    room: RoomId,
    device: &DeviceKeyBundle,
    queue: &WriterQueue,
    peer: &mut PeerKnowledge,
    now: tokio::time::Instant,
) -> Result<(), ScopedSyncError> {
    let Some(fetch) = peer.holder_fetch.as_mut() else {
        return Ok(());
    };
    if now >= fetch.deadline {
        // The total patience is spent: a peer that kept one batch arriving
        // just before each old deadline does not extend this fetch.
        let Some(fetch) = peer.holder_fetch.take() else {
            return Ok(());
        };
        let hash = fetch.hash();
        if peer.holder_skipped.len() < 64 {
            peer.holder_skipped.insert(hash);
        }
        let state = governance::state(app, room)?;
        let local = app.scoped_rooms().local_account_id()?;
        dial_bundle_holder(app, &state, local, device, &fetch.epoch, hash);
        peer.bundle_refill_due = Some(now);
        return Ok(());
    }
    if fetch.due > now {
        return Ok(());
    }
    if fetch.header.is_some() && fetch.asked.is_empty() {
        return ask_holder_batch(queue, fetch, now);
    }
    let Some(fetch) = peer.holder_fetch.take() else {
        return Ok(());
    };
    let hash = fetch.hash();
    if peer.holder_skipped.len() < 64 {
        peer.holder_skipped.insert(hash);
    }
    let state = governance::state(app, room)?;
    let local = app.scoped_rooms().local_account_id()?;
    dial_bundle_holder(app, &state, local, device, &fetch.epoch, hash);
    peer.bundle_refill_due = Some(now);
    Ok(())
}

#[cfg(test)]
mod serve_lane_tests {
    use super::*;

    fn topic_pull(topic: RoomScopeId) -> RoomScopedTopicPull {
        RoomScopedTopicPull {
            topic,
            part: RoomScopedTopicPullPart::ALL,
            tips: RoomScopedTopicPullTips::new(Vec::new()).expect("no tips"),
            tips_page: 0,
            last_tips_page: true,
            window: 1,
            continuation: false,
            objects_from: None,
            objects_until: None,
        }
    }

    /// External findings 5, C15: a pull that finds the pull lane full is answered at once,
    /// empty and not complete, instead of waiting behind slow pulls of other sessions.
    #[tokio::test]
    async fn a_full_pull_lane_answers_at_once() {
        let dir = tempfile::tempdir().expect("a data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let lane = Arc::clone(&app.scoped_room_runtime.serve_lanes.pulls);
        let held = Arc::clone(&lane)
            .acquire_many_owned(u32::try_from(PULL_SERVE_LANE).expect("a small lane"))
            .await
            .expect("every permit");
        let (queue, mut frames) = WriterQueue::new_for_test();
        let mut peer = PeerKnowledge::default();
        let topic = RoomScopeId::from_bytes([0x41; 32]);
        let served = tokio::time::timeout(
            Duration::from_secs(5),
            serve_topic_pull_off_worker(
                &app,
                RoomId::from_bytes([0x42; 32]),
                AccountId::from_bytes([0x43; 32]),
                &queue,
                &mut peer,
                topic_pull(topic),
            ),
        )
        .await;
        assert!(served.is_ok(), "a full lane answers at once");
        match frames.try_recv().expect("an answer").frame.kind {
            RoomScopedFrameKind::TopicPullEnd {
                topic: ended,
                sent: 0,
                complete: false,
            } => assert_eq!(ended, topic),
            other => panic!("expected an empty, incomplete end, got {other:?}"),
        }
        drop(held);
    }

    /// External findings 5, C15: a pull's blocking work holds its lane permit to its end, even
    /// when the session that asked for it ends first.
    #[tokio::test]
    async fn a_pull_holds_its_lane_permit_until_its_blocking_work_ends() {
        let dir = tempfile::tempdir().expect("a data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let lane = Arc::clone(&app.scoped_room_runtime.serve_lanes.pulls);
        let (release, gate) = std::sync::mpsc::channel();
        *app.scoped_room_runtime
            .serve_lanes
            .pull_gate
            .lock()
            .expect("the gate") = Some(gate);
        let session = tokio::spawn({
            let app = Arc::clone(&app);
            async move {
                let (queue, _frames) = WriterQueue::new_for_test();
                let mut peer = PeerKnowledge::default();
                let _ = serve_topic_pull_off_worker(
                    &app,
                    RoomId::from_bytes([0x52; 32]),
                    AccountId::from_bytes([0x53; 32]),
                    &queue,
                    &mut peer,
                    topic_pull(RoomScopeId::from_bytes([0x51; 32])),
                )
                .await;
            }
        });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while lane.available_permits() == PULL_SERVE_LANE {
            assert!(tokio::time::Instant::now() < deadline, "the pull starts");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        session.abort();
        let _ = session.await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            lane.available_permits(),
            PULL_SERVE_LANE - 1,
            "the blocking work still holds its permit after the session ended"
        );
        release.send(()).expect("release the work");
        while lane.available_permits() < PULL_SERVE_LANE {
            assert!(tokio::time::Instant::now() < deadline, "the work ends");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}
