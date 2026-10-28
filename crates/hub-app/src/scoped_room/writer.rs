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
//! - **C3 ephemeral** ([`WriterQueue::enqueue_live`]): presence, its gossip
//!   tree's frames, viewing notices and typing. A newer presence state or
//!   typing signal of the same device replaces the queued one; past
//!   [`EPHEMERAL_QUEUE_BUDGET_BYTES`] the oldest are dropped. They are the
//!   first thing shed.
//!
//! The writer takes C0 first, then C1 repair, then C2, then C1 bulk, then C3
//! -- except that every [`BULK_SHARE`]th frame goes to bulk while bulk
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
//!   next, alone. It is the same `DONE` a clean stop sends, so the peer's
//!   redial waits as after any stop, and a removed device is then served its
//!   removal notice (`super::join`).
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

use super::privileged_relay::BoundedSet;
use hub_core::reporting::ReportId;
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
    sync::{Notify, Semaphore, mpsc},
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

/// The most C3 bytes a queue holds; the oldest leave first. A whole Space's
/// presence answer at 500 members, 16 frames of 32 states, fits.
const EPHEMERAL_QUEUE_BUDGET_BYTES: usize = 128 * 1024;

/// How long a push of operations this device forwards may wait for the
/// writer before it is dropped (rust-libp2p's forward deadline): past it,
/// the peer most likely has the operation from another neighbour.
const FORWARDED_PUSH_DEADLINE: Duration = Duration::from_secs(1);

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
    Repair,
    Live,
    Bulk,
    Ephemeral,
}

/// How many classes there are.
const CLASSES: usize = 5;

/// Every class, in the order the writer takes them (module doc "Classes").
const TAKE_ORDER: [FrameClass; CLASSES] = [
    FrameClass::Control,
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
}

