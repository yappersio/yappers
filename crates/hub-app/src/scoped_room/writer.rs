//! SYNC-ROBUST (SR-A2, research recommendations 1 and 6): the writer queue of
//! one scoped sync session (`super::sync`), and the task that owns the
//! session's send stream. The design principle it serves:
//!
//! > Live delivery is best-effort; completeness is guaranteed by
//! > receiver-paced, resumable pull over per-chain positions; no amount of
//! > load ever closes a session.
//!
//! ## Why a queue at all
//!
//! ADR 0055 plan slice S26 found a bidirectional flow-control deadlock: a
//! session loop that wrote inline stopped reading while a slow peer held one
//! of its writes, and two such loops stopped each other for good. So the loop
//! never writes: it hands every frame to a [`WriterQueue`], which never
//! awaits the network, and one dedicated task ([`WriterQueue::start`]) writes
//! what the queue holds, in the order its classes set, for the rest of the
//! session.
//!
//! ## Classes
//!
//! Every frame belongs to one class, and every class declares what happens
//! when the peer reads slower than this side writes. No class closes the
//! session.
//!
//! - **C0 control** ([`WriterQueue::enqueue_control`]): heads digests, gossip
//!   announcements, grafts and prunes, the gossip driver's heads nudges,
//!   delivery evidence and voice states. Never dropped for being behind:
//!   coalesced instead, one pending frame per kind and topic -- a newer
//!   digest, graft, prune or nudge replaces the queued one, announcements and
//!   delivery evidence merge into it while the frame's bounds allow. Only
//!   what does not coalesce counts against [`SCOPED_SYNC_CONTROL_QUEUE_BUDGET_BYTES`],
//!   a memory cap no coalesced stream of hints reaches; past it a hint is
//!   dropped, and the next digest round covers it.
//! - **C1 requested replies and requests** ([`WriterQueue::enqueue_required`]
//!   for repair -- heads rounds, `WantOps` and their answers, authority
//!   relay, permits, pull requests, mention notices, and member profile
//!   cards and requests for them, which carry the names people see -- and
//!   [`WriterQueue::enqueue_bulk`] for the windows of a topic pull this side
//!   serves). Never dropped once queued. The peer paces them with its own
//!   requests; past [`SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES`] of both
//!   together, a memory cap far above what the pull's windows and `WantOps`
//!   rounds hold, a further reply is refused before it is queued, and the
//!   requester's own patience asks again.
//! - **C2 live pushes** ([`WriterQueue::enqueue_push`]): gossip pushes,
//!   stamped as they are queued. One still waiting past its deadline --
//!   [`FORWARDED_PUSH_DEADLINE`] for operations this device forwards,
//!   [`OWN_PUSH_DEADLINE`] for its own and for a graft's answer -- is dropped
//!   as the writer reaches it, and its operations are announced to the peer
//!   instead on the control class, so the peer still grafts, or pulls, what it
//!   lacks. A peer whose pushes wait past [`SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES`]
//!   is congested: every further push to it is refused, and the gossip
//!   driver announces instead, until its pushes have all been written. A
//!   graft's answer is taken while it is congested, up to
//!   [`LIVE_QUEUE_CAP_BYTES`].
//! - **Realtime** ([`WriterQueue::enqueue_realtime`]): the frames of a
//!   Yapp's live session (`super::app_live`). Best-effort by design: one
//!   still waiting past [`REALTIME_DEADLINE`] is dropped as the writer
//!   reaches it, and past [`REALTIME_QUEUE_CAP_BYTES`] a further one is
//!   refused. A frame larger than [`REALTIME_LARGE_FRAME_BYTES`] is taken
//!   only while fewer than [`REALTIME_LARGE_IN_FLIGHT`] realtime frames are
//!   in flight. A slow peer drops realtime frames; it never backs up sync.
//! - **C3 ephemeral** ([`WriterQueue::enqueue_live`]): presence, its gossip
//!   tree's frames, viewing notices and typing. A newer presence state or
//!   typing signal of the same device replaces the queued one; past
//!   [`EPHEMERAL_QUEUE_BUDGET_BYTES`] the oldest are dropped. They are the
//!   first thing shed. One page of a presence answer
//!   ([`WriterQueue::enqueue_answer`]) is the exception: its end tells the
//!   asker to go on after it, so its frames are never shed for others, and a
//!   later page replaces what still waits of it, end included.
//!
//! The writer takes C0 first, then realtime, then C1 repair, then C2, then
//! C1 bulk, then C3 -- except that every [`BULK_SHARE`]th frame goes to bulk while bulk
//! waits, so a catch-up always moves. Frames of one class keep their order.
//!
//! ## Closing
//!
//! A close frame ([`WriterQueue::enqueue_close`]) is the session's last: the
//! live, bulk and ephemeral classes are dropped at once, what waits in C0 and
//! C1 repair is written, then the close. Once the session drops its queue the
//! writer drains the same way and ends; the session waits a bounded time for
//! that, and a writer the peer still holds past it is aborted with whatever
//! it holds, the frame it is writing included.
//!
//! ## Authority loss
//!
//! Test round 1, N2: what waits here was queued under the authority the peer
//! held then, and it is never written once that authority is gone.
//!
//! - A topic the peer may no longer read -- a channel whose access it lost,
//!   or every topic of a Space it was removed from -- is withheld
//!   ([`WriterQueue::withhold_topics`], from the room's gossip driver, which
//!   follows who reads what): every waiting frame showing it is dropped,
//!   whatever its class, and no frame showing it is taken until the peer
//!   reads it again ([`WriterQueue::release_topics`]). A frame shows a topic
//!   when it names it, or a scope on it, or carries an operation of such a
//!   scope.
//! - A session ended for the peer's lost authority -- its account removed
//!   from the Space, or its device revoked -- is cut ([`WriterCut`]): every
//!   waiting frame is dropped, whatever its class, and the close is written
//!   next. A removed account's session first writes the denials that removed
//!   it ([`WriterCut::cut_after`]), withheld topic or not, so the device
//!   learns of its removal promptly over the session it had. The close is the
//!   same `DONE` a clean stop sends, so the peer's redial waits as after any
//!   stop, and a removed device that could not admit the denials then is
//!   served its removal notice (`super::join`).
//!
//! Either way, a frame the writer already took is finished first, so the
//! stream is not left mid-frame.
//!
//! ## Delivery evidence waits for the disk
//!
//! SP-4: what makes the session's peer show its message delivered -- an
//! `OpsAdmitted`, a heads round of one of the peer's writer lanes, a heads
//! digest -- may name operations this device admitted from a peer, which
//! reach its disk only with the relayed flusher's next flush
//! (`super::relayed_flush`). Such a frame is stamped as it is queued with the
//! relayed commits made so far, and the writer holds it aside, without
//! holding up the frames behind it, until that many are on disk
//! ([`WriterQueue::gate_evidence`]). A crash before then loses the frame with
//! the operations, so the peer never shows delivered what this device lost.
//! So does SW-16's reopen of the store's database in place after an I/O
//! error, which loses the relayed commits not on disk yet while the session
//! runs on: once the gate finds its store reopened, the writer cuts the queue
//! before it takes anything more -- no evidence it holds is ever written --
//! writes the `DONE` close and ends the session, and the next one states
//! afresh what the database holds.
//!
//! ## Dead peers
//!
//! A session closes only for a protocol or authorization violation, or for a
//! peer proven dead. The writer takes a peer that accepts no byte of a frame
//! for [`SCOPED_SYNC_WRITE_STALL_LIMIT`] (30 s) for dead, however long the
//! whole frame takes while bytes move: a slow reader is slow, not dead.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
    time::Duration,
};

use hub_core::{
    codec::encode_canonical_body,
    frame::encode_frame,
    ids::{AccountId, DeviceId, RoomOperationId, RoomScopeId},
    limits::{
        ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS, ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS,
        ROOM_SCOPED_SESSION_OPS_PUSH_BYTES,
    },
    message::MessageType,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_session::{
        RoomScopedAdmittedOpsList, RoomScopedCloseCode, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedGossipAnnouncement, RoomScopedGossipAnnouncements,
        derive_room_scoped_gossip_topic,
    },
    wire::WireVersion,
};
use hub_net::{GenericFrameIoError, ScopedSendStream};
use tokio::{
    io::AsyncWriteExt,
    sync::{Notify, mpsc},
    time::Instant,
};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::{relayed_flush::DurabilityGate, sync::ScopedSyncError};

/// The C2 bytes one peer's pushes may wait in before it counts as congested
/// and hears of further operations by announcement only: about a second of
/// a busy channel's pushes (50 messages a second of about 1.2 KiB each).
pub(super) const SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES: usize = 64 * 1024;

/// The most C2 bytes a queue holds at all, graft answers included.
const LIVE_QUEUE_CAP_BYTES: usize = 4 * SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES;

/// The memory cap on C1, repair and bulk together: four maximal `OpsPush`
/// frames, twice what every pull window a peer may have in flight holds
/// (`super::sync`'s own pull window bytes are derived from it).
pub(super) const SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES: usize =
    ROOM_SCOPED_SESSION_OPS_PUSH_BYTES * 4;

/// The memory cap on C0 frames that did not coalesce.
const SCOPED_SYNC_CONTROL_QUEUE_BUDGET_BYTES: usize = 256 * 1024;

/// The most C3 bytes a queue holds; the oldest leave first.
const EPHEMERAL_QUEUE_BUDGET_BYTES: usize = 128 * 1024;

/// The most bytes of states one page of a presence answer holds, unless one
/// account alone has more: half of what C3 may queue, so the other ephemeral
/// frames keep the rest while the page waits.
pub(super) const PRESENCE_ANSWER_PAGE_BYTES: usize = EPHEMERAL_QUEUE_BUDGET_BYTES / 2;

/// How long a push of operations this device forwards may wait for the
/// writer before it is dropped (rust-libp2p's forward deadline): past it,
/// the peer most likely has the operation from another neighbour.
const FORWARDED_PUSH_DEADLINE: Duration = Duration::from_secs(1);

/// How long a realtime frame may wait for the writer before it is dropped:
/// a play, pause or seek older than this is worse than none.
const REALTIME_DEADLINE: Duration = Duration::from_secs(1);

/// The most realtime bytes a queue holds: a full burst of two senders.
const REALTIME_QUEUE_CAP_BYTES: usize = 256 * 1024;

/// A realtime frame larger than this goes only to a peer with fewer than
/// [`REALTIME_LARGE_IN_FLIGHT`] realtime frames in flight.
pub(super) const REALTIME_LARGE_FRAME_BYTES: usize = 16 * 1024;

/// See [`REALTIME_LARGE_FRAME_BYTES`].
const REALTIME_LARGE_IN_FLIGHT: usize = 2;

/// How long a push of this device's own operations, or a graft's answer,
/// may wait (rust-libp2p's publish deadline).
const OWN_PUSH_DEADLINE: Duration = Duration::from_secs(5);

/// While bulk frames wait, every this-many-th frame the writer takes is one.
const BULK_SHARE: u32 = 4;

/// How long a peer may accept no byte of a frame before the writer takes it
/// for dead and ends the session: the QUIC idle timeout's order.
pub(super) const SCOPED_SYNC_WRITE_STALL_LIMIT: Duration = Duration::from_secs(30);

/// A frame's class (see the module doc's "Classes").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameClass {
    Control,
    Realtime,
    Repair,
    Live,
    Bulk,
    Ephemeral,
}

/// How many classes there are.
const CLASSES: usize = 6;

/// Every class, in the order the writer takes them (module doc "Classes").
const TAKE_ORDER: [FrameClass; CLASSES] = [
    FrameClass::Control,
    FrameClass::Realtime,
    FrameClass::Repair,
    FrameClass::Live,
    FrameClass::Bulk,
    FrameClass::Ephemeral,
];

impl FrameClass {
    const fn index(self) -> usize {
        match self {
            Self::Control => 0,
            Self::Repair => 1,
            Self::Live => 2,
            Self::Bulk => 3,
            Self::Ephemeral => 4,
            Self::Realtime => 5,
        }
    }
}

/// What a C0 or C3 frame coalesces by: one pending frame per key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameKey {
    /// A topic's heads digest.
    Digest(RoomScopeId),
    /// A topic's announcements.
    Announce(RoomScopeId),
    /// A topic's graft naming nothing, or its prune: which one the tree
    /// switches to.
    Tree(RoomScopeId),
    /// A graft naming one operation.
    Graft(RoomScopeId, RoomOperationId),
    /// One heads page of a scope.
    Heads(RoomScopeId, u16),
    /// Delivery evidence of one writer lane.
    Admitted(RoomScopeId),
    /// A request for a voice channel's states.
    VoiceRequest(RoomScopeId),
    /// One device's presence state on a topic.
    Presence(RoomScopeId, AccountId, DeviceId),
    /// One device's typing signal on a topic.
    Typing(RoomScopeId, AccountId, DeviceId),
}

impl FrameKey {
    /// What `frame` coalesces by, if anything.
    fn of(frame: &RoomScopedFrame) -> Option<Self> {
        match &frame.kind {
            RoomScopedFrameKind::HeadsDigest { topic, .. } => Some(Self::Digest(*topic)),
            RoomScopedFrameKind::GossipIHave { topic, .. } => Some(Self::Announce(*topic)),
            RoomScopedFrameKind::GossipGraft {
                topic,
                operation_id: Some(operation_id),
                ..
            } => Some(Self::Graft(*topic, *operation_id)),
            RoomScopedFrameKind::GossipGraft {
                topic,
                operation_id: None,
                ..
            }
            | RoomScopedFrameKind::GossipPrune { topic } => Some(Self::Tree(*topic)),
            RoomScopedFrameKind::Heads { scope, page, .. } => derive_room_scope_id(scope)
                .ok()
                .map(|scope_id| Self::Heads(scope_id, *page)),
            RoomScopedFrameKind::OpsAdmitted { scope, .. } => {
                derive_room_scope_id(scope).ok().map(Self::Admitted)
            }
            RoomScopedFrameKind::VoiceStateRequest { topic } => Some(Self::VoiceRequest(*topic)),
            RoomScopedFrameKind::PresenceState { topic, states } => match states.as_slice() {
                [state] => Some(Self::Presence(
                    *topic,
                    state.unsigned.account_id,
                    state.unsigned.device_id,
                )),
                _ => None,
            },
            RoomScopedFrameKind::PresencePush { topic, entries } => match entries.as_slice() {
                [entry] => Some(Self::Presence(
                    *topic,
                    entry.state.unsigned.account_id,
                    entry.state.unsigned.device_id,
                )),
                _ => None,
            },
            RoomScopedFrameKind::Typing { topic, signal } => Some(Self::Typing(
                *topic,
                signal.unsigned.account_id,
                signal.unsigned.device_id,
            )),
            _ => None,
        }
    }
}

/// One frame queued for the writer task, with the encoded length charged to
/// its class until the writer has written it (or given up), and, for a C2
/// push, when it expires unsent.
pub(super) struct QueuedFrame {
    pub(super) frame: RoomScopedFrame,
    encoded_len: usize,
    class: FrameClass,
    key: Option<FrameKey>,
    expires_at: Option<Instant>,
    /// SP-4: for delivery evidence, the relayed commits made when it was
    /// queued, which must be on disk before it is written (module doc
    /// "Delivery evidence waits for the disk").
    durable_mark: Option<u64>,
    /// Part of a presence answer's page (module doc "Classes", C3).
    answer: bool,
}

impl QueuedFrame {
    fn new(frame: RoomScopedFrame, class: FrameClass) -> Result<Self, ScopedSyncError> {
        let encoded_len = encode_canonical_body(&frame)?.len();
        let key = match class {
            FrameClass::Control | FrameClass::Ephemeral => FrameKey::of(&frame),
            FrameClass::Repair | FrameClass::Live | FrameClass::Bulk | FrameClass::Realtime => None,
        };
        Ok(Self {
            frame,
            encoded_len,
            class,
            key,
            expires_at: None,
            durable_mark: None,
            answer: false,
        })
    }
}

/// What one queue holds; see the module doc.
#[derive(Default)]
struct QueueState {
    /// Waiting frames, per class, oldest first.
    queues: [VecDeque<QueuedFrame>; CLASSES],
    /// Bytes queued and not yet written, per class: a frame the writer took
    /// counts until it is written.
    outstanding: [usize; CLASSES],
    /// C2 went past its soft budget and has not drained since.
    live_congested: bool,
    /// The close frame, once the session asked for one.
    close: Option<QueuedFrame>,
    /// A close was asked for: nothing more is taken.
    closing: bool,
    /// Every handle on the queue is gone: nothing more comes.
    released: bool,
    /// The writer took the close frame: it ends.
    finished: bool,
    /// Frames the writer took since it last took a bulk one.
    since_bulk: u32,
    /// Topics the peer may no longer read: no frame showing one is taken
    /// (module doc "Authority loss").
    withheld: BTreeSet<RoomScopeId>,
    /// SP-4: delivery evidence taken before the relayed commits it waits
    /// for were on disk, oldest first, still charged to its class.
    held: VecDeque<QueuedFrame>,
    /// SW-16: the store opened its database again since the session
    /// started; the queue was cut (module doc "Delivery evidence waits for
    /// the disk").
    store_reopened: bool,
    /// What a cut serves its peer before the close, never withheld: a
    /// removed peer's own removal (module doc "Authority loss").
    last: VecDeque<QueuedFrame>,
}