impl QueuedFrame {
    fn new(frame: RoomScopedFrame, class: FrameClass) -> Result<Self, ScopedSyncError> {
        let encoded_len = encode_canonical_body(&frame)?.len();
        let key = match class {
            FrameClass::Control | FrameClass::Ephemeral => FrameKey::of(&frame),
            FrameClass::Repair | FrameClass::Live | FrameClass::Bulk => None,
        };
        Ok(Self {
            frame,
            encoded_len,
            class,
            key,
            expires_at: None,
            durable_mark: None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ReportAccess {
    local: AccountId,
    peer: AccountId,
    local_member: bool,
    local_moderator: bool,
    peer_moderator: bool,
}
fn report_frame_allowed(frame: &RoomScopedFrame, access: Option<ReportAccess>) -> bool {
    match &frame.kind {
        RoomScopedFrameKind::ReportRelay { entries, .. } => access.is_some_and(|a| {
            a.local_member
                && a.peer_moderator
                && entries.as_slice().iter().all(|e| {
                    e.decode()
                        .ok()
                        .and_then(|r| r.statement.decode().ok())
                        .is_some_and(|s| {
                            s.target_account != Some(a.peer)
                                && (a.local_moderator || s.reporter == a.local)
                        })
                })
        }),
        RoomScopedFrameKind::ReportStatusRelay { .. } => {
            access.is_some_and(|a| a.local_member && a.local_moderator && a.peer_moderator)
        }
        RoomScopedFrameKind::ReportReceipt { ext, .. } => access.is_some_and(|a| {
            a.local_member
                && a.local_moderator
                && (!ext.status_receipt.unwrap_or(false) || a.peer_moderator)
        }),
        RoomScopedFrameKind::ReportExchange { offers, want, .. } => access.is_some_and(|a| {
            a.local_member
                && (offers.is_empty() || a.peer_moderator)
                && (want.is_empty() || a.local_moderator)
                && offers.as_slice().iter().all(|o| {
                    o.target != Some(a.peer) && (a.local_moderator || o.reporter == a.local)
                })
        }),
        _ => true,
    }
}
/// What one queue holds; see the module doc.
#[derive(Default)]
struct QueueState {
    relay: super::privileged_relay::Flow,
    report_unsupported: bool,
    report_dirty: BTreeSet<ReportId>,
    report_full: bool,
    report_refresh_scheduled: bool,
    report_access: Option<ReportAccess>,
    report_sent: BoundedSet<ReportId>,
    report_status_sent: BoundedSet<(ReportId, ReportId), (), 8192>,
    report_status_pending: BoundedSet<ReportId, ReportId, 8192>,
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
}

impl QueueState {
    /// Takes `queued` into its class, as the module doc's "Classes" says;
    /// whether it was taken. `requested` marks a graft's answer. A frame
    /// showing a withheld topic is never taken (module doc "Authority
    /// loss").
    fn admit(&mut self, queued: QueuedFrame, requested: bool) -> bool {
        if self.report_unsupported
            && matches!(
                queued.frame.kind,
                RoomScopedFrameKind::ReportRelay { .. }
                    | RoomScopedFrameKind::ReportStatusRelay { .. }
                    | RoomScopedFrameKind::ReportReceipt { .. }
            )
        {
            return false;
        }
        if !report_frame_allowed(&queued.frame, self.report_access) {
            return false;
        }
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

    /// Drops the oldest C3 frames while C3 is past its budget, the newest
    /// always kept.
    fn shed_ephemeral(&mut self) {
        let index = FrameClass::Ephemeral.index();
        while self.outstanding[index] > EPHEMERAL_QUEUE_BUDGET_BYTES
            && self.queues[index].len() > 1
            && let Some(oldest) = self.queues[index].pop_front()
        {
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
        for class in [FrameClass::Live, FrameClass::Bulk, FrameClass::Ephemeral] {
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
            queue.retain(|queued| {
                let touches = frame_touches(&queued.frame, withheld);
                if touches {
                    *bytes += queued.encoded_len;
                }
                !touches
            });
        }
        self.held.retain(|held| {
            let touches = frame_touches(&held.frame, withheld);
            if touches {
                dropped[held.class.index()] += held.encoded_len;
            }
            !touches
        });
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
    /// the close.
    fn cut(&mut self, close: QueuedFrame) {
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
        self.cut(close_frame(RoomScopedCloseCode::DONE));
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

/// Whether `frame` shows anything of `topics` (module doc "Authority loss"):
/// it names one, or a scope on one, or carries an operation of such a scope.
fn frame_touches(frame: &RoomScopedFrame, topics: &BTreeSet<RoomScopeId>) -> bool {
    let on_topics = |scope: &RoomScopeIdBody| {
        derive_room_scoped_gossip_topic(scope)
            .ok()
            .flatten()
            .is_some_and(|topic| topics.contains(&topic))
    };
    match &frame.kind {
        RoomScopedFrameKind::Heads { scope, .. }
        | RoomScopedFrameKind::OpsAdmitted { scope, .. } => on_topics(scope),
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
                on_topics(scope)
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
        | RoomScopedFrameKind::TopicPullEnd { topic, .. } => topics.contains(topic),
        RoomScopedFrameKind::TopicPull(pull) => topics.contains(&pull.topic),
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

const REPORT_WORK_BACKLOG: usize = 7;
// Bound submissions to the blocking pool across sessions, including cancelled jobs.
static REPORT_BLOCKING_JOBS: Semaphore = Semaphore::const_new(REPORT_WORK_BACKLOG + 1);

/// A queue's state, its writer task's wake-up, and -- in a test's stand-in
/// queue ([`WriterQueue::new_for_test`]) -- where its frames go instead of a
/// stream.
struct QueueShared {
    #[cfg(feature = "swarm-hooks")]
    trace_context: OnceLock<super::sync_trace::Context>,
    state: Mutex<QueueState>,
    ready: Notify,
    report_changes: Notify,
    report_worker: OnceLock<mpsc::Sender<Box<dyn FnOnce() + Send>>>,
    report_stop: CancellationToken,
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
        self.report_stop.cancel();
        self.state().released = true;
        self.ready.notify_one();
    }

    /// Cuts the queue for the peer's lost authority, its `DONE` close next
    /// (see [`QueueState::cut`]), and wakes the writer.
    fn cut(&self) {
        self.report_stop.cancel();
        {
            let mut state = self.state();
            state.cut(close_frame(RoomScopedCloseCode::DONE));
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
    /// Seven queued jobs plus one running job; frame size is already wire-bounded.
    pub(super) async fn report_work(&self, run: impl FnOnce() + Send + 'static) -> bool {
        let shared = self.shared();
        if shared.report_stop.is_cancelled() {
            return false;
        }
        let sender = shared.report_worker.get_or_init(|| {
            let (sender, mut receiver) =
                mpsc::channel::<Box<dyn FnOnce() + Send>>(REPORT_WORK_BACKLOG);
            let stop = shared.report_stop.clone();
            tokio::spawn(async move {
                loop {
                    let run = tokio::select! {
                        biased;
                        _ = stop.cancelled() => break,
                        run = receiver.recv() => match run { Some(run) => run, None => break },
                    };
                    let permit = tokio::select! {
                        biased;
                        _ = stop.cancelled() => break,
                        permit = REPORT_BLOCKING_JOBS.acquire() =>
                            permit.expect("report limiter stays open"),
                    };
                    // A pool-queued task must not retain its captures after session cancellation.
                    let work = Arc::new(Mutex::new(Some(run)));
                    let slot = work.clone();
                    let cancelled = stop.clone();
                    let mut task = tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        let run = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
                        if let Some(run) = run
                            && !cancelled.is_cancelled()
                        {
                            run();
                        }
                    });
                    tokio::select! {
                        biased;
                        _ = stop.cancelled() => {
                            drop(work.lock().unwrap_or_else(PoisonError::into_inner).take());
                            task.abort();
                            break;
                        }
                        result = &mut task => if result.is_err() { break; },
                    }
                }
            });
            sender
        });
        tokio::select! {
            biased;
            _ = shared.report_stop.cancelled() => false,
            result = sender.send(Box::new(run)) => result.is_ok(),
        }
    }
    pub(super) fn begin_report_refresh(&self, snapshot: bool) -> bool {
        let mut state = self.shared().state();
        if snapshot {
            state.report_full = true;
            state.report_dirty.clear();
        }
        !std::mem::replace(&mut state.report_refresh_scheduled, true)
    }
    pub(super) fn finish_report_refresh(&self) {
        let mut state = self.shared().state();
        state.report_refresh_scheduled = false;
        if !state.report_unsupported
            && !self.shared().report_stop.is_cancelled()
            && (state.report_full || !state.report_dirty.is_empty())
        {
            self.shared().report_changes.notify_one();
        }
    }
    pub(super) fn relay_retries(&self, now: u64) -> Vec<ReportId> {
        self.shared().state().relay.retry.take_if(|at| *at <= now)
    }
    pub(super) fn report_admitted(&self, id: Option<ReportId>) {
        let mut state = self.shared().state();
        if !state
            .report_access
            .is_some_and(|a| a.local_member && a.peer_moderator)
        {
            return;
        }
        match id {
            Some(id) if !state.report_full => {
                state.report_dirty.insert(id);
                if state.report_dirty.len() >= hub_store::reporting::MAX_ROOM_ENTRIES {
                    state.report_full = true;
                    state.report_dirty.clear();
                }
            }
            Some(_) => {}
            None => {
                state.report_full = true;
                state.report_dirty.clear();
            }
        }
        drop(state);
        self.shared().report_changes.notify_one();
    }
    pub(super) async fn report_changes(&self) {
        self.shared().report_changes.notified().await;
    }
    pub(super) fn take_report_changes(&self) -> Option<Vec<ReportId>> {
        let mut state = self.shared().state();
        let ids = std::mem::take(&mut state.report_dirty)
            .into_iter()
            .collect();
        (!std::mem::take(&mut state.report_full)).then_some(ids)
    }
    /// Fast cached policy before offloading any store work. During initial
    /// setup the bounded worker repeats the complete current-authority check.
    pub(super) fn report_ingress_allowed(&self, frame: &RoomScopedFrameKind) -> bool {
        self.shared().state().report_access.is_none_or(|a| {
            a.local_member
                && match frame {
                    RoomScopedFrameKind::ReportExchange { offers, want, .. } => {
                        (offers.is_empty() || a.local_moderator)
                            && (want.is_empty() || a.peer_moderator)
                    }
                    RoomScopedFrameKind::ReportRelay { .. } => a.local_moderator,
                    RoomScopedFrameKind::ReportStatusRelay { .. } => {
                        a.local_moderator && a.peer_moderator
                    }
                    RoomScopedFrameKind::ReportReceipt { .. } => a.peer_moderator,
                    _ => false,
                }
        })
    }
    pub(super) fn relay_offer(&self, id: ReportId, status: Option<ReportId>) -> bool {
        let mut s = self.shared().state();
        if s.relay.offered.get(&id) == Some(&status) {
            return false;
        }
        s.relay.offered.insert(id, status);
        true
    }
    pub(super) fn relay_request(&self, id: ReportId, status: Option<ReportId>) -> bool {
        let mut s = self.shared().state();
        if s.relay.requested.get(&id) == Some(&status) {
            return false;
        }
        s.relay.requested.insert(id, status);
        s.relay.wants.insert(id);
        drop(s);
        self.shared().report_changes.notify_one();
        true
    }
    pub(super) fn take_report_wants(&self) -> Vec<ReportId> {
        std::mem::take(&mut self.shared().state().relay.wants)
            .into_iter()
            .collect()
    }
    pub(super) fn relay_ready(&self, id: ReportId, at: u64) -> bool {
        self.shared().state().relay.begin(id, at)
    }
    pub(super) fn relay_inbound(&self, bytes: usize) -> bool {
        let mut s = self.shared().state();
        s.relay.inbound_frames += 1;
        s.relay.inbound = s.relay.inbound.saturating_add(bytes);
        s.relay.inbound_frames
            <= if s.report_access.is_some_and(|a| !a.peer_moderator) {
                super::privileged_relay::REPORTER_FRAMES
            } else {
                super::privileged_relay::SESSION_FRAMES
            }
            && s.relay.inbound <= super::privileged_relay::SESSION_BYTES
    }
    pub(super) fn relay_reject(&self, id: ReportId, until: u64) {
        let mut s = self.shared().state();
        let report = s.report_status_pending.remove(&id).unwrap_or(id);
        s.relay.in_flight.remove(&id);
        s.relay.reject(report, until);
    }
    pub(super) fn relay_pending(&self) -> bool {
        !self.shared().state().relay.pending.is_empty()
    }
    pub(super) fn relay_page(&self, id: ReportId, frame: RoomScopedFrame, now: u64) -> bool {
        let body = matches!(frame.kind, RoomScopedFrameKind::ReportRelay { .. });
        let join = matches!(frame.kind, RoomScopedFrameKind::JoinRequestRelay { .. });
        {
            let mut s = self.shared().state();
            if !report_frame_allowed(&frame, s.report_access) || s.report_unsupported && !join {
                return false;
            }
            if body && !s.relay.begin(id, now) || join && s.relay.pages.contains(&id) {
                return true;
            }
            if body {
                s.relay.in_flight.insert(id);
            }
        }
        let Ok(bytes) = encode_canonical_body(&frame) else {
            return false;
        };
        if self.shared().state().relay.outbound + bytes.len()
            > super::privileged_relay::SESSION_BYTES
        {
            self.shared().state().relay.in_flight.remove(&id);
            return false;
        }
        let accepted = match frame.kind {
            RoomScopedFrameKind::ReportReceipt { .. } => self.enqueue_required(frame.clone()),
            _ => self.enqueue_bulk(frame.clone()),
        };
        if accepted.unwrap_or(false) {
            let mut s = self.shared().state();
            s.relay.outbound += bytes.len();
            if join {
                s.relay.pages.insert(id, ());
            }
            true
        } else {
            let mut s = self.shared().state();
            s.relay.in_flight.remove(&id);
            if !report_frame_allowed(&frame, s.report_access) {
                return false;
            }
            s.relay.pending.insert(id, frame);
            false
        }
    }
    pub(super) fn relay_resume(&self) {
        loop {
            let next = self.shared().state().relay.pending.pop_front();
            let Some((id, frame)) = next else { break };
            if !self.relay_page(id, frame, 0) {
                break;
            }
        }
    }

    pub(super) fn report_unsupported(&self) -> bool {
        self.shared().state().report_unsupported
    }
    /// An old peer explicitly refused reporting. Leave the durable outbox
    /// pending, without repeating unsupported requests on this session.
    pub(super) fn mark_report_unsupported(&self) {
        self.shared().state().report_unsupported = true;
    }
    /// Revokes queued private material atomically with this queue's policy.
    /// A frame already taken is finished, as with ordinary Space authority loss.
    pub(super) fn set_report_access(
        &self,
        local: AccountId,
        peer: AccountId,
        local_member: bool,
        local_moderator: bool,
        peer_moderator: bool,
    ) -> bool {
        let access = ReportAccess {
            local,
            peer,
            local_member,
            local_moderator,
            peer_moderator,
        };
        let mut state = self.shared().state();
        if state.report_access == Some(access) {
            return false;
        }
        state.report_access = Some(access);
        state.report_sent = Default::default();
        state.report_status_sent = Default::default();
        state.report_status_pending = Default::default();
        state.relay = Default::default();
        let mut dropped = [0_usize; CLASSES];
        for (queue, bytes) in state.queues.iter_mut().zip(&mut dropped) {
            queue.retain(|q| {
                let allowed = report_frame_allowed(&q.frame, Some(access));
                if !allowed {
                    *bytes += q.encoded_len;
                }
                allowed
            });
        }
        for class in TAKE_ORDER {
            state.written(class, dropped[class.index()]);
        }
        drop(state);
        self.shared().capacity.notify_one();
        true
    }
    pub(super) fn report_known(&self, id: ReportId) -> bool {
        self.shared().state().report_sent.contains(&id)
    }
    pub(super) fn remember_report_receipt(&self, id: ReportId) {
        let mut state = self.shared().state();
        state.relay.in_flight.remove(&id);
        state.report_sent.insert(id, ());
    }
    pub(super) fn report_status_known(&self, id: ReportId, hash: ReportId) -> bool {
        self.shared()
            .state()
            .report_status_sent
            .contains(&(id, hash))
    }
    pub(super) fn remember_report_status(&self, id: ReportId, hash: ReportId) {
        let mut state = self.shared().state();
        state.relay.in_flight.remove(&hash);
        state.report_status_sent.insert((id, hash), ());
        state.report_status_pending.remove(&hash);
    }
    pub(super) fn pending_report_status(&self, hash: ReportId) -> Option<ReportId> {
        self.shared()
            .state()
            .report_status_pending
            .get(&hash)
            .copied()
    }
    pub(super) fn remember_pending_report_status(&self, id: ReportId, hash: ReportId) {
        self.shared().state().report_status_pending.insert(hash, id);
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
            ready: Notify::new(),
            report_changes: Notify::new(),
            report_worker: OnceLock::new(),
            report_stop,
            capacity: Notify::new(),
            gate: OnceLock::new(),
            #[cfg(test)]
            test_sink: None,
        });
        let reporting = shared.report_stop.clone().drop_guard();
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
            ready: Notify::new(),
            report_changes: Notify::new(),
            report_worker: OnceLock::new(),
            report_stop: CancellationToken::new(),
            capacity: Notify::new(),
            gate: OnceLock::new(),
            test_sink: Some(sink),
        });
        let reporting = shared.report_stop.clone().drop_guard();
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
        let class = match frame.kind {
            RoomScopedFrameKind::MemberProfiles { .. }
            | RoomScopedFrameKind::MemberCardsRequest { .. }
            | RoomScopedFrameKind::ReactionStates { .. }
            | RoomScopedFrameKind::ReactionStatesWant { .. } => FrameClass::Repair,
            _ => FrameClass::Ephemeral,
        };
        let queued = QueuedFrame::new(frame, class)?;
        Ok(self.shared().admit(queued, false))
    }

    /// Queues the session's close frame, carrying `code`, its last (module
    /// doc "Closing").
    pub(super) fn enqueue_close(&self, code: RoomScopedCloseCode) {
        self.shared().report_stop.cancel();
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
            shared.cut();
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
    let _reporting = shared.report_stop.clone().drop_guard();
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

#[cfg(test)]
mod reporting_tests {
    use super::*;
    use hub_core::{
        bounded::{BoundedString, BoundedVec},
        codec::CanonicalBytes,
        ids::{DeviceId, RoomId},
        reporting::*,
        wire::Ed25519Signature,
    };
    fn frame(reporter: AccountId) -> RoomScopedFrame {
        let statement = CanonicalBytes::from_value(&ReportStatement {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([7; 32]),
            reporter,
            device_id: DeviceId::from_bytes([8; 32]),
            device_generation: 1,
            author_manifest_id: hub_core::ids::ManifestId::from_bytes([8; 32]),
            nonce: [1; 16],
            created_at_ms: 1000,
            target_kind: 2,
            target_account: Some(AccountId::from_bytes([9; 32])),
            channel_id: None,
            message_id: None,
            reason: 1,
            note: BoundedString::new(String::new()).unwrap(),
            evidence: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
        let report = SignedReport {
            report_id: report_id(statement.as_bytes()),
            statement,
            signature: Ed25519Signature::from_bytes([1; 64]),
            ext: Default::default(),
        };
        RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::ReportRelay {
                topic: RoomScopeId::from_bytes([7; 32]),
                entries: BoundedVec::new(vec![ReportBytes::from_value(&report).unwrap()]).unwrap(),
                ext: Default::default(),
            },
        }
    }
    #[test]
    fn reporting_queue_revokes_waiting_frames_and_refuses_ordinary_recipients() {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([3; 32]);
        let reporter = AccountId::from_bytes([2; 32]);
        let queue = WriterQueue::new();
        assert!(!queue.enqueue_required(frame(reporter)).unwrap());
        queue.set_report_access(local, peer, true, true, true);
        assert!(queue.enqueue_required(frame(reporter)).unwrap());
        assert_eq!(
            queue.shared().state().queues[FrameClass::Repair.index()].len(),
            1
        );
        queue.set_report_access(local, peer, true, true, false);
        assert!(queue.shared().state().queues[FrameClass::Repair.index()].is_empty());
        assert!(!queue.enqueue_required(frame(reporter)).unwrap());
        queue.set_report_access(local, peer, true, false, true);
        assert!(!queue.enqueue_required(frame(reporter)).unwrap());
        assert!(queue.enqueue_required(frame(local)).unwrap());
        queue.withhold_topics(&[RoomScopeId::from_bytes([7; 32])]);
        assert!(queue.shared().state().queues[FrameClass::Repair.index()].is_empty());
    }
}

#[cfg(test)]
mod reporting_exchange_gate_tests {
    use super::*;
    use hub_core::{
        bounded::BoundedVec,
        reporting::{ReportId, ReportOffer},
    };
    #[test]
    fn reporting_metadata_and_wants_require_the_receiving_and_requesting_moderator() {
        let queue = WriterQueue::new();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let frame = |offers, want| RoomScopedFrame {
            version: hub_core::wire::WireVersion::new(),
            kind: RoomScopedFrameKind::ReportExchange {
                topic: RoomScopeId::from_bytes([3; 32]),
                offers: BoundedVec::new(offers).unwrap(),
                want: BoundedVec::new(want).unwrap(),
                ext: Default::default(),
            },
        };
        let offer = ReportOffer {
            id: ReportId::from_bytes([4; 32]),
            reporter: local,
            target: None,
            status: None,
        };
        queue.set_report_access(local, peer, true, true, false);
        assert!(
            !queue
                .enqueue_required(frame(vec![offer.clone()], vec![]))
                .unwrap()
        );
        assert!(
            queue
                .enqueue_required(frame(vec![], vec![offer.id]))
                .unwrap()
        );
        queue.set_report_access(local, peer, true, false, true);
        assert!(
            queue
                .enqueue_required(frame(vec![offer.clone()], vec![]))
                .unwrap()
        );
        assert!(
            !queue
                .enqueue_required(frame(vec![], vec![offer.id]))
                .unwrap()
        );
    }
    #[test]
    fn reporting_receipt_cache_evicts_the_oldest_arrival_not_the_smallest_id() {
        let queue = WriterQueue::new();
        let old = ReportId::from_bytes([255; 32]);
        queue.remember_report_receipt(old);
        for n in 0u64..hub_store::reporting::MAX_ROOM_ENTRIES as u64 {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            queue.remember_report_receipt(ReportId::from_bytes(id));
        }
        assert!(!queue.report_known(old));
    }
    #[test]
    fn reporting_changes_are_session_local_and_coalesce_without_room_broadcast_loss() {
        let (queue, other) = (WriterQueue::new(), WriterQueue::new());
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        queue.set_report_access(local, peer, true, true, true);
        for n in 0u64..300 {
            let mut id = [3; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            queue.report_admitted(Some(ReportId::from_bytes(id)));
            queue.report_admitted(Some(ReportId::from_bytes(id)));
        }
        assert_eq!(queue.take_report_changes().unwrap().len(), 300);
        assert!(other.take_report_changes().unwrap().is_empty());
        assert!(queue.begin_report_refresh(false));
        for n in 0u64..10_000 {
            let mut id = [3; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            queue.report_admitted(Some(ReportId::from_bytes(id)));
            assert!(!queue.begin_report_refresh(false));
        }
        assert!(
            queue.shared().state().report_dirty.len() <= hub_store::reporting::MAX_ROOM_ENTRIES
        );
        queue.report_admitted(None);
        assert!(queue.take_report_changes().is_none());
    }
    #[test]
    fn reporting_full_request_cache_accepts_a_new_version_of_an_existing_id() {
        let queue = WriterQueue::new();
        let id = |n: u64| {
            let mut bytes = [5; 32];
            bytes[..8].copy_from_slice(&n.to_be_bytes());
            ReportId::from_bytes(bytes)
        };
        for n in 0..hub_store::reporting::MAX_ROOM_ENTRIES as u64 {
            assert!(queue.relay_request(id(n), None));
        }
        assert!(queue.relay_request(id(0), Some(id(5000))));
        assert!(!queue.relay_request(id(0), Some(id(5000))));
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reporting_worker_is_one_serial_fifo_without_parking_blocking_threads() {
        let queue = WriterQueue::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (finish, done) = tokio::sync::oneshot::channel();
        for n in 0..32 {
            let seen = seen.clone();
            queue
                .report_work(move || seen.lock().unwrap().push(n))
                .await;
        }
        queue
            .report_work(move || {
                let _ = finish.send(());
            })
            .await;
        tokio::time::timeout(std::time::Duration::from_secs(5), done)
            .await
            .unwrap()
            .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(*seen, (0..32).collect::<Vec<_>>());
    }
    #[test]
    fn reporting_worker_backpressures_and_drops_queued_captures_on_session_end() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        for writer_error in [false, true] {
            runtime.block_on(reporting_worker_teardown(writer_error));
        }
    }
    async fn reporting_worker_teardown(writer_error: bool) {
        let queue = WriterQueue::new();
        let observer = queue.downgrade().upgrade().unwrap();
        let (started, start) = tokio::sync::oneshot::channel();
        let (release, gate) = std::sync::mpsc::channel();
        let blocker = tokio::task::spawn_blocking(move || {
            let _ = started.send(());
            gate.recv().unwrap();
        });
        start.await.unwrap();
        let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut captures = Vec::new();
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        for n in 0..=REPORT_WORK_BACKLOG {
            queue.set_report_access(local, peer, true, n % 2 == 0, true);
            let payload = Arc::new(());
            captures.push(Arc::downgrade(&payload));
            let ran = ran.clone();
            queue
                .report_work(move || {
                    ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    drop(payload);
                })
                .await;
        }
        let mut waiting = Box::pin(queue.report_work(|| {}));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut waiting)
                .await
                .is_err()
        );
        drop(waiting);
        if writer_error {
            fail_reporting_writer(&queue).await;
        }
        drop(queue);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while captures.iter().any(|p| p.upgrade().is_some()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 0);
        release.send(()).unwrap();
        blocker.await.unwrap();
        drop(observer);
    }

    async fn fail_reporting_writer(queue: &WriterQueue) {
        let (send, peer) = tokio::io::duplex(1);
        let (failed, mut failure) = mpsc::unbounded_channel();
        drop(peer); // Only the stream fails; no session/link cancellation is delivered.
        queue
            .enqueue_required(RoomScopedFrame {
                version: hub_core::wire::WireVersion::new(),
                kind: RoomScopedFrameKind::HeadsDigest {
                    topic: RoomScopeId::from_bytes([1; 32]),
                    digest: hub_core::room_scoped_session::RoomScopedHeadsDigest::from_bytes(
                        [1; 32],
                    ),
                    request: false,
                },
            })
            .unwrap();
        let writer = queue.start(Box::pin(send), failed);
        assert!(
            !tokio::time::timeout(std::time::Duration::from_secs(5), queue.report_work(|| {}))
                .await
                .unwrap()
        );
        assert!(failure.recv().await.is_some());
        writer.await.unwrap();
    }

    #[test]
    fn reporting_bounded_version_caches_keep_new_ids_after_capacity() {
        let queue = WriterQueue::new();
        let id = |n: u64| {
            let mut b = [1; 32];
            b[..8].copy_from_slice(&n.to_be_bytes());
            ReportId::from_bytes(b)
        };
        for n in 0..9000 {
            assert!(queue.relay_offer(id(n), None));
            assert!(queue.relay_request(id(n), None));
        }
        let state = queue.shared().state();
        assert!(state.relay.offered.get(&id(0)).is_none());
        assert!(state.relay.offered.get(&id(8999)).is_some());
        assert!(state.relay.requested.get(&id(0)).is_none());
        assert!(state.relay.requested.get(&id(8999)).is_some());
    }
    #[test]
    fn reporting_idle_workers_leave_the_blocking_pool_available() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let queues: Vec<_> = (0..8).map(|_| WriterQueue::new()).collect();
            for queue in &queues {
                let (sent, received) = tokio::sync::oneshot::channel();
                queue
                    .report_work(move || {
                        let _ = sent.send(());
                    })
                    .await;
                tokio::time::timeout(std::time::Duration::from_secs(5), received)
                    .await
                    .unwrap()
                    .unwrap();
            }
        });
    }
}