impl QueueState {
    /// Takes `queued` into its class, as the module doc's "Classes" says;
    /// whether it was taken. `requested` marks a graft's answer. A frame
    /// showing a withheld topic is never taken (module doc "Authority
    /// loss").
    fn admit(&mut self, queued: QueuedFrame, requested: bool) -> bool {
        if self.closing {
            return false;
        }
        if !self.withheld.is_empty() && frame_touches(&queued.frame, &self.withheld) {
            return false;
        }
        let index = queued.class.index();
        match queued.class {
            FrameClass::Control => {
                if self.coalesce(&queued) {
                    return true;
                }
                if self.outstanding[index] + queued.encoded_len
                    > SCOPED_SYNC_CONTROL_QUEUE_BUDGET_BYTES
                {
                    #[cfg(any(test, feature = "scale-lab"))]
                    record(super::metrics::SessionEvent::ControlDropped);
                    return false;
                }
            }
            FrameClass::Repair | FrameClass::Bulk => {
                let replies = self.outstanding[FrameClass::Repair.index()]
                    + self.outstanding[FrameClass::Bulk.index()];
                if replies + queued.encoded_len > SCOPED_SYNC_QUEUE_HARD_CEILING_BYTES {
                    #[cfg(any(test, feature = "scale-lab"))]
                    record(super::metrics::SessionEvent::ReplyRefused);
                    return false;
                }
            }
            FrameClass::Live => {
                let waiting = self.outstanding[index];
                if waiting > SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES {
                    self.live_congested = true;
                }
                if waiting > LIVE_QUEUE_CAP_BYTES || (self.live_congested && !requested) {
                    #[cfg(any(test, feature = "scale-lab"))]
                    record(super::metrics::SessionEvent::LiveCongested);
                    return false;
                }
            }
            FrameClass::Ephemeral => {
                if self.coalesce(&queued) {
                    return true;
                }
            }
            FrameClass::Realtime => {
                if self.outstanding[index] + queued.encoded_len > REALTIME_QUEUE_CAP_BYTES
                    || (queued.encoded_len > REALTIME_LARGE_FRAME_BYTES
                        && self.realtime_in_flight() >= REALTIME_LARGE_IN_FLIGHT)
                {
                    return false;
                }
            }
        }
        self.outstanding[index] += queued.encoded_len;
        self.queues[index].push_back(queued);
        if index == FrameClass::Ephemeral.index() {
            self.shed_ephemeral();
        }
        true
    }

    /// Coalesces `queued` into the newest waiting frame of its key, when
    /// there is one and the two merge (module doc "Classes"); whether it
    /// did.
    fn coalesce(&mut self, queued: &QueuedFrame) -> bool {
        let Some(key) = queued.key else {
            return false;
        };
        let index = queued.class.index();
        let Some(position) = self.queues[index]
            .iter()
            .rposition(|waiting| waiting.key == Some(key))
        else {
            return false;
        };
        let merged = if queued.class == FrameClass::Control {
            merge_control(&self.queues[index][position].frame, &queued.frame)
        } else {
            Some(queued.frame.clone())
        };
        let Some(merged) = merged else {
            return false;
        };
        let Ok(mut merged) = QueuedFrame::new(merged, queued.class) else {
            return false;
        };
        let waiting = &mut self.queues[index][position];
        merged.durable_mark = waiting.durable_mark.max(queued.durable_mark);
        self.outstanding[index] -= waiting.encoded_len;
        self.outstanding[index] += merged.encoded_len;
        *waiting = merged;
        true
    }

    /// Realtime frames queued or being written: those waiting, and one more
    /// while the writer holds bytes of the class none of them account for.
    fn realtime_in_flight(&self) -> usize {
        let index = FrameClass::Realtime.index();
        let waiting: usize = self.queues[index]
            .iter()
            .map(|queued| queued.encoded_len)
            .sum();
        self.queues[index].len() + usize::from(self.outstanding[index] > waiting)
    }

    /// Takes `page`, the frames of one page of a presence answer with its
    /// end last, whole or not at all, in place of what still waits of an
    /// earlier one (module doc "Classes", C3); whether it was taken.
    fn admit_answer(&mut self, page: Vec<QueuedFrame>) -> bool {
        if self.closing
            || page
                .iter()
                .any(|queued| frame_touches(&queued.frame, &self.withheld))
        {
            return false;
        }
        let index = FrameClass::Ephemeral.index();
        let mut replaced = 0;
        self.queues[index].retain(|queued| {
            if queued.answer {
                replaced += queued.encoded_len;
            }
            !queued.answer
        });
        self.outstanding[index] -= replaced;
        for queued in page {
            self.outstanding[index] += queued.encoded_len;
            self.queues[index].push_back(queued);
        }
        self.shed_ephemeral();
        true
    }

    /// Drops the oldest C3 frames while C3 is past its budget, a presence
    /// answer's and the newest always kept.
    fn shed_ephemeral(&mut self) {
        let index = FrameClass::Ephemeral.index();
        while self.outstanding[index] > EPHEMERAL_QUEUE_BUDGET_BYTES {
            let queue = &mut self.queues[index];
            let older = queue.len().saturating_sub(1);
            let sheddable = queue.iter().take(older).position(|queued| !queued.answer);
            let Some(oldest) = sheddable.and_then(|position| queue.remove(position)) else {
                return;
            };
            self.outstanding[index] -= oldest.encoded_len;
            #[cfg(any(test, feature = "scale-lab"))]
            record(super::metrics::SessionEvent::EphemeralDropped);
        }
    }

    /// The next frame to write at `now`, in the module doc's order; an
    /// expired push on the way is dropped and announced instead, and
    /// delivery evidence waiting for more than `durable` relayed commits is
    /// held aside (module doc "Delivery evidence waits for the disk"), the
    /// first of it then on disk taken first. The close frame comes last;
    /// `None` when nothing waits.
    fn take(&mut self, now: Instant, durable: u64) -> Option<QueuedFrame> {
        if !self.closing
            && let Some(position) = self
                .held
                .iter()
                .position(|held| held.durable_mark.is_none_or(|mark| mark <= durable))
        {
            return self.held.remove(position);
        }
        loop {
            let bulk_turn = self.since_bulk + 1 >= BULK_SHARE
                && !self.queues[FrameClass::Bulk.index()].is_empty();
            let class = if bulk_turn {
                Some(FrameClass::Bulk)
            } else {
                TAKE_ORDER
                    .into_iter()
                    .find(|class| !self.queues[class.index()].is_empty())
            };
            let Some(class) = class else {
                if let Some(last) = self.last.pop_front() {
                    return Some(last);
                }
                let close = self.close.take();
                self.finished |= close.is_some();
                return close;
            };
            let queued = self.queues[class.index()].pop_front()?;
            self.since_bulk = if class == FrameClass::Bulk {
                0
            } else {
                self.since_bulk.saturating_add(1)
            };
            if queued.expires_at.is_some_and(|at| at <= now) {
                self.expire(queued);
                continue;
            }
            if queued.durable_mark.is_some_and(|mark| mark > durable) {
                self.held.push_back(queued);
                continue;
            }
            return Some(queued);
        }
    }

    /// SP-4: the fewest relayed commits on disk that release held evidence.
    fn held_until(&self) -> Option<u64> {
        self.held.iter().filter_map(|held| held.durable_mark).min()
    }

    /// Drops `queued`, a push past its deadline, and queues the announcement
    /// of its operations in its place.
    fn expire(&mut self, queued: QueuedFrame) {
        self.written(queued.class, queued.encoded_len);
        #[cfg(any(test, feature = "scale-lab"))]
        record(super::metrics::SessionEvent::LiveExpired);
        if let Some(announcement) = announcement_of(&queued.frame)
            && let Ok(announcement) = QueuedFrame::new(announcement, FrameClass::Control)
        {
            self.admit(announcement, false);
        }
    }

    /// Charges `len` bytes of `class` off once written or given up; a C2
    /// that drained ends its congestion.
    fn written(&mut self, class: FrameClass, len: usize) {
        let index = class.index();
        self.outstanding[index] = self.outstanding[index].saturating_sub(len);
        if class == FrameClass::Live && self.outstanding[index] == 0 {
            self.live_congested = false;
        }
    }

    /// Queues the close frame and drops what it makes pointless: the live,
    /// bulk and ephemeral classes (module doc "Closing").
    fn close(&mut self, close: QueuedFrame) {
        if self.closing {
            return;
        }
        self.closing = true;
        for class in [
            FrameClass::Realtime,
            FrameClass::Live,
            FrameClass::Bulk,
            FrameClass::Ephemeral,
        ] {
            self.queues[class.index()].clear();
            self.outstanding[class.index()] = 0;
        }
        self.drop_held();
        self.live_congested = false;
        self.close = Some(close);
    }

    /// SP-4: drops the evidence held for the disk, as best-effort as every
    /// piece of delivery evidence: the next session restates it.
    fn drop_held(&mut self) {
        for held in std::mem::take(&mut self.held) {
            self.written(held.class, held.encoded_len);
        }
    }

    /// Withholds `lost`, topics the peer may no longer read: every waiting
    /// frame showing a withheld topic is dropped, whatever its class (module
    /// doc "Authority loss").
    fn withhold(&mut self, lost: &[RoomScopeId]) {
        if lost.is_empty() {
            return;
        }
        self.withheld.extend(lost.iter().copied());
        let withheld = &self.withheld;
        let mut dropped = [0_usize; CLASSES];
        for (queue, bytes) in self.queues.iter_mut().zip(&mut dropped) {
            let mut kept = VecDeque::with_capacity(queue.len());
            while let Some(queued) = queue.pop_front() {
                let drop = frame_touches(&queued.frame, withheld);
                if drop {
                    *bytes += queued.encoded_len;
                } else {
                    kept.push_back(queued);
                }
            }
            *queue = kept;
        }
        let mut kept_held = VecDeque::with_capacity(self.held.len());
        while let Some(held) = self.held.pop_front() {
            let drop = frame_touches(&held.frame, withheld);
            if drop {
                dropped[held.class.index()] += held.encoded_len;
            } else {
                kept_held.push_back(held);
            }
        }
        self.held = kept_held;
        for class in TAKE_ORDER {
            self.written(class, dropped[class.index()]);
        }
    }

    /// Takes frames showing `gained`, topics the peer may read again, from
    /// now on.
    fn release(&mut self, gained: &[RoomScopeId]) {
        for topic in gained {
            self.withheld.remove(topic);
        }
    }

    /// Drops every waiting frame, whatever its class, and queues `close`
    /// alone, in place of any close already waiting: the peer lost its
    /// authority (module doc "Authority loss"). Nothing once the writer took
    /// the close. `last` is written right before the close, withheld topic
    /// or not.
    fn cut(&mut self, close: QueuedFrame, last: Vec<QueuedFrame>) {
        if self.finished {
            return;
        }
        self.closing = true;
        for class in TAKE_ORDER {
            self.queues[class.index()].clear();
            self.outstanding[class.index()] = 0;
        }
        self.held.clear();
        self.live_congested = false;
        for queued in &last {
            self.outstanding[queued.class.index()] += queued.encoded_len;
        }
        self.last = last.into();
        self.close = Some(close);
    }

    /// SW-16: the store opened its database again since the session
    /// started, losing the relayed commits not on disk then: the queue is
    /// cut, once, so no evidence it holds is ever written, and the session
    /// ends (module doc "Delivery evidence waits for the disk").
    fn store_reopened(&mut self) {
        if self.store_reopened {
            return;
        }
        self.store_reopened = true;
        self.cut(close_frame(RoomScopedCloseCode::DONE), Vec::new());
    }
}

/// SP-4: whether `frame` makes `peer`, the session's peer, show one of its
/// messages delivered (`super::delivery`'s evidence): an `OpsAdmitted`, a
/// heads digest, or a heads round of one of `peer`'s writer lanes.
fn is_delivery_evidence(frame: &RoomScopedFrame, peer: AccountId) -> bool {
    match &frame.kind {
        RoomScopedFrameKind::OpsAdmitted { .. } | RoomScopedFrameKind::HeadsDigest { .. } => true,
        RoomScopedFrameKind::Heads { scope, .. } => {
            scope.kind == RoomScopeKind::WRITER_LANE && scope.subject_account_id == Some(peer)
        }
        _ => false,
    }
}

/// SP-4: how a session's queue holds delivery evidence for the disk: the
/// relayed commits it waits for, and whose evidence it is.
struct EvidenceGate {
    durability: DurabilityGate,
    peer_account_id: AccountId,
}

/// Whether `scope`'s gossip topic is one of `topics`.
fn on_topics(scope: &RoomScopeIdBody, topics: &BTreeSet<RoomScopeId>) -> bool {
    derive_room_scoped_gossip_topic(scope)
        .ok()
        .flatten()
        .is_some_and(|topic| topics.contains(&topic))
}

/// Whether `frame` shows anything of `topics` (module doc "Authority loss"):
/// it names one, or a scope on one, or carries an operation of such a scope.
fn frame_touches(frame: &RoomScopedFrame, topics: &BTreeSet<RoomScopeId>) -> bool {
    match &frame.kind {
        RoomScopedFrameKind::Heads { scope, .. }
        | RoomScopedFrameKind::OpsAdmitted { scope, .. } => on_topics(scope, topics),
        RoomScopedFrameKind::OpsPush { ops, .. } => {
            // An answer comes chain by chain: each run of one scope is
            // looked up once.
            let mut previous = None;
            ops.as_slice().iter().any(|operation| {
                let scope = &operation.unsigned.id_body.scope;
                if previous == Some(scope) {
                    return false;
                }
                previous = Some(scope);
                on_topics(scope, topics)
            })
        }
        RoomScopedFrameKind::GossipPush { topic, .. }
        | RoomScopedFrameKind::GossipIHave { topic, .. }
        | RoomScopedFrameKind::GossipGraft { topic, .. }
        | RoomScopedFrameKind::GossipPrune { topic }
        | RoomScopedFrameKind::HeadsDigest { topic, .. }
        | RoomScopedFrameKind::VoiceState { topic, .. }
        | RoomScopedFrameKind::VoiceStateRequest { topic }
        | RoomScopedFrameKind::PresenceState { topic, .. }
        | RoomScopedFrameKind::PresenceRequest { topic, .. }
        | RoomScopedFrameKind::PresencePush { topic, .. }
        | RoomScopedFrameKind::PresenceIHave { topic, .. }
        | RoomScopedFrameKind::PresenceGraft { topic, .. }
        | RoomScopedFrameKind::PresencePrune { topic }
        | RoomScopedFrameKind::PresenceRequestEnd { topic, .. }
        | RoomScopedFrameKind::PresenceQuery { topic, .. }
        | RoomScopedFrameKind::PresenceQueryAnswer { topic, .. }
        | RoomScopedFrameKind::Typing { topic, .. }
        | RoomScopedFrameKind::Viewing { topic, .. }
        | RoomScopedFrameKind::ViewersQuery { topic }
        | RoomScopedFrameKind::Viewers { topic, .. }
        | RoomScopedFrameKind::MemberProfiles { topic, .. }
        | RoomScopedFrameKind::MemberCardsRequest { topic, .. }
        | RoomScopedFrameKind::MentionNotice { topic, .. }
        | RoomScopedFrameKind::ObjectHave { topic, .. }
        | RoomScopedFrameKind::CheckpointAttestations { topic, .. }
        | RoomScopedFrameKind::JoinRequestRelay { topic, .. }
        | RoomScopedFrameKind::ReportExchange { topic, .. }
        | RoomScopedFrameKind::ReportRelay { topic, .. }
        | RoomScopedFrameKind::ReportStatusRelay { topic, .. }
        | RoomScopedFrameKind::ReportReceipt { topic, .. }
        | RoomScopedFrameKind::ReactionStates { topic, .. }
        | RoomScopedFrameKind::ReactionStatesWant { topic, .. }
        | RoomScopedFrameKind::PollStates { topic, .. }
        | RoomScopedFrameKind::PollStatesWant { topic, .. }
        | RoomScopedFrameKind::KeyWanted { topic, .. }
        | RoomScopedFrameKind::TopicPullEnd { topic, .. } => topics.contains(topic),
        RoomScopedFrameKind::TopicPull(pull) => topics.contains(&pull.topic),
        RoomScopedFrameKind::AppLiveData(data) => derive_room_scope_id(
            &super::authoring::channel_scope(data.unsigned.room_id, data.unsigned.channel_id),
        )
        .is_ok_and(|topic| topics.contains(&topic)),
        RoomScopedFrameKind::BotInteraction(interaction) => {
            derive_room_scope_id(&super::authoring::channel_scope(
                interaction.unsigned.room_id,
                interaction.unsigned.channel_id,
            ))
            .is_ok_and(|topic| topics.contains(&topic))
        }
        RoomScopedFrameKind::HistoryPull(pull) => topics.contains(&pull.topic),
        RoomScopedFrameKind::HistoryPage(page) => topics.contains(&page.topic),
        _ => false,
    }
}

/// The session's close frame carrying `code`, its last (module doc
/// "Closing"). Only a `BUSY` refusal carries a `retry_after_ms`, and no
/// session loop sends one.
fn close_frame(code: RoomScopedCloseCode) -> QueuedFrame {
    QueuedFrame {
        frame: RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::Close {
                code,
                retry_after_ms: None,
            },
        },
        encoded_len: 0,
        class: FrameClass::Control,
        key: None,
        expires_at: None,
        durable_mark: None,
        answer: false,
    }
}

/// `incoming` coalesced into `queued`, a C0 frame of the same key, or `None`
/// when they do not merge and `incoming` waits behind it: a newer digest
/// (asking for heads if either did), graft, prune, nudge or voice request
/// replaces the queued one; announcements and delivery evidence merge while
/// the frame's bounds hold them.
fn merge_control(queued: &RoomScopedFrame, incoming: &RoomScopedFrame) -> Option<RoomScopedFrame> {
    let kind = match (&queued.kind, &incoming.kind) {
        (
            RoomScopedFrameKind::HeadsDigest {
                request: queued_request,
                ..
            },
            RoomScopedFrameKind::HeadsDigest {
                topic,
                digest,
                request,
            },
        ) => RoomScopedFrameKind::HeadsDigest {
            topic: *topic,
            digest: *digest,
            request: *request || *queued_request,
        },
        (
            RoomScopedFrameKind::GossipIHave {
                announcements: queued_announcements,
                ..
            },
            RoomScopedFrameKind::GossipIHave {
                topic,
                announcements,
            },
        ) => {
            let mut merged: BTreeMap<RoomOperationId, u16> = BTreeMap::new();
            for announcement in queued_announcements
                .as_slice()
                .iter()
                .chain(announcements.as_slice())
            {
                merged
                    .entry(announcement.operation_id)
                    .or_insert(announcement.round);
            }
            if merged.len() > ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS {
                return None;
            }
            let merged = merged
                .into_iter()
                .map(|(operation_id, round)| RoomScopedGossipAnnouncement {
                    operation_id,
                    round,
                })
                .collect();
            RoomScopedFrameKind::GossipIHave {
                topic: *topic,
                announcements: RoomScopedGossipAnnouncements::new(merged).ok()?,
            }
        }
        (
            RoomScopedFrameKind::OpsAdmitted {
                operation_ids: queued_ids,
                ..
            },
            RoomScopedFrameKind::OpsAdmitted {
                scope,
                operation_ids,
            },
        ) => {
            let merged: BTreeSet<RoomOperationId> = queued_ids
                .as_slice()
                .iter()
                .chain(operation_ids.as_slice())
                .copied()
                .collect();
            if merged.len() > ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS {
                return None;
            }
            RoomScopedFrameKind::OpsAdmitted {
                scope: *scope,
                operation_ids: RoomScopedAdmittedOpsList::new(merged.into_iter().collect()).ok()?,
            }
        }
        _ => incoming.kind.clone(),
    };
    Some(RoomScopedFrame {
        version: incoming.version,
        kind,
    })
}

/// The announcement of the operations `push`, a gossip push, carried: what
/// the peer hears of them once the push itself expired.
fn announcement_of(push: &RoomScopedFrame) -> Option<RoomScopedFrame> {
    let RoomScopedFrameKind::GossipPush { topic, entries, .. } = &push.kind else {
        return None;
    };
    let announcements: BTreeMap<RoomOperationId, u16> = entries
        .as_slice()
        .iter()
        .map(|entry| (entry.operation.unsigned.operation_id, entry.round))
        .collect();
    let announcements = announcements
        .into_iter()
        .map(|(operation_id, round)| RoomScopedGossipAnnouncement {
            operation_id,
            round,
        })
        .collect();
    Some(RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::GossipIHave {
            topic: *topic,
            announcements: RoomScopedGossipAnnouncements::new(announcements).ok()?,
        },
    })
}

/// A queue's state, its writer task's wake-up, and -- in a test's stand-in
/// queue ([`WriterQueue::new_for_test`]) -- where its frames go instead of a
/// stream.
struct QueueShared {
    reports: super::reporting::transport::Session,
    #[cfg(feature = "swarm-hooks")]
    trace_context: OnceLock<super::sync_trace::Context>,
    state: Mutex<QueueState>,
    ready: Notify,
    capacity: Notify,
    /// SP-4: set once a session of another account starts its writer
    /// ([`WriterQueue::gate_evidence`]).
    gate: OnceLock<EvidenceGate>,
    #[cfg(test)]
    test_sink: Option<mpsc::UnboundedSender<QueuedFrame>>,
}

impl QueueShared {
    fn state(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes `queued` (see [`QueueState::admit`]) and wakes the writer.
    /// Delivery evidence is stamped with the relayed commits it waits for
    /// (module doc "Delivery evidence waits for the disk").
    fn admit(&self, mut queued: QueuedFrame, requested: bool) -> bool {
        #[cfg(feature = "swarm-hooks")]
        let trace = self.trace_context.get().and_then(|context| {
            super::sync_trace::metadata(&queued.frame).map(|metadata| (*context, metadata))
        });
        if let Some(gate) = self.gate.get()
            && is_delivery_evidence(&queued.frame, gate.peer_account_id)
        {
            queued.durable_mark = gate.durability.mark();
        }
        let admitted = {
            let mut state = self.state();
            let admitted = state.admit(queued, requested);
            #[cfg(test)]
            self.pump_for_test(&mut state);
            admitted
        };
        self.ready.notify_one();
        #[cfg(feature = "swarm-hooks")]
        if let Some((context, metadata)) = trace {
            super::sync_trace::frame(context, "queue_admit", &metadata, &admitted);
        }
        #[cfg(test)]
        self.observe();
        admitted
    }

    /// Takes one page of a presence answer (see
    /// [`QueueState::admit_answer`]) and wakes the writer.
    fn admit_answer(&self, page: Vec<QueuedFrame>) -> bool {
        let admitted = {
            let mut state = self.state();
            let admitted = state.admit_answer(page);
            #[cfg(test)]
            self.pump_for_test(&mut state);
            admitted
        };
        self.ready.notify_one();
        #[cfg(test)]
        self.observe();
        admitted
    }

    /// The next frame to write, once one waits; `None` once the close frame
    /// was taken, or every handle is gone and nothing waits.
    async fn next(&self) -> Option<QueuedFrame> {
        loop {
            let durable = self
                .gate
                .get()
                .map_or(Some(u64::MAX), |gate| gate.durability.durable());
            let held_until = {
                let mut state = self.state();
                if state.finished {
                    return None;
                }
                // SW-16: what the queue holds may name relayed commits the
                // store's reopen lost; it is cut before anything is taken.
                if durable.is_none() {
                    state.store_reopened();
                }
                if let Some(queued) = state.take(Instant::now(), durable.unwrap_or(0)) {
                    return Some(queued);
                }
                if state.released {
                    return None;
                }
                state.held_until()
            };
            // `notify_one` keeps a permit for a wake-up that came between
            // the look above and this wait. Held evidence also wakes the
            // writer once the relayed commits it waits for are on disk.
            match (held_until, self.gate.get()) {
                (Some(mark), Some(gate)) => {
                    tokio::select! {
                        () = self.ready.notified() => {}
                        () = gate.durability.reached(mark) => {}
                    }
                }
                _ => self.ready.notified().await,
            }
        }
    }

    /// Charges a written frame off (see [`QueueState::written`]).
    fn written(&self, class: FrameClass, len: usize) {
        self.state().written(class, len);
        self.capacity.notify_one();
        #[cfg(test)]
        self.observe();
    }

    /// Every handle on the queue is gone.
    fn release(&self) {
        self.reports.stop.cancel();
        self.state().released = true;
        self.ready.notify_one();
    }

    /// Cuts the queue for the peer's lost authority, `last` then its `DONE`
    /// close next (see [`QueueState::cut`]), and wakes the writer.
    fn cut(&self, last: Vec<QueuedFrame>) {
        self.reports.stop.cancel();
        {
            let mut state = self.state();
            state.cut(close_frame(RoomScopedCloseCode::DONE), last);
            #[cfg(test)]
            self.pump_for_test(&mut state);
        }
        self.ready.notify_one();
        #[cfg(test)]
        self.observe();
    }

    /// Test-only: a stand-in queue hands every frame it takes to its test at
    /// once, still charged until the test writes it.
    #[cfg(test)]
    fn pump_for_test(&self, state: &mut QueueState) {
        let Some(sink) = &self.test_sink else {
            return;
        };
        while let Some(queued) = state.take(Instant::now(), u64::MAX) {
            let _ = sink.send(queued);
        }
    }

    /// Test-only (ADR 0055 plan slice M11g): tells the B1 writer-queue watch
    /// ([`super::metrics::observe_writer_backlog`]) this queue's backlog, and
    /// whether its pushes are past their soft budget.
    #[cfg(test)]
    fn observe(&self) {
        let (backlog, over_soft) = {
            let state = self.state();
            let live = state.outstanding[FrameClass::Live.index()];
            let backlog: usize = state.outstanding.iter().sum();
            (
                backlog,
                state.live_congested || live > SCOPED_SYNC_LIVE_QUEUE_SOFT_BUDGET_BYTES,
            )
        };
        super::metrics::observe_writer_backlog(std::ptr::from_ref(self).addr(), backlog, over_soft);
    }
}

/// The strong half of a queue: once the last one goes, the writer drains
/// and ends.
struct QueueHandle {
    shared: Arc<QueueShared>,
}

impl Drop for QueueHandle {
    fn drop(&mut self) {
        self.shared.release();
    }
}

/// One session's writer queue (see the module doc). The session loop
/// (`super::sync::run_scoped_sync_loop`) owns the one instance for the
/// session's lifetime, lending it out by reference; the room's gossip driver
/// and the presence books hold it only as a [`WeakWriterQueue`], and the
/// session's handle only as a [`WriterCut`].
pub(super) struct WriterQueue {
    handle: Arc<QueueHandle>,
    _reporting: Option<DropGuard>,
}

impl WriterQueue {
    pub(super) fn reports(&self) -> &super::reporting::transport::Session {
        &self.shared().reports
    }

    /// Whether `frame` still waits for the writer.
    pub(super) fn holds(&self, frame: &RoomScopedFrame) -> bool {
        self.shared()
            .state()
            .queues
            .iter()
            .flatten()
            .any(|queued| queued.frame == *frame)
    }

    pub(super) fn discard_report_frames(&self) {
        let mut state = self.shared().state();
        let mut dropped = [0_usize; CLASSES];
        for (queue, bytes) in state.queues.iter_mut().zip(&mut dropped) {
            queue.retain(|q| {
                let report = super::reporting::transport::is_report(&q.frame.kind);
                if report {
                    *bytes += q.encoded_len;
                }
                !report
            });
        }
        for class in TAKE_ORDER {
            state.written(class, dropped[class.index()]);
        }
        drop(state);
        self.shared().capacity.notify_one();
    }

    /// A queue with no writer task yet: [`Self::start`] starts it, once the
    /// session's stream is there. What is queued before waits for it.
    #[cfg(test)]
    pub(super) fn new() -> Self {
        Self::with_cancellation(CancellationToken::new())
    }

    pub(super) fn with_cancellation(report_stop: CancellationToken) -> Self {
        let shared = Arc::new(QueueShared {
            #[cfg(feature = "swarm-hooks")]
            trace_context: OnceLock::new(),
            state: Mutex::default(),
            reports: super::reporting::transport::Session::new(report_stop.clone()),
            ready: Notify::new(),
            capacity: Notify::new(),
            gate: OnceLock::new(),
            #[cfg(test)]
            test_sink: None,
        });
        let reporting = shared.reports.stop.clone().drop_guard();
        Self {
            handle: Arc::new(QueueHandle { shared }),
            _reporting: Some(reporting),
        }
    }

    /// Starts the queue's writer task, called once: it owns `send` from now
    /// on, reporting its first write failure -- a dead peer, or the stream's
    /// own -- on `failure_tx` and ending there; see the module doc.
    pub(super) fn start(
        &self,
        send: ScopedSendStream,
        failure_tx: mpsc::UnboundedSender<ScopedSyncError>,
    ) -> tokio::task::JoinHandle<()> {
        let shared = Arc::clone(&self.handle.shared);
        tokio::spawn(write_queued(send, shared, failure_tx))
    }

    #[cfg(feature = "swarm-hooks")]
    pub(super) fn set_trace_context(&self, mut context: super::sync_trace::Context) {
        static NEXT_QUEUE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        context.queue = NEXT_QUEUE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = self.shared().trace_context.set(context);
    }

    #[cfg(feature = "swarm-hooks")]
    pub(super) fn trace_context(&self) -> Option<super::sync_trace::Context> {
        self.shared().trace_context.get().copied()
    }

    /// SP-4: from now on, delivery evidence for `peer_account_id`, the
    /// session's peer, waits until the relayed commits made before it was
    /// queued are on disk, as `durability` reports (module doc "Delivery
    /// evidence waits for the disk"). Set once; a second call changes
    /// nothing.
    pub(super) fn gate_evidence(&self, durability: DurabilityGate, peer_account_id: AccountId) {
        let _ = self.shared().gate.set(EvidenceGate {
            durability,
            peer_account_id,
        });
    }

    /// A queue with no writer task and no session behind it, so a test can
    /// call a `queue`-taking function directly and see what it queued: every
    /// frame reaches the returned receiver as the writer would take it, and
    /// stays charged to its class until the test hands it to
    /// [`Self::written_for_test`].
    #[cfg(test)]
    pub(super) fn new_for_test() -> (Self, mpsc::UnboundedReceiver<QueuedFrame>) {
        let (sink, receiver) = mpsc::unbounded_channel();
        let shared = Arc::new(QueueShared {
            #[cfg(feature = "swarm-hooks")]
            trace_context: OnceLock::new(),
            state: Mutex::default(),
            reports: Default::default(),
            ready: Notify::new(),
            capacity: Notify::new(),
            gate: OnceLock::new(),
            test_sink: Some(sink),
        });
        let reporting = shared.reports.stop.clone().drop_guard();
        let handle = Arc::new(QueueHandle { shared });
        (
            Self {
                handle,
                _reporting: Some(reporting),
            },
            receiver,
        )
    }

    #[cfg(test)]
    pub(super) fn drain_queued_for_test(&self) -> Vec<RoomScopedFrame> {
        let mut state = self.shared().state();
        let mut frames = Vec::new();
        while let Some(frame) = state.take(Instant::now(), u64::MAX) {
            state.written(frame.class, frame.encoded_len);
            frames.push(frame.frame);
        }
        drop(state);
        self.shared().capacity.notify_one();
        frames
    }

    pub(super) async fn capacity_changed(&self) {
        self.shared().capacity.notified().await;
    }

    fn shared(&self) -> &QueueShared {
        &self.handle.shared
    }

    /// Queues a C0 control frame: coalesced with the one waiting for its key,
    /// if any. `false` only when it did not coalesce and the class is past
    /// its memory cap, which drops it.
    pub(super) fn enqueue_control(&self, frame: RoomScopedFrame) -> Result<bool, ScopedSyncError> {
        let queued = QueuedFrame::new(frame, FrameClass::Control)?;
        Ok(self.shared().admit(queued, false))
    }

    /// Queues a C1 repair frame -- a heads round, a `WantOps` or its answer,
    /// an authority relay page, a permit request, a pull request -- never
    /// dropped once queued; refused before it is queued only past the reply
    /// classes' memory cap (module doc "Classes"). Returns whether it was
    /// queued: a refused frame never reaches the peer, so the caller counts
    /// it neither sent nor served.
    pub(super) fn enqueue_required(&self, frame: RoomScopedFrame) -> Result<bool, ScopedSyncError> {
        let queued = QueuedFrame::new(frame, FrameClass::Repair)?;
        Ok(self.shared().admit(queued, false))
    }

    /// Queues a C1 bulk frame: one of a topic pull window this side serves,
    /// or its end. As [`Self::enqueue_required`], behind live pushes but for
    /// its guaranteed share, and returning whether it was queued.
    pub(super) fn enqueue_bulk(&self, frame: RoomScopedFrame) -> Result<bool, ScopedSyncError> {
        let queued = QueuedFrame::new(frame, FrameClass::Bulk)?;
        Ok(self.shared().admit(queued, false))
    }

    /// Queues a C2 gossip push, stamped with its deadline: a graft's answer
    /// (`requested`) or a push only of this device's own operations (every
    /// entry at round 0) gets [`OWN_PUSH_DEADLINE`], a forward
    /// [`FORWARDED_PUSH_DEADLINE`]. `false` when the peer is congested -- or,
    /// for a graft's answer, its pushes are past their cap -- and the caller
    /// announces instead.
    pub(super) fn enqueue_push(
        &self,
        frame: RoomScopedFrame,
        requested: bool,
    ) -> Result<bool, ScopedSyncError> {
        let own = match &frame.kind {
            RoomScopedFrameKind::GossipPush { entries, .. } => {
                entries.as_slice().iter().all(|entry| entry.round == 0)
            }
            _ => false,
        };
        let deadline = if requested || own {
            OWN_PUSH_DEADLINE
        } else {
            FORWARDED_PUSH_DEADLINE
        };
        let mut queued = QueuedFrame::new(frame, FrameClass::Live)?;
        queued.expires_at = Some(Instant::now() + deadline);
        Ok(self.shared().admit(queued, requested))
    }

    /// Queues a C3 ephemeral frame -- presence, viewing or typing --
    /// replacing the one of the same device waiting, and shedding the oldest
    /// past the class's budget; a member profile card, or a request for
    /// cards, goes on the repair class instead (module doc "Classes").
    /// `true` once queued.
    pub(super) fn enqueue_live(&self, frame: RoomScopedFrame) -> Result<bool, ScopedSyncError> {
        let class = match &frame.kind {
            RoomScopedFrameKind::MemberProfiles { .. }
            | RoomScopedFrameKind::MemberCardsRequest { .. }
            | RoomScopedFrameKind::ReactionStates { .. }
            | RoomScopedFrameKind::ReactionStatesWant { .. }
            | RoomScopedFrameKind::PollStates { .. }
            | RoomScopedFrameKind::PollStatesWant { .. } => FrameClass::Repair,
            _ => FrameClass::Ephemeral,
        };
        let queued = QueuedFrame::new(frame, class)?;
        Ok(self.shared().admit(queued, false))
    }

    /// Queues `page`, one page of a presence answer with its end last, as
    /// one unit on the C3 class: none of it is shed while it waits, and a
    /// later page replaces what the writer has not taken of it. `true` once
    /// queued.
    pub(super) fn enqueue_answer(
        &self,
        page: Vec<RoomScopedFrame>,
    ) -> Result<bool, ScopedSyncError> {
        let page = page
            .into_iter()
            .map(|frame| {
                let mut queued = QueuedFrame::new(frame, FrameClass::Ephemeral)?;
                queued.key = None;
                queued.answer = true;
                Ok(queued)
            })
            .collect::<Result<Vec<_>, ScopedSyncError>>()?;
        Ok(self.shared().admit_answer(page))
    }

    /// Queues a realtime frame of a Yapp's live session (module doc
    /// "Classes"), to be dropped unsent past [`REALTIME_DEADLINE`]. `false`
    /// when it was refused: past the class's cap, or a large frame while the
    /// peer has realtime frames in flight.
    pub(super) fn enqueue_realtime(&self, frame: RoomScopedFrame) -> Result<bool, ScopedSyncError> {
        let mut queued = QueuedFrame::new(frame, FrameClass::Realtime)?;
        queued.expires_at = Some(Instant::now() + REALTIME_DEADLINE);
        Ok(self.shared().admit(queued, false))
    }

    /// Queues the session's close frame, carrying `code`, its last (module
    /// doc "Closing").
    pub(super) fn enqueue_close(&self, code: RoomScopedCloseCode) {
        self.shared().reports.stop.cancel();
        {
            let mut state = self.shared().state();
            state.close(close_frame(code));
            #[cfg(test)]
            self.shared().pump_for_test(&mut state);
        }
        self.shared().ready.notify_one();
    }

    /// Test round 1, N2: the peer may no longer read `lost`; what waits of
    /// those topics is dropped, and nothing more of them is taken (module doc
    /// "Authority loss").
    pub(super) fn withhold_topics(&self, lost: &[RoomScopeId]) {
        if lost.is_empty() {
            return;
        }
        self.shared().state().withhold(lost);
        #[cfg(test)]
        self.shared().observe();
    }

    /// Test round 1, N2: the peer may read `gained` again, withheld or not.
    pub(super) fn release_topics(&self, gained: &[RoomScopeId]) {
        self.shared().state().release(gained);
    }

    /// Test round 1, N2: this queue as the session's handle holds it, to cut
    /// it should the peer lose its authority (module doc "Authority loss").
    pub(super) fn cut_handle(&self) -> WriterCut {
        WriterCut {
            shared: Arc::downgrade(&self.handle.shared),
        }
    }

    /// Test-only: what the writer task does with `queued` once it has
    /// written it -- its charge comes off its class -- for a test standing
    /// in for that task over a queue from [`Self::new_for_test`]. Returns
    /// the frame.
    #[cfg(test)]
    pub(super) fn written_for_test(&self, queued: QueuedFrame) -> RoomScopedFrame {
        self.shared().written(queued.class, queued.encoded_len);
        queued.frame
    }

    /// This queue as the room's gossip driver holds it, without keeping the
    /// writer task alive.
    pub(super) fn downgrade(&self) -> WeakWriterQueue {
        WeakWriterQueue {
            handle: Arc::downgrade(&self.handle),
        }
    }
}

/// ADR 0055 plan slice M11c: a [`WriterQueue`] held without keeping its
/// session's writer task alive -- what a session registers with its room's
/// gossip driver. Once the session drops its own queue, the writer drains
/// and ends, and [`Self::upgrade`] fails from then on. Cloning it keeps
/// nothing alive either, so the presence book's pending sends (plan slice
/// S44e) hold these and upgrade each only as they enqueue.
#[derive(Clone)]
pub(super) struct WeakWriterQueue {
    handle: Weak<QueueHandle>,
}

impl WeakWriterQueue {
    /// The queue, while its session still holds it.
    pub(super) fn upgrade(&self) -> Option<WriterQueue> {
        Some(WriterQueue {
            handle: self.handle.upgrade()?,
            _reporting: None,
        })
    }
}

/// Test round 1, N2: a session's hold on its writer queue for an
/// authority-loss close (module doc "Authority loss"), keeping neither the
/// queue nor its writer task alive. It reaches the queue for as long as the
/// writer may still write, its session's loop gone or not.
#[derive(Debug)]
pub(super) struct WriterCut {
    shared: Weak<QueueShared>,
}

impl WriterCut {
    /// Drops every frame still waiting, whatever its class, and has the
    /// writer write the session's `DONE` close next, alone, and end; the
    /// frame it is writing is finished first.
    pub(super) fn cut(&self) {
        if let Some(shared) = self.shared.upgrade() {
            shared.cut(Vec::new());
        }
    }

    /// As [`Self::cut`], but the writer writes `last` before the close: a
    /// removed peer is served its own removal as the last thing on its
    /// session (module doc "Authority loss"). A frame that does not encode
    /// is left out.
    pub(super) fn cut_after(&self, last: Vec<RoomScopedFrame>) {
        let last = last
            .into_iter()
            .filter_map(|frame| QueuedFrame::new(frame, FrameClass::Repair).ok())
            .collect();
        if let Some(shared) = self.shared.upgrade() {
            shared.cut(last);
        }
    }
}

/// The writer task: writes what `shared` hands it, in its order, until the
/// close frame or the last handle is gone; its first write failure goes to
/// `failure_tx`, which the session loop races, and ends it.
async fn write_queued(
    mut send: ScopedSendStream,
    shared: Arc<QueueShared>,
    failure_tx: mpsc::UnboundedSender<ScopedSyncError>,
) {
    let _reporting = shared.reports.stop.clone().drop_guard();
    while let Some(queued) = shared.next().await {
        #[cfg(feature = "swarm-hooks")]
        let trace = shared.trace_context.get().and_then(|context| {
            super::sync_trace::metadata(&queued.frame).map(|metadata| (*context, metadata))
        });
        #[cfg(feature = "swarm-hooks")]
        if let Some((context, metadata)) = &trace {
            super::sync_trace::frame(*context, "write_begin", metadata, &());
        }
        let result = write_queued_frame(&mut send, &queued.frame).await;
        #[cfg(feature = "swarm-hooks")]
        if let Some((context, metadata)) = &trace {
            super::sync_trace::frame(*context, "write_done", metadata, &result);
        }
        #[cfg(test)]
        count_written(&queued.frame.kind, result.is_ok());
        shared.written(queued.class, queued.encoded_len);
        if let Err(error) = result {
            let _ = failure_tx.send(error);
            return;
        }
    }
    // SW-16: a queue cut for the store's reopen ends its session.
    if shared.state().store_reopened {
        let _ = failure_tx.send(ScopedSyncError::StoreReopened);
    }
}

/// [`write_with_progress`]; with the bot swarm's fault switches
/// (`hub_net::swarm_hooks`, test-only) a frame carrying ops waits the delay
/// first and goes out twice, which every reader must keep once.
async fn write_queued_frame(
    send: &mut ScopedSendStream,
    frame: &RoomScopedFrame,
) -> Result<(), ScopedSyncError> {
    #[cfg(feature = "swarm-hooks")]
    {
        let carries_ops = matches!(
            frame.kind,
            RoomScopedFrameKind::GossipPush { .. } | RoomScopedFrameKind::OpsPush { .. }
        );
        if carries_ops {
            hub_net::swarm_hooks::delay_send().await;
        }
        write_with_progress(send, frame).await?;
        if carries_ops && hub_net::swarm_hooks::duplicate_this_send() {
            write_with_progress(send, frame).await?;
        }
        Ok(())
    }
    #[cfg(not(feature = "swarm-hooks"))]
    write_with_progress(send, frame).await
}

/// Writes `frame` to `send`, failing only when the peer accepts no byte of
/// it for [`SCOPED_SYNC_WRITE_STALL_LIMIT`] (module doc "Dead peers"): each
/// write that moves bytes starts the limit afresh. A write abandoned at the
/// limit wrote nothing, so the stream is never left mid-frame by it.
async fn write_with_progress(
    send: &mut ScopedSendStream,
    frame: &RoomScopedFrame,
) -> Result<(), ScopedSyncError> {
    let body = encode_canonical_body(frame)?;
    let bytes = encode_frame(MessageType::RoomScoped, &body).map_err(GenericFrameIoError::Frame)?;
    let mut written = 0;
    while written < bytes.len() {
        let write = send.write(&bytes[written..]);
        let step = tokio::time::timeout(SCOPED_SYNC_WRITE_STALL_LIMIT, write).await;
        let error = match step {
            Ok(Ok(0)) => GenericFrameIoError::Io(std::io::ErrorKind::WriteZero.into()),
            Ok(Ok(count)) => {
                written += count;
                continue;
            }
            Ok(Err(error)) => GenericFrameIoError::Io(error),
            Err(_elapsed) => GenericFrameIoError::WriteTimeout,
        };
        return Err(error.into());
    }
    Ok(())
}

/// Test and scale-lab only: counts one session or writer event for G2
/// ([`super::metrics::record_session_event`]).
#[cfg(any(test, feature = "scale-lab"))]
fn record(event: super::metrics::SessionEvent) {
    super::metrics::record_session_event(event);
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
    /// Plan slices S44e and S45b, P-PRESENCE-SCALE: `PresenceState`,
    /// `PresenceRequest`, the presence tree's push, announcement, graft and
    /// prune frames, and `Typing` frames.
    pub(super) presence: u64,
    /// ADR 0055 plan slice S46g: `TopicPull` frames.
    pub(super) pulls: u64,
    /// `WantOps` frames: anti-entropy asking for operations.
    pub(super) wants: u64,
    /// `OpsPush` frames: anti-entropy delivering operations.
    pub(super) ops_pushes: u64,
    /// Empty opening catalog and exact-round acknowledgement controls.
    pub(super) opening_catalogs: u64,
    pub(super) opening_acks: u64,
    /// SYNC-ROBUST (PB-D): operations carried by `GossipPush` frames, the
    /// eager copies live delivery sends.
    pub(super) pushed_operations: u64,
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
        | RoomScopedFrameKind::PresencePush { .. }
        | RoomScopedFrameKind::PresenceIHave { .. }
        | RoomScopedFrameKind::PresenceGraft { .. }
        | RoomScopedFrameKind::PresencePrune { .. }
        | RoomScopedFrameKind::Typing { .. } => frames.presence += 1,
        RoomScopedFrameKind::TopicPull(_) => frames.pulls += 1,
        RoomScopedFrameKind::WantOps { .. } => frames.wants += 1,
        RoomScopedFrameKind::OpsPush { ops, objects, ext }
            if ops.as_slice().is_empty()
                && objects.as_slice().is_empty()
                && (ext.opening_catalog.is_some() || ext.opening_complete.is_some()) =>
        {
            frames.opening_catalogs += u64::from(ext.opening_catalog.is_some());
            frames.opening_acks += u64::from(ext.opening_complete.is_some());
        }
        RoomScopedFrameKind::OpsPush { .. } => frames.ops_pushes += 1,
        RoomScopedFrameKind::GossipPush { entries, .. } => {
            let copies = u64::try_from(entries.as_slice().len()).unwrap_or(u64::MAX);
            frames.pushed_operations += copies;
        }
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

#[cfg(test)]
mod history_cut_tests {
    use super::*;
    use hub_core::room_scoped_session::{
        RoomScopedHistoryPage, RoomScopedObjectBatch, RoomScopedOpsList,
    };
    #[test]
    fn authority_loss_discards_waiting_history_pages_and_refuses_more() {
        let topic = RoomScopeId::from_bytes([0x65; 32]);
        let page = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPage(RoomScopedHistoryPage {
                topic,
                operations: RoomScopedOpsList::new(vec![]).unwrap(),
                objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
                next: None,
                floors: hub_core::bounded::BoundedVec::new(vec![]).unwrap(),
                ext: hub_core::room_scoped_session::RoomScopedHistoryExt {
                    request_nonce: Some([0x71; 16]),
                    ..Default::default()
                },
            }),
        };
        let mut queue = QueueState::default();
        assert!(queue.admit(
            QueuedFrame::new(page.clone(), FrameClass::Bulk).unwrap(),
            true
        ));
        queue.withhold(&[topic]);
        assert!(
            queue.take(Instant::now(), u64::MAX).is_none(),
            "lost reader must not receive queued history"
        );
        assert!(!queue.admit(QueuedFrame::new(page, FrameClass::Bulk).unwrap(), true));
    }

    /// L5: a queued key request of a lost topic is withheld as its history
    /// is (reaction states and channel objects are matched the same way).
    #[test]
    fn authority_loss_discards_queued_key_requests() {
        let topic = RoomScopeId::from_bytes([0x66; 32]);
        let frames = [RoomScopedFrameKind::KeyWanted {
            topic,
            epoch_id: hub_core::ids::ChannelKeyEpochId::from_bytes([0x67; 32]),
            device_id: hub_core::ids::DeviceId::from_bytes([0x68; 32]),
            device_generation: 1,
        }];
        let mut queue = QueueState::default();
        for kind in frames {
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind,
            };
            assert!(queue.admit(QueuedFrame::new(frame, FrameClass::Bulk).unwrap(), true));
        }
        queue.withhold(&[topic]);
        assert!(queue.take(Instant::now(), u64::MAX).is_none());
    }
}

#[cfg(test)]
mod evidence_gate_tests {
    use super::*;
    use hub_core::room_scoped_session::RoomScopedHeadsDigest;

    fn digest(byte: u8) -> RoomScopedFrame {
        RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HeadsDigest {
                topic: RoomScopeId::from_bytes([byte; 32]),
                digest: RoomScopedHeadsDigest::from_bytes([byte; 32]),
                request: false,
            },
        }
    }

    /// SP-4: delivery evidence waiting for relayed commits not on disk yet is
    /// held aside -- the frames queued behind it are written meanwhile -- and
    /// taken first once they are; a close drops it.
    #[test]
    fn evidence_waits_for_its_relayed_commits_without_holding_up_the_rest() {
        let mut queue = QueueState::default();
        let mut evidence = QueuedFrame::new(digest(1), FrameClass::Control).unwrap();
        evidence.durable_mark = Some(5);
        assert!(queue.admit(evidence, false));
        let mut evidence = QueuedFrame::new(digest(2), FrameClass::Control).unwrap();
        evidence.durable_mark = Some(7);
        assert!(queue.admit(evidence, false));
        assert!(queue.admit(
            QueuedFrame::new(digest(3), FrameClass::Repair).unwrap(),
            false
        ));

        let first = queue.take(Instant::now(), 4).expect("the plain frame goes");
        assert_eq!(first.frame, digest(3));
        assert!(queue.take(Instant::now(), 4).is_none());
        assert_eq!(queue.held_until(), Some(5));

        assert_eq!(queue.take(Instant::now(), 5).unwrap().frame, digest(1));
        assert!(queue.take(Instant::now(), 6).is_none());
        queue.close(close_frame(RoomScopedCloseCode::DONE));
        assert!(matches!(
            queue.take(Instant::now(), u64::MAX).unwrap().frame.kind,
            RoomScopedFrameKind::Close { .. }
        ));
        assert_eq!(queue.held_until(), None);
    }

    /// SW-16: once the store opened its database again, held and queued
    /// evidence alike are dropped, never written, whatever is on disk by
    /// then; the close is next, and nothing more is taken in.
    #[test]
    fn a_store_reopen_drops_held_evidence_and_closes() {
        let mut queue = QueueState::default();
        let mut evidence = QueuedFrame::new(digest(1), FrameClass::Control).unwrap();
        evidence.durable_mark = Some(5);
        assert!(queue.admit(evidence, false));
        assert!(queue.take(Instant::now(), 4).is_none());
        assert_eq!(queue.held_until(), Some(5));
        let mut evidence = QueuedFrame::new(digest(2), FrameClass::Control).unwrap();
        evidence.durable_mark = Some(6);
        assert!(queue.admit(evidence, false));

        queue.store_reopened();
        assert_eq!(queue.held_until(), None);
        assert!(matches!(
            queue.take(Instant::now(), u64::MAX).unwrap().frame.kind,
            RoomScopedFrameKind::Close { .. }
        ));
        assert!(queue.take(Instant::now(), u64::MAX).is_none());
        assert!(!queue.admit(
            QueuedFrame::new(digest(3), FrameClass::Control).unwrap(),
            false
        ));
        assert!(queue.store_reopened);
    }
}
