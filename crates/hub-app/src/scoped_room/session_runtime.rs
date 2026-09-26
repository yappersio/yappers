//! ADR 0055 plan slice S11c: production wiring and scheduling for scoped
//! room sessions -- the piece that actually calls [`super::scoped_session_initiate`]/
//! [`super::scoped_session_accept`]/[`super::spawn_scoped_sync`]/
//! [`super::establish_and_join_scoped_session`] on its own, outside a test.
//! Nothing in `session.rs`/`sync.rs`/`join.rs` starts anything by itself --
//! this module is the scheduler that does.
//!
//! [`ScopedRoomSessionRuntime`] is one per local account (spawned and
//! stopped alongside the other per-account background runtimes; see
//! `crate::account_network_runtime`). It keeps at most one live
//! [`super::ScopedSyncHandle`] per `(room, peer account)` pair the local
//! account currently shares a Space with, driven by a single reconciliation
//! loop:
//!
//! - **On start**, and again every [`RECONCILE_TICK`], it lists every Space
//!   this store knows about ([`hub_store::Store::room_scoped_known_rooms`])
//!   that the local account is a current member of, and every *other*
//!   current member of each (`hub_room::ScopedSpaceState::members`, so an
//!   account a kick, ban or leave removed is never dialed -- ADR 0055 plan
//!   slice S31b). A room authored or joined after this runtime
//!   already started is picked up on the very next tick, with no separate
//!   "new room" event needed; the same is true of a peer whose endpoint
//!   only just became resolvable.
//! - Under a bound (ADR 0055 plan slice S27, owner decision 24; see
//!   [`ScopedSessionFanout`]'s own `Default` impl), this device does
//!   **not** dial every other current member -- see [`reconcile_targets`]'s
//!   own doc for the full bounded selection: per room, at most 5
//!   ([`ScopedSessionFanout::outbound_target_per_room`]) members are kept
//!   dialed at once (recently-sessioned members preferred, the rest chosen
//!   at random each pass), counting this device's own outbound sessions and
//!   attempts in flight; inbound sessions never count toward it, so every
//!   device keeps dialing its own random targets and the session graph
//!   stays connected. A dial still takes a slot under the room's session
//!   cap ([`ScopedSessionFanout::inbound_limit_per_room`]) the way an
//!   inbound member does, so a room full of sessions dials no one (ADR 0055
//!   plan slice M11d). A Space with fewer other members than the target behaves
//!   exactly as before this slice. A session already relays every
//!   operation both its own sides may see, not only the peer's own (see
//!   [`super::sync`]'s own module doc), so the Space still converges over
//!   whatever connected graph this bounded dialing produces -- gossip
//!   carries an operation from session to session, and anti-entropy
//!   repairs whatever gossip misses.
//! - Only a private channel's readers may relay it (ADR 0055 plan slice
//!   M11f), so before that random fill each pass dials fellow readers of
//!   every private channel this device reads until the channel holds two
//!   live sessions with them, or with all of them when it has fewer
//!   ([`PrivateChannelCover`]); those dials may exceed the outbound target
//!   but not the room's session cap. And a device keeping every session
//!   until it ends would never heal a network split whose sides each filled
//!   their outbound dials with their own members, so once every
//!   [`rotation_delay`] each room whose outbound dials are all in use swaps
//!   its oldest outbound session no private channel needs for a random member
//!   it holds no session with (ADR 0055 plan slice M11h, [`rotate_sessions`]).
//! - For every candidate pair selected this pass -- current member, no
//!   active session, no attempt already in flight, and no still-cooling-down
//!   retry, now also within this room's own remaining fan-out budget -- it
//!   starts exactly one outbound attempt (dial, S11a handshake, then
//!   [`super::spawn_scoped_sync`] -- never the join exchange: this side is
//!   necessarily already a member, by construction of the target list
//!   above, so [`super::session::scoped_session_initiate`]'s own visibility
//!   self-classification always resolves `Member`).
//! - **Inbound** links (handed to this runtime from whatever registered the
//!   production ALPN -- see the module doc on `crate::account_protocol_server`
//!   for exactly how) are accepted continuously and independently:
//!   [`super::scoped_session_accept`] classifies the peer, and
//!   [`super::establish_and_join_scoped_session`] (passing no invite ticket:
//!   irrelevant for the responder role, see that function's own doc) drives
//!   either the join exchange or the ordinary sync loop as appropriate --
//!   this runtime never has to branch on that itself. The one exception
//!   (ADR 0055 plan slice S27, owner decision 24): a peer this handshake
//!   classifies an ordinary `Member`, in a room that already holds 15
//!   ([`ScopedSessionFanout::inbound_limit_per_room`]) sessions on this
//!   device, is refused a typed `BUSY` close instead -- see
//!   [`run_inbound_accept`]/[`sync::refuse_inbound_member_busy`], and
//!   [`RoomSessionSlots`] for exactly what that count holds. Since ADR 0055
//!   plan slice S27c this cap is the only admission limit on a member
//!   session. An `Invitee` join or a join-link `Requester` exchange is never
//!   refused by it.
//! - A session whose handle reports finished (checked once per reconcile
//!   pass -- cheap, and bounds "notice a dead session" to one
//!   [`RECONCILE_TICK`], never tighter than the poll cadence this whole
//!   loop already runs at) is removed, how it ended is logged at debug
//!   level, and its pair's retry clock starts.
//! - A session whose peer this device's own state says a kick, ban or leave
//!   removed from the Space is stopped on the same pass, with no retry
//!   (ADR 0055 plan slice S31b; see [`stop_removed_member_sessions`]), so a
//!   denied member stops receiving anything within one [`RECONCILE_TICK`]
//!   of this device admitting its denial.
//!
//! ## Endpoint resolution
//!
//! [`super::ScopedRoomUseCases::peer_active_endpoint_ids`] resolves a peer's
//! dialable identity from whatever accepted authority this device already
//! holds for that account -- durably, from a completed S11a handshake for
//! *any* room, or from a contact/friend relationship that already populated
//! the same peer-governance/manifest stores (see that method's own doc for
//! why this sidesteps the legacy room lifecycle directory entirely). A
//! member this device cannot yet resolve any endpoint for is simply left
//! out of this pass's targets and revisited on the next tick -- "record
//! that and do not spin" is exactly what letting the ordinary reconcile
//! cadence retry, instead of a dedicated failure path, already gives for
//! free.
//!
//! ## Backoff and the establishment deadline
//!
//! Nothing gates a dial but the fan-out target itself (ADR 0055 plan slice
//! S27c): [`reconcile_targets`] already counts attempts in flight toward a
//! room's [`ScopedSessionFanout::outbound_target_per_room`], so a room may
//! have as many attempts in flight at once as its remaining target allows,
//! and one slow or unreachable peer never holds up that room's other dials.
//! Each attempt's dial and S11a handshake -- and, for an invite or join-link
//! redemption, the join exchange that follows -- is bounded by its own
//! [`SCOPED_SESSION_ESTABLISH_DEADLINE`].
//!
//! A pair that fails to connect -- no endpoint, a dial error, a handshake
//! error, the deadline, or a session that connected and then ended -- gets
//! its next attempt scheduled through [`crate::sync::RoomRecoveryRetrySchedule`],
//! the exact jitter-then-cooldown policy `room_recovery_budget.rs` already
//! defines, rather than a bespoke backoff invented here. A peer's `BUSY`
//! close is the last of these from here: the S11a handshake already
//! succeeded, so [`super::spawn_scoped_sync`] already returned a handle and
//! the session was installed, and that handle's task then ends almost at
//! once, failing with [`super::ScopedSyncError::ClosedByPeer`] as soon as
//! its loop reads the close (see [`super::sync`]'s own "Inbound admission
//! control"). [`reap_finished_sessions`] reads that result: the pair's next
//! attempt then waits at least the close's own `retry_after_ms`, and the
//! pair leaves the recently-sessioned members [`reconcile_targets`]
//! prefers, since a refusal is not a session this device completed.
//!
//! ## Same-pair double dial
//!
//! Both members of a pair run this exact reconciliation independently, so
//! nothing stops both from dialing each other at roughly the same moment
//! (each sees the other as a peer with no session yet). That produces two
//! independent links, each with one end on each side: this side's own
//! outbound session and, separately, an inbound session accepted from the
//! peer's own dial. [`install_session`] resolves that conflict the same way
//! on both ends -- see its own doc for exactly how and why a rule based on
//! local role alone can never agree with itself across both sides.
//!
//! ## Invite redemption
//!
//! [`ScopedRoomSessionRuntime::redeem_invite`] (ADR 0055 plan slice S15) is
//! the one caller-driven entry point into this otherwise fully
//! self-scheduled loop. A person who has just accepted an out-of-band
//! [`super::ScopedInviteTicket`] (G15) has, by construction, no local Space
//! state yet -- [`reconcile_targets`] only ever proposes a pairing this
//! store already folds as a current member of an already-known room, so it
//! can never be the thing that discovers an invite's issuer. `redeem_invite`
//! sends a [`RuntimeCommand`] into this exact loop over a small channel and
//! awaits a `oneshot` reply, so the attempt it starts is spawned onto this
//! loop's own `outbound_attempts` [`tokio::task::JoinSet`] -- identical in
//! kind to an ordinary reconcile-driven attempt, sharing the same
//! `in_flight` bookkeeping and, on success, the exact same [`install_session`]
//! call (`outbound = true`; see that function's own doc for why a
//! redemption's session needs no special-casing there). A redemption's own
//! `(RoomId, AccountId)` key is read entirely off the ticket itself -- the
//! room id it names, and the account that signed its `TARGET_INVITE_CREATED`
//! -- never a store lookup, since this side has no local record of either
//! yet.
//!
//! [`run_redemption_attempt`] otherwise mirrors [`run_outbound_attempt`]
//! closely: it dials the full address the ticket's own
//! [`super::ScopedEndpointHint`] carries -- the issuer's endpoint id plus
//! its direct addresses and relay URLs (ADR 0055 plan slice S17b), so the
//! dial needs no discovery at all -- never
//! [`super::ScopedRoomUseCases::peer_active_endpoint_ids`], which needs an
//! authority this side does not have yet (that is exactly the gap a
//! redemption exists to close), and bounds the whole dial-handshake-join
//! sequence by [`SCOPED_SESSION_ESTABLISH_DEADLINE`]. It then calls
//! [`super::establish_and_join_scoped_session`] with the ticket
//! attached, rather than [`spawn_scoped_sync`] directly, since this side is
//! not yet a member and must run the S11b2 join exchange first -- the same
//! function, and the same branch, [`run_inbound_accept`]'s own issuer-side
//! call into it already takes for a peer classified as an invitee. A
//! join-link redemption ([`run_join_link_redemption_attempt`]) dials its
//! link's own hint the same way.
//!
//! The one deliberate asymmetry with every other failure mode in this file:
//! a failed redemption is never scheduled onto [`RoomRecoveryRetrySchedule`].
//! See [`ScopedInviteRedemptionError`]'s own doc and `redeem_invite`'s.
//! Redeeming an invite is a one-off decision a person made; its own typed
//! failure is reported straight back to them over the `oneshot`, and
//! nothing about it is retried on a later tick the way a merely-offline
//! peer's ordinary session would be.
//!
//! ## Targeted dial for fetches (ADR 0055 plan slice S27)
//!
//! [`ScopedRoomSessionRuntime::ensure_session_with`] is the bounded fan-out's
//! own escape hatch: [`crate::scoped_attachment_fetch`] needs a permit from
//! whichever member actually holds an attachment's or the Space avatar's
//! ciphertext, and a bounded device may simply not have dialed that exact
//! member. Sent into this loop as a [`RuntimeCommand`] exactly like
//! `redeem_invite`, for the same reason -- but unlike every other command
//! here, it reuses [`run_outbound_attempt`] completely unchanged: that
//! function already has no notion of the fan-out target or a retry cooldown
//! at all (both are purely [`reconcile_targets`]'s own concerns, layered
//! outside it), so a caller-driven attempt for one specific pair is simply
//! the exact same dial-handshake-install sequence an ordinary reconcile pass
//! runs, spawned on demand instead of only from `reconcile_targets`' own
//! output, and bounded by the same [`SCOPED_SESSION_ESTABLISH_DEADLINE`] as
//! every other attempt. A pair that already has a session or an attempt in
//! flight is never dialed a second time in parallel; see that method's own
//! doc for exactly what this reports then.
//!
//! ## Introductions (ADR 0055 plan slice S34f)
//!
//! A use case that gives accounts a private channel they could not read
//! queues them in [`ScopedIntroductions`], and the next reconcile pass dials
//! the ones this device holds no session with, so they hear of the channel
//! from a reader at once; see that type's own doc.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    ALPN_ROOM_SCOPED_SESSION,
    ids::{AccountId, RoomId, RoomOperationId},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    EndpointHintError, IrohEndpointAddr, ScopedDialer, ScopedLink, ScopedLinkError, ScopedListener,
    endpoint_addr_from_device_route,
};
use hub_room::ScopedSpaceState;
use hub_store::LocalIdentity;
use tokio::{
    sync::{Notify, mpsc, oneshot},
    task::{JoinHandle, JoinSet},
    time::{Instant, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

use crate::{HubApp, ScopedJoinLink, retry_schedule::RoomRecoveryRetrySchedule};

use super::{
    EstablishedScopedSession, ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError,
    ScopedInviteTicket, ScopedJoinError, ScopedRoomError, ScopedSessionError,
    ScopedSessionVisibility, ScopedSyncHandle, authoring, establish_and_join_scoped_session,
    join::{
        ScopedJoinLinkAnswer, ScopedJoinLinkRequesterOutcome, establish_and_answer_join_link,
        establish_and_redeem_join_link,
    },
    scoped_session_accept, scoped_session_initiate, spawn_scoped_sync,
    sweep::ScopedSweeps,
    sync,
};

/// How often the reconciliation pass re-lists known rooms/members and
/// re-checks every tracked session's own `is_finished` state. Short enough
/// that a paused-clock test drives it with a couple of `wait_for` polls (see
/// `session_runtime_tests`), matching `joined_space_lifecycle_runtime`'s own
/// `RECONCILE_TICK` precedent value.
const RECONCILE_TICK: Duration = Duration::from_secs(1);
/// Bound on the inbound-link forwarding channel between [`spawn_accept_loop`]
/// and the main reconciliation loop. One slot is enough: the main loop only
/// ever does cheap work (spawn a task, loop back) before reading the next
/// one, exactly `super::sync::spawn_frame_reader`'s own one-slot precedent.
const INBOUND_LINK_CHANNEL_CAPACITY: usize = 1;
/// Bound on the [`RuntimeCommand`] channel [`ScopedRoomSessionRuntime::redeem_invite`]
/// sends into. Generous relative to `INBOUND_LINK_CHANNEL_CAPACITY`'s own
/// single slot: unlike an inbound link (a continuous stream this process
/// does not control the pace of), a redemption is a rare, person-initiated
/// action, so a handful may reasonably queue up (for example, one per
/// pending invite in a UI that lets someone accept several before this
/// runtime's loop gets back around to the first) without ever needing the
/// caller to block on a full channel in practice.
const COMMAND_CHANNEL_CAPACITY: usize = 8;
/// Bound on one outbound attempt's dial and S11a handshake -- and, for an
/// invite or join-link redemption, the join exchange that follows (ADR 0055
/// plan slice S27c; see the module doc's "Backoff and the establishment
/// deadline"). Scoped dials used to share the legacy recovery flow's 125 s
/// total deadline, so one dead peer could stall a room's dialing for two
/// minutes; a live peer finishes all of this in well under a second. Sized
/// to the handshake's own Hello lifetime (`session.rs`'s
/// `SCOPED_SESSION_HELLO_TTL_MS`, also 20 s).
const SCOPED_SESSION_ESTABLISH_DEADLINE: Duration = Duration::from_secs(20);

/// Bounds on how many members of a Space this device keeps sessions with,
/// per room (ADR 0055 plan slice S27, owner decision 24 -- read
/// `docs/adr/0055-public-mvp-protocol.md`, item 24 under "Owner decisions").
///
/// Before this slice, [`reconcile_targets`] dialed *every* other current
/// member of every Space, so a device in a large Space held one session per
/// member, each with its own [`super::sync::SCOPED_SYNC_ANTI_ENTROPY_INTERVAL`]
/// heads round and its own copy of every live push -- the cost of merely
/// being in a Space grew with its size. A scoped sync session already
/// relays every operation both its own sides may see, not only the peer's
/// own (see [`super::sync`]'s own module doc), so a Space converges over
/// *any* connected graph of sessions: gossip carries an operation from
/// session to session, and anti-entropy repairs whatever it misses. Bounding how
/// many members a device keeps sessions with per room therefore does not
/// stop convergence, as long as the resulting graph stays connected --
/// which [`reconcile_targets`]'s own candidate order (recently-sessioned
/// members first, the rest chosen at random each pass) is what keeps true
/// across restarts and membership churn, never this type itself.
///
/// This bounded set is also the exact transport iroh-gossip's `proto`
/// PlumTree runs over since milestone M11 (owner decision 36, see
/// [`super::gossip`]), with this dialing choosing the active view in
/// HyParView's place; see the ADR's own text for owner decision 24.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScopedSessionFanout {
    /// How many *other* current members of a room this device keeps a
    /// session it dialed itself with at once -- live or being dialed,
    /// counted by [`reconcile_targets`]; inbound sessions never count
    /// toward it. Decision 24's value is 5, "the active view size the MVP
    /// plan gives live gossip, revisited from B1's measurement" (see the
    /// `Default` impl). The private-channel cover (ADR 0055 plan slice
    /// M11f, [`PrivateChannelCover`]) dials past it when it must; the random
    /// fill then dials nobody until outbound sessions drop below it.
    pub(crate) outbound_target_per_room: usize,
    /// How many sessions a room may hold on this device -- live in either
    /// direction, being dialed, or being admitted; see [`RoomSessionSlots`]
    /// -- before a further ordinary-member dialer is refused `BUSY` (see
    /// [`run_inbound_accept`]) and before this device dials a further
    /// member itself (ADR 0055 plan slice M11d). The only admission limit on
    /// a member session (ADR 0055 plan slice S27c; see [`super::sync`]'s own
    /// "Inbound admission control"). Decision 24's value is 15, deliberately
    /// larger than `outbound_target_per_room`: a device many other members
    /// happen to prefer must still accept them, so it never becomes any one
    /// member's single point of failure, but not without bound either.
    pub(crate) inbound_limit_per_room: usize,
}

/// Decision 24's own values: 5 outbound, 15 inbound. ADR 0055 owner
/// decision 26 (plan slice S27b2) carries a channel's sealed epoch keys as
/// ordinary channel operations, which replicate across any connected
/// session graph exactly like every other operation, so this bound no
/// longer strands a member that never meets a channel's issuer directly --
/// see [`super::sync`]'s own module doc, "Channel epoch key grants".
impl Default for ScopedSessionFanout {
    fn default() -> Self {
        Self {
            outbound_target_per_room: 5,
            inbound_limit_per_room: 15,
        }
    }
}

/// ADR 0055 plan slice M11f (owner decision 35 as the M11 design amends
/// it): how many live sessions with fellow readers each private channel this
/// device reads keeps -- or all of its other readers, when it has fewer. See
/// [`PrivateChannelCover`].
const PRIVATE_CHANNEL_COVER: usize = 2;

/// ADR 0055 plan slice M11h: the least time between two session rotations
/// on this device (see [`rotate_sessions`]).
const SESSION_ROTATION_PERIOD: Duration = Duration::from_secs(60);

/// ADR 0055 plan slice M11h: how much longer than
/// [`SESSION_ROTATION_PERIOD`] a rotation may wait, drawn afresh each period
/// ([`rotation_delay`]), so devices that started together do not rotate in
/// lockstep.
const SESSION_ROTATION_JITTER: Duration = Duration::from_secs(30);

/// ADR 0055 plan slice M11h: a room holding fewer live sessions than this on
/// this device rotates none. Closing one of so few could leave a gossip
/// topic without a neighbour while it grafts; anti-entropy would repair it,
/// but the topic should not have to wait for that.
const SESSION_ROTATION_MIN_SESSIONS: usize = 3;

/// ADR 0055 plan slice S34f: the most accounts one operation's introduction
/// dials (see [`ScopedIntroductions`]); the rest learn of their access
/// through their own cover and rotation.
const MAX_INTRODUCTIONS_PER_OPERATION: usize = 8;

/// ADR 0055 plan slice S34f: the most operations' introductions one
/// runtime's inbox holds before its loop takes them; a further one drops the
/// oldest.
const MAX_QUEUED_INTRODUCTIONS: usize = 16;

/// The accounts one committed operation gave a private channel in `room_id`
/// they could not read.
struct Introduction {
    room_id: RoomId,
    accounts: Vec<AccountId>,
}

/// ADR 0055 plan slice S34f (owner decisions 32 and 35): the introductions
/// use cases ask of each local account's session runtime. A channel's scope
/// and grants travel only to its readers, so an account newly given a
/// private channel learns it exists only from a session with one of them,
/// and a reader dials it for its cover ([`PrivateChannelCover`]) only while
/// that cover is short: in a larger channel it would wait minutes for a
/// random dial or a rotation. So once a channel access grant, a role
/// assignment or an Admin appointment commits that gives accounts a private
/// channel they could not read, its use case queues them here
/// ([`Self::request`]) and never waits; the account's runtime, woken, takes
/// them on its next reconcile pass and dials, per operation, up to
/// [`MAX_INTRODUCTIONS_PER_OPERATION`] of them it holds no session with and
/// is not dialing already. Like [`ScopedRoomSessionRuntime::ensure_session_with`]
/// those dials pass the outbound target and any retry cooldown, but each
/// still needs a free slot under the room's session cap
/// ([`RoomSessionSlots::take_dial_slots`]). A grant to everyone opens the
/// channel and asks for none.
///
/// Held by the app's `registry::ScopedRoomRuntime`, since a use case reaches
/// no runtime. An account's inbox exists only while its runtime runs, so an
/// operation committed with no runtime to dial queues nothing.
#[derive(Default)]
pub(super) struct ScopedIntroductions {
    /// Per local account whose runtime runs: the introductions its loop has
    /// not taken yet, oldest first.
    inboxes: Mutex<BTreeMap<AccountId, VecDeque<Introduction>>>,
    /// Wakes every runtime waiting in its loop once one is queued.
    queued: Notify,
}

impl ScopedIntroductions {
    /// Queues `accounts`, whom one operation `local_account_id` committed in
    /// `room_id` gave a private channel they could not read, for that
    /// account's runtime to dial, and wakes it. A no-op for no accounts, or
    /// when the account runs no runtime.
    pub(super) fn request(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        accounts: Vec<AccountId>,
    ) {
        if accounts.is_empty() {
            return;
        }
        {
            let mut inboxes = self.inboxes.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(inbox) = inboxes.get_mut(&local_account_id) else {
                return;
            };
            if inbox.len() >= MAX_QUEUED_INTRODUCTIONS {
                inbox.pop_front();
            }
            inbox.push_back(Introduction { room_id, accounts });
        }
        self.queued.notify_waiters();
    }

    /// Opens `local_account_id`'s inbox as its runtime starts.
    fn open(&self, local_account_id: AccountId) {
        let mut inboxes = self.inboxes.lock().unwrap_or_else(PoisonError::into_inner);
        inboxes.insert(local_account_id, VecDeque::new());
    }

    /// Drops `local_account_id`'s inbox as its runtime stops.
    fn close(&self, local_account_id: AccountId) {
        let mut inboxes = self.inboxes.lock().unwrap_or_else(PoisonError::into_inner);
        inboxes.remove(&local_account_id);
    }

    /// Every introduction queued for `local_account_id`, oldest first,
    /// leaving its inbox empty.
    fn take(&self, local_account_id: AccountId) -> Vec<Introduction> {
        let mut inboxes = self.inboxes.lock().unwrap_or_else(PoisonError::into_inner);
        inboxes
            .get_mut(&local_account_id)
            .map(|inbox| inbox.drain(..).collect())
            .unwrap_or_default()
    }

    /// Resolves once an introduction is queued for any account while this
    /// waits.
    async fn requested(&self) {
        self.queued.notified().await;
    }
}

/// The private channels of one room this device reads, each by its other
/// current readers (ADR 0055 plan slice M11f, owner decisions 35 and 37):
/// only a channel's readers may relay it, so each keeps
/// [`PRIVATE_CHANNEL_COVER`] live sessions whose peer reads it too -- or all
/// of its other readers, when it has fewer. [`reconcile_targets`] dials the
/// missing ones ([`Self::dials`]) before its random fill, and
/// [`rotate_sessions`] never closes a session one needs ([`Self::needs`]).
#[derive(Debug, Default)]
pub(super) struct PrivateChannelCover {
    /// Per private channel this device reads: every other current reader.
    channels: Vec<BTreeSet<AccountId>>,
    /// The owner and every effective Admin, who read every channel.
    universal: BTreeSet<AccountId>,
}

impl PrivateChannelCover {
    pub(super) fn new(channels: Vec<BTreeSet<AccountId>>, universal: BTreeSet<AccountId>) -> Self {
        Self {
            channels,
            universal,
        }
    }

    /// `room_id`'s cover by this device's state: every channel of the room's
    /// registry of known scopes that is private and that `local_account_id`
    /// reads, folded with `space`, the room's Space state. The owner and
    /// Admins are read only when there is such a channel.
    fn load(
        app: &HubApp,
        room_id: RoomId,
        local_account_id: AccountId,
        space: &ScopedSpaceState,
    ) -> Result<Self, ScopedRoomError> {
        let space_scope = authoring::space_scope(room_id);
        let mut channels = Vec::new();
        for channel_id in super::projection::known_channel_ids(app.store(), room_id)? {
            let channel_scope = authoring::channel_scope(room_id, channel_id);
            let state = authoring::fetch_state(app, room_id, &[space_scope, channel_scope])?;
            if !state.is_private(channel_id)
                || state.channel_access(local_account_id, channel_id).is_none()
            {
                continue;
            }
            let mut readers = state.channel_readers(channel_id);
            readers.remove(&local_account_id);
            channels.push(readers);
        }
        if channels.is_empty() {
            return Ok(Self::default());
        }
        let universal = space
            .members()
            .map(|(account_id, _)| account_id)
            .filter(|account_id| {
                space.owner_account_id() == Some(*account_id) || space.is_admin(*account_id)
            })
            .collect();
        Ok(Self::new(channels, universal))
    }

    /// How many sessions with fellow readers a channel whose other readers
    /// are `readers` keeps.
    fn target(readers: &BTreeSet<AccountId>) -> usize {
        PRIVATE_CHANNEL_COVER.min(readers.len())
    }

    /// The peers to dial so every private channel reaches its target, in
    /// dial order, of `candidates`, the members this pass may dial;
    /// `connected` holds every peer this device has a live session with, or
    /// a dial in flight to, in the room. A randomized greedy cover: each
    /// step takes the candidate that is no owner or Admin before one that
    /// is, since those read every channel and every member's cover would
    /// otherwise pick them; then the one covering the most channels still
    /// short; then the one sessioned most recently (`recent`), like the
    /// random fill's own order; then at random.
    pub(super) fn dials(
        &self,
        connected: &BTreeSet<AccountId>,
        candidates: &[AccountId],
        recent: impl Fn(AccountId) -> Option<Instant>,
    ) -> Vec<AccountId> {
        let mut short: Vec<(&BTreeSet<AccountId>, usize)> = self
            .channels
            .iter()
            .map(|readers| {
                let held = readers.intersection(connected).count();
                (readers, Self::target(readers).saturating_sub(held))
            })
            .filter(|(_, missing)| *missing > 0)
            .collect();
        let mut pool: Vec<AccountId> = candidates
            .iter()
            .copied()
            .filter(|peer| short.iter().any(|(readers, _)| readers.contains(peer)))
            .collect();
        shuffle_randomly(&mut pool);
        let mut dials = Vec::new();
        loop {
            let best = pool
                .iter()
                .enumerate()
                .map(|(index, peer)| {
                    let covers = short
                        .iter()
                        .filter(|(readers, missing)| *missing > 0 && readers.contains(peer))
                        .count();
                    (index, *peer, covers)
                })
                .filter(|(_, _, covers)| *covers > 0)
                .min_by_key(|(index, peer, covers)| {
                    let universal = self.universal.contains(peer);
                    (universal, Reverse(*covers), Reverse(recent(*peer)), *index)
                });
            let Some((index, peer, _)) = best else {
                return dials;
            };
            pool.remove(index);
            for (readers, missing) in &mut short {
                if readers.contains(&peer) {
                    *missing = missing.saturating_sub(1);
                }
            }
            dials.push(peer);
        }
    }

    /// Whether closing the session with `peer` would take a private channel
    /// below its target, `connected` holding every peer with a live session.
    pub(super) fn needs(&self, connected: &BTreeSet<AccountId>, peer: AccountId) -> bool {
        self.channels.iter().any(|readers| {
            readers.contains(&peer)
                && readers.intersection(connected).count() <= Self::target(readers)
        })
    }
}

/// One live session of a room, as [`rotation_victim`] weighs it.
#[derive(Clone, Copy, Debug)]
pub(super) struct RoomSession {
    pub(super) peer: AccountId,
    pub(super) outbound: bool,
    /// When this device installed it.
    pub(super) established: Instant,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScopedRoomSessionRuntimeError {
    #[error("scoped room session runtime task panicked")]
    TaskPanicked,
}

/// Why [`ScopedRoomSessionRuntime::redeem_invite`] could not turn a
/// [`ScopedInviteTicket`] into a joined Space membership (ADR 0055 plan
/// slice S15). Every variant is reported straight back to that call's own
/// caller rather than folded into a retry -- see the module doc's "Invite
/// redemption" -- so, unlike this file's other error-ish types, each one
/// names a distinct, user-facing reason rather than merely wrapping an
/// inner error verbatim; that keeps this closer to `join.rs`'s own
/// [`ScopedJoinError`]/`mod.rs`'s own [`super::ScopedRoomError`] in spirit
/// (one variant per meaningfully different phase) even where it borrows
/// `#[from]` for the ergonomics.
///
/// `pub`, not `pub(crate)`, and re-exported through `scoped_room::mod` and
/// this crate's own root exactly like [`ScopedJoinError`]/[`super::ScopedSessionError`]
/// are: [`ScopedRoomSessionRuntime`] itself stays `pub(crate)` (see that
/// type's own doc -- it is `crate::account_network_runtime`'s to hold, not
/// this crate's public API), so `redeem_invite` has no `pub` caller of its
/// own yet either, but this error type is the one piece of its surface a
/// future desktop-facing caller (S7's desktop routing, still unbuilt -- see
/// the ADR 0055 plan's slice table) will need to name.
#[derive(Debug, thiserror::Error)]
pub enum ScopedInviteRedemptionError {
    /// `ticket.issuer_endpoint_hint` was `None`. G15's ticket carries no
    /// other way to find the issuer: `ScopedRoomUseCases::invite` leaves
    /// the hint for the device sharing the ticket to attach (see
    /// [`super::ScopedInviteTicket`]'s own doc), so a ticket that never
    /// went through a link may simply not have one, and there is nothing
    /// here to dial at all.
    #[error("invite ticket carries no issuer endpoint hint to dial")]
    NoEndpointHint,
    /// The hint's endpoint id, direct addresses or relay URLs could not be
    /// turned into a dialable address.
    #[error("invite ticket's issuer endpoint hint is unusable: {0}")]
    InvalidEndpointHint(#[from] EndpointHintError),
    /// Dialing the issuer's hinted address failed (unreachable, refused,
    /// or partitioned in a test).
    #[error("dialing the invite's issuer failed: {0}")]
    DialFailed(#[from] ScopedLinkError),
    /// The S11a handshake with the dialed endpoint did not complete.
    #[error("the handshake with the invite's issuer failed: {0}")]
    HandshakeFailed(#[from] ScopedSessionError),
    /// The handshake completed, but authenticated a *different* account
    /// than the one that signed this ticket's own invite -- never trust a
    /// dial target's claimed identity purely from where it answered; see
    /// `dial_and_handshake`'s own identical defensive check on an ordinary
    /// attempt.
    #[error("the endpoint answered as a different account than the ticket's issuer")]
    IssuerMismatch,
    /// The S11b2 join exchange itself did not complete: see [`super::join`]'s
    /// own "Failure handling" for the exact reasons (an unknown, cancelled,
    /// already-accepted or expired invite reference; a structural protocol
    /// violation; or the issuer's own typed close).
    #[error("the issuer refused the join: {0}")]
    JoinRefused(#[from] ScopedJoinError),
    /// The dial, handshake and join together did not finish within
    /// [`SCOPED_SESSION_ESTABLISH_DEADLINE`].
    #[error("redeeming the invite exceeded its establishment deadline")]
    TimedOut,
    /// The local system clock is unavailable or out of range (see
    /// [`current_time_ms`]'s own doc) -- practically unreachable, but every
    /// other caller of that helper in this module treats it as a typed
    /// possibility rather than panicking, so this does too.
    #[error("the local system clock is unavailable")]
    ClockUnavailable,
    /// The runtime's own loop was not available to run this redemption at
    /// all: either [`ScopedRoomSessionRuntime::shutdown`] had already torn
    /// it down, or every [`ScopedRoomSessionRuntime`] handle was dropped
    /// without calling it (see that type's own doc on what dropping it
    /// leaves running), so nothing was left to send the command to, or to
    /// answer it once sent. Named for the common case; a task that
    /// panicked mid-redemption (never expected, but not `unreachable!`)
    /// surfaces here too, since its own `oneshot::Sender` simply drops
    /// unanswered exactly as it would on a real shutdown -- see the
    /// completion arm in `run` for exactly how.
    #[error("the scoped room session runtime is shutting down")]
    RuntimeShuttingDown,
}

/// Outcome of [`ScopedRoomSessionRuntime::redeem_join_link`] (ADR 0055 plan
/// slice S25b2, owner decision 23).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedJoinLinkRedemption {
    /// The link device admitted this account as a member in this same
    /// session (its policy is `OPEN`, or this account's own earlier request
    /// was already approved). The installed session keeps syncing
    /// afterward exactly like a redeemed invite ticket's own
    /// (`redeem_invite`).
    Joined(RoomId),
    /// The request was stored durably on the link device; nothing was
    /// installed here. This account learns the outcome only by redeeming
    /// the same link again later (owner decision 23: nothing is pushed to
    /// a non-member).
    RequestPending(RoomId),
}

/// Why [`ScopedRoomSessionRuntime::redeem_join_link`] could not resolve a
/// [`ScopedJoinLink`] to either outcome above (ADR 0055 plan slice S25b2).
/// Mirrors [`ScopedInviteRedemptionError`]'s own shape and its "own doc" note
/// on why each variant names a distinct reason rather than wrapping an inner
/// error verbatim; also never retried on its own, for the same reason that
/// module's doc gives.
#[derive(Debug, thiserror::Error)]
pub enum ScopedJoinLinkRedemptionError {
    /// The link's own endpoint hint could not be turned into a dialable
    /// address.
    #[error("the join link's endpoint is unusable: {0}")]
    InvalidEndpointHint(#[from] EndpointHintError),
    /// Dialing the link device's hinted address failed (unreachable,
    /// refused, or partitioned in a test).
    #[error("dialing the link device failed: {0}")]
    DialFailed(#[from] ScopedLinkError),
    /// The S11a handshake with the dialed endpoint did not complete --
    /// including a `Requester`/`Invitee` classification refusal
    /// (`UNAUTHORIZED`) when the Space's policy has since switched back to
    /// `INVITE_ONLY`.
    #[error("the handshake with the link device failed: {0}")]
    HandshakeFailed(#[from] ScopedSessionError),
    /// The S25b2 join-link exchange itself did not complete: see
    /// `join.rs`'s own `run_link_issuer_join`/`run_link_requester_join` for
    /// the exact reasons, including a typed `ScopedJoinError::LinkRefused`
    /// when the link device answered `Refused`.
    #[error("the link device refused the join: {0}")]
    JoinRefused(#[from] ScopedJoinError),
    /// The dial, handshake and join-link exchange together did not finish
    /// within [`SCOPED_SESSION_ESTABLISH_DEADLINE`].
    #[error("redeeming the join link exceeded its establishment deadline")]
    TimedOut,
    /// The local system clock is unavailable or out of range (see
    /// [`current_time_ms`]'s own doc).
    #[error("the local system clock is unavailable")]
    ClockUnavailable,
    /// The runtime's own loop was not available to run this redemption --
    /// see [`ScopedInviteRedemptionError::RuntimeShuttingDown`]'s own doc.
    #[error("the scoped room session runtime is shutting down")]
    RuntimeShuttingDown,
}

/// A caller-driven request sent into this runtime's own loop from outside
/// it -- [`ScopedRoomSessionRuntime::redeem_invite`] (ADR 0055 plan slice
/// S15), and, as of ADR 0055 plan slice S23c2a,
/// [`ScopedRoomSessionRuntime::request_attachment_permit`]/
/// [`ScopedRoomSessionRuntime::connected_peers`]. Modelled as a channel plus
/// enum, rather than (say) a `Mutex`-guarded field this method could just
/// write into directly, because the loop already owns every piece of state
/// a command needs to touch (`sessions`, `outbound_attempts`, `in_flight`)
/// and must stay the *only* mutator of it -- exactly why the module doc's
/// "Invite redemption" insists this command runs inside the loop, not
/// beside it.
enum RuntimeCommand {
    RedeemInvite {
        ticket: ScopedInviteTicket,
        reply: oneshot::Sender<Result<RoomId, ScopedInviteRedemptionError>>,
    },
    /// ADR 0055 plan slice S25b2, owner decision 23: redeem a join link --
    /// see [`ScopedRoomSessionRuntime::redeem_join_link`]'s own doc. Unlike
    /// `RedeemInvite`, this carries no account id at all: a join link names
    /// only a room and an endpoint, so there is nothing to key an in-flight
    /// attempt by until the dial's own handshake authenticates a peer.
    RedeemJoinLink {
        join_link: ScopedJoinLink,
        display_name: Option<String>,
        reply: oneshot::Sender<Result<ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError>>,
    },
    /// ADR 0055 plan slice S23c2a, owner decision 21: forward a requester's
    /// attachment-permit request onto `peer_account_id`'s own live session
    /// in `room_id`, if one currently exists -- see
    /// [`ScopedRoomSessionRuntime::request_attachment_permit`]'s own doc.
    RequestAttachmentPermit {
        room_id: RoomId,
        peer_account_id: AccountId,
        origin_operation_id: RoomOperationId,
        reply: oneshot::Sender<
            Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError>,
        >,
    },
    /// ADR 0055 plan slice S23c2a: every peer this runtime currently holds
    /// a live session with in `room_id` -- see
    /// [`ScopedRoomSessionRuntime::connected_peers`]'s own doc. Answered
    /// synchronously, right inside the loop's own command-handling branch
    /// (a plain read of `sessions`, no `.await` involved), unlike
    /// `RequestAttachmentPermit` above.
    ConnectedPeers {
        room_id: RoomId,
        reply: oneshot::Sender<Vec<AccountId>>,
    },
    /// ADR 0055 plan slice S27, owner decision 24: ensure a session with one
    /// specific `(room_id, peer_account_id)`, outside the ordinary fan-out
    /// target and ignoring any retry cooldown -- see
    /// [`ScopedRoomSessionRuntime::ensure_session_with`]'s own doc and the
    /// module doc's "Targeted dial for fetches". `reply` carries whether a
    /// session ended up installed, not a typed error: this command's own
    /// caller ([`crate::scoped_attachment_fetch`]) already has an honest
    /// error of its own to fall back to either way.
    EnsureSession {
        room_id: RoomId,
        peer_account_id: AccountId,
        reply: oneshot::Sender<bool>,
    },
    /// Test-only (ADR 0055 plan slice S27): see
    /// [`ScopedRoomSessionRuntime::outbound_session_count`]'s own doc.
    #[cfg(test)]
    OutboundSessionCount {
        room_id: RoomId,
        reply: oneshot::Sender<usize>,
    },
}

/// One account's scheduler for scoped-room sessions (see the module doc).
/// Construct with [`Self::spawn`]; stop with [`Self::shutdown`]. Dropping
/// this without calling `shutdown` leaves the runtime's task running
/// detached, exactly like [`super::ScopedSyncHandle`]'s own documented
/// behaviour.
pub(crate) struct ScopedRoomSessionRuntime {
    cancel: CancellationToken,
    join: JoinHandle<()>,
    commands: mpsc::Sender<RuntimeCommand>,
    /// Plan slice M07d: the task keeping the account's Space mailbox routes,
    /// once [`Self::keep_space_mailbox_routes`] started one.
    mailbox_routes: Option<JoinHandle<()>>,
}

impl ScopedRoomSessionRuntime {
    /// Starts the reconciliation loop for `identity`'s account.
    /// `dialer`/`listener` are the transport seam
    /// ([`hub_net::ScopedLink`]'s dialer/listener counterparts): production
    /// wires a real [`hub_net::IrohScopedDialer`] and an
    /// `AccountProtocolServer`-owned channel adapter; tests inject
    /// [`hub_net::MemoryNetwork`]'s own dialer/listener so the whole loop
    /// runs with no real network at all.
    #[must_use]
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        dialer: Arc<dyn ScopedDialer>,
        listener: Arc<dyn ScopedListener>,
    ) -> Self {
        Self::spawn_with_fanout(
            app,
            identity,
            device,
            dialer,
            listener,
            ScopedSessionFanout::default(),
        )
    }

    /// Identical to [`Self::spawn`], but with explicit
    /// [`ScopedSessionFanout`] limits rather than
    /// [`ScopedSessionFanout::default`] -- the sibling constructor ADR 0055
    /// plan slice S27 adds so tests can exercise a small bounded fan-out
    /// without changing every existing production call site of `spawn`
    /// itself.
    #[must_use]
    pub(crate) fn spawn_with_fanout(
        app: Arc<HubApp>,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        dialer: Arc<dyn ScopedDialer>,
        listener: Arc<dyn ScopedListener>,
        fanout: ScopedSessionFanout,
    ) -> Self {
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let (commands_tx, commands_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
        let join = tokio::spawn(run(
            app,
            identity,
            device,
            dialer,
            listener,
            fanout,
            task_cancel,
            commands_rx,
        ));
        Self {
            cancel,
            join,
            commands: commands_tx,
            mailbox_routes: None,
        }
    }

    /// Plan slice M07d: runs `keeper` beside this runtime until it stops,
    /// keeping the account's Space mailbox routes naming its hosted mailbox
    /// (see [`super::mailbox_route`]). Its repair pass starts at once.
    pub(crate) fn keep_space_mailbox_routes(&mut self, keeper: super::SpaceMailboxRouteKeeper) {
        self.mailbox_routes = Some(tokio::spawn(keeper.run(self.cancel.clone())));
    }

    /// Signals the loop to stop, tears down every tracked session and
    /// in-flight attempt, and awaits the task's own clean exit, and the
    /// Space mailbox route keeper's if one runs.
    pub(crate) async fn shutdown(self) -> Result<(), ScopedRoomSessionRuntimeError> {
        self.cancel.cancel();
        let sessions = self.join.await;
        let routes = match self.mailbox_routes {
            Some(mailbox_routes) => mailbox_routes.await,
            None => Ok(()),
        };
        sessions
            .and(routes)
            .map_err(|_join_error| ScopedRoomSessionRuntimeError::TaskPanicked)
    }

    /// Redeems an out-of-band [`ScopedInviteTicket`] this account was
    /// handed (G15), joining the Space it names -- ADR 0055 plan slice S15,
    /// the piece nothing before it wired up: [`reconcile_targets`] only
    /// ever dials a peer this store already folds as a current member of an
    /// already-known room, and neither of this crate's own calls into
    /// [`establish_and_join_scoped_session`] (this file's `run_inbound_accept`,
    /// and the join exchange's own issuer/invitee split in `join.rs`) had a
    /// production caller that ever supplied a ticket before this method. An
    /// account holding nothing but a ticket therefore had no way to ever
    /// reach its issuer.
    ///
    /// The dial, handshake and join exchange all run *inside* this
    /// runtime's own loop -- sent in as a [`RuntimeCommand`] over a small
    /// channel and answered over a `oneshot` -- rather than beside it, so a
    /// successful redemption's session lands in the loop's own `sessions`
    /// map through the exact same [`install_session`] call every ordinary
    /// outbound attempt uses (`outbound = true`) and keeps syncing
    /// afterward with no second handshake (`join_tests.rs`'s own
    /// `joined_member_continues_in_the_same_session` proves the underlying
    /// mechanism this relies on). See the module doc's "Invite redemption"
    /// for the full shape and [`run_redemption_attempt`] for the attempt
    /// itself. This `await` only ever blocks the *caller*: the loop itself
    /// never blocks on this call, since the actual dial/handshake/join runs
    /// as an ordinary task on the loop's own `outbound_attempts`
    /// [`JoinSet`], identical in kind to any reconcile-driven attempt.
    ///
    /// Unlike every other failure this runtime handles, a failed redemption
    /// is never quietly retried on a later tick -- redeeming an invite is a
    /// person's own explicit decision, so the outcome (the joined
    /// [`RoomId`], or exactly which typed [`ScopedInviteRedemptionError`]
    /// stopped it) is reported back to this call and nothing else happens
    /// on its own.
    pub(crate) async fn redeem_invite(
        &self,
        ticket: ScopedInviteTicket,
    ) -> Result<RoomId, ScopedInviteRedemptionError> {
        let (reply, reply_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::RedeemInvite { ticket, reply })
            .await
            .map_err(|_send_error| ScopedInviteRedemptionError::RuntimeShuttingDown)?;
        reply_rx
            .await
            .map_err(|_recv_error| ScopedInviteRedemptionError::RuntimeShuttingDown)?
    }

    /// Redeems a [`ScopedJoinLink`] (ADR 0055 plan slice S25b2, owner
    /// decision 23): dials the link's own device, asks to join, and either
    /// installs a joined session (`ScopedJoinLinkRedemption::Joined`,
    /// through the exact same [`install_session`] call `redeem_invite`'s
    /// own successful redemption uses) or leaves nothing installed
    /// (`RequestPending`) when the request was merely stored for later
    /// approval. Sent into this runtime's own loop as a [`RuntimeCommand`]
    /// exactly like [`Self::redeem_invite`], for the same reason that
    /// method's own doc gives -- and, like that method, never retried on
    /// its own: the caller decides whether and when to ask again (a
    /// pending requester's only way to learn the outcome is to redeem the
    /// same link again later).
    pub(crate) async fn redeem_join_link(
        &self,
        join_link: ScopedJoinLink,
        display_name: Option<String>,
    ) -> Result<ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError> {
        let (reply, reply_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::RedeemJoinLink {
                join_link,
                display_name,
                reply,
            })
            .await
            .map_err(|_send_error| ScopedJoinLinkRedemptionError::RuntimeShuttingDown)?;
        reply_rx
            .await
            .map_err(|_recv_error| ScopedJoinLinkRedemptionError::RuntimeShuttingDown)?
    }

    /// ADR 0055 plan slice S23c2a, owner decision 21: requests a one-use
    /// scoped attachment permit from `peer_account_id`'s own live session in
    /// `room_id`, over that exact authenticated session -- forwarded into
    /// this runtime's own loop the same way [`Self::redeem_invite`] is (see
    /// the module doc's "Invite redemption" for why every command like this
    /// runs inside the loop rather than beside it), which resolves
    /// [`ScopedAttachmentPermitRequestError::NoLiveSession`] itself before
    /// ever touching a session, and otherwise clones a cheap
    /// [`super::sync::AttachmentPermitRequester`] out of the session's own
    /// tracked entry and spawns the actual up-to-
    /// [`super::sync::SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`]-bounded
    /// wait onto its own `permit_request_tasks` [`JoinSet`] -- so this
    /// `await` only ever blocks the *caller*, never the loop's own
    /// reconciliation pass, exactly the same shape `redeem_invite`'s own
    /// dial/handshake/join already uses for the identical reason. See
    /// [`super::sync::ScopedSyncHandle::request_attachment_permit`]'s own
    /// doc for the correlation, timeout and outstanding-request bound this
    /// enforces once it reaches the session.
    pub(crate) async fn request_attachment_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        origin_operation_id: RoomOperationId,
    ) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
        let (reply, reply_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::RequestAttachmentPermit {
                room_id,
                peer_account_id,
                origin_operation_id,
                reply,
            })
            .await
            .map_err(|_send_error| ScopedAttachmentPermitRequestError::SessionEnded)?;
        match reply_rx.await {
            Ok(result) => result,
            Err(_recv_error) => Err(ScopedAttachmentPermitRequestError::SessionEnded),
        }
    }

    /// ADR 0055 plan slice S23c2a: the account ids of every peer this
    /// runtime currently holds a live scoped sync session with in
    /// `room_id` -- for a caller (S23c2b) that wants to try more than one
    /// peer in turn for the same attachment. Empty, never an error, when
    /// this runtime's own loop is not available to ask (already shut down,
    /// or every handle dropped without calling [`Self::shutdown`]): unlike
    /// every other method here, there is no meaningfully distinct failure
    /// to report for a request this simple, and "no peers reachable" is
    /// already the honest answer in that case.
    pub(crate) async fn connected_peers(&self, room_id: RoomId) -> Vec<AccountId> {
        let (reply, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::ConnectedPeers { room_id, reply })
            .await
            .is_err()
        {
            return Vec::new();
        }
        reply_rx.await.unwrap_or_default()
    }

    /// ADR 0055 plan slice S27, owner decision 24: ensures this account
    /// holds a live session with `peer_account_id` in `room_id`, dialing one
    /// now if none is already live or already in flight -- outside this
    /// room's ordinary fan-out target
    /// ([`ScopedSessionFanout::outbound_target_per_room`]) and ignoring
    /// `peer_account_id`'s own retry cooldown, if any: a person is waiting
    /// on this exact fetch right now, so the ordinary reconcile pass's own
    /// "try again later" discipline does not apply here. See the module
    /// doc's "Targeted dial for fetches" for the full shape. Still bounded
    /// by the same [`SCOPED_SESSION_ESTABLISH_DEADLINE`] every other
    /// outbound attempt in this file uses.
    ///
    /// Returns once the session is installed (`true`) or the attempt ended
    /// without one (`false`, for any reason: no endpoint known yet, a dial
    /// or handshake failure, or the deadline -- including the runtime
    /// itself being unavailable). A pair that already has an attempt in
    /// flight (an ordinary reconcile-driven dial, a redemption, or another
    /// concurrent call to this same method) is never dialed a second time
    /// in parallel; this call waits for that attempt instead and reports
    /// whether it left the pair with a live session.
    pub(crate) async fn ensure_session_with(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
    ) -> bool {
        let (reply, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::EnsureSession {
                room_id,
                peer_account_id,
                reply,
            })
            .await
            .is_err()
        {
            return false;
        }
        reply_rx.await.unwrap_or(false)
    }

    /// Test-only (ADR 0055 plan slice S27): the number of sessions this
    /// runtime currently tracks for `room_id` that it dialed itself
    /// (`SessionEntry::outbound`, live -- not yet reaped as finished). The
    /// bounded-fan-out tests need to observe this directly, keyed by
    /// direction; no production caller needs anything this specific --
    /// [`Self::connected_peers`] already answers "who", not "which
    /// direction", for every real caller.
    #[cfg(test)]
    pub(crate) async fn outbound_session_count(&self, room_id: RoomId) -> usize {
        let (reply, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::OutboundSessionCount { room_id, reply })
            .await
            .is_err()
        {
            return 0;
        }
        reply_rx.await.unwrap_or(0)
    }
}

#[derive(Clone, Copy)]
struct RetryState {
    consecutive_retries: u32,
    next_attempt_at: Instant,
}

/// A tracked, currently-installed session, tagged with the direction it was
/// established in -- to resolve the same-pair double-dial conflict (see
/// [`install_session`]) and, with when it was installed, to choose which
/// session a rotation closes (see [`rotate_sessions`]).
struct SessionEntry {
    handle: ScopedSyncHandle,
    outbound: bool,
    established: Instant,
}

struct InboundEstablished {
    room_id: RoomId,
    peer_account_id: AccountId,
    handle: ScopedSyncHandle,
    /// The admission this session took against its room's inbound cap,
    /// released by `run` once the session is installed; `None` for an
    /// invitee join or a join-link requester, which the cap never refuses.
    slot: Option<InboundSlot>,
}

/// Per-room session accounting behind owner decision 24's inbound cap
/// ([`ScopedSessionFanout::inbound_limit_per_room`]), shared between `run`
/// and every [`run_inbound_accept`] task it spawns (ADR 0055 plan slices S27
/// and S27c). A room's held count ([`Self::held`]) is every session this
/// device has for it or is about to have: its live tracked sessions in
/// either direction, its outbound attempts in flight, and its member
/// sessions admitted but not yet installed. A member is admitted only while
/// that count is below the cap, and the admission counts from that very
/// moment ([`InboundSlot`]); a reconcile pass dials a member only into a
/// slot it takes the same way ([`Self::take_dial_slots`], ADR 0055 plan
/// slice M11d). Concurrent accepts can therefore never overrun the cap
/// together, nor can inbound members and this device's own dials. An
/// invitee join, a join-link requester and a caller-driven dial (a
/// redemption, [`ScopedRoomSessionRuntime::ensure_session_with`]) are never
/// refused by it, though each counts once it is tracked.
#[derive(Default)]
struct RoomSessionSlots {
    /// Per room: live tracked sessions (either direction) plus outbound
    /// attempts in flight, replaced wholesale by [`refresh_session_slots`].
    tracked: BTreeMap<RoomId, usize>,
    /// Per room: member sessions a [`run_inbound_accept`] task admitted that
    /// `run` has not yet installed or discarded, one per live [`InboundSlot`].
    admitting: BTreeMap<RoomId, usize>,
}

impl RoomSessionSlots {
    /// Every session `room_id` holds on this device or is about to; see
    /// this type's own doc.
    fn held(&self, room_id: RoomId) -> usize {
        self.tracked.get(&room_id).copied().unwrap_or(0)
            + self.admitting.get(&room_id).copied().unwrap_or(0)
    }

    /// ADR 0055 plan slice M11d: keeps of `targets`, a reconcile pass's
    /// dials in each room's preference order, each one while its room still
    /// holds fewer than `limit` sessions, counting it in `tracked` at once,
    /// under the same lock an inbound admission takes. Before this, a pass
    /// dialed up to its outbound target whatever the room held: a device
    /// whose inbound members filled the room while one of its own dials was
    /// down (refused `BUSY`, or ended) dialed back up to its target, over
    /// the cap.
    fn take_dial_slots(
        &mut self,
        targets: Vec<(RoomId, AccountId)>,
        limit: usize,
    ) -> Vec<(RoomId, AccountId)> {
        let mut taken = Vec::with_capacity(targets.len());
        for (room_id, peer_account_id) in targets {
            if self.held(room_id) >= limit {
                continue;
            }
            *self.tracked.entry(room_id).or_insert(0) += 1;
            taken.push((room_id, peer_account_id));
        }
        taken
    }
}

/// One member session [`run_inbound_accept`] admitted under its room's
/// inbound cap, counted in [`RoomSessionSlots::admitting`] until this drops.
/// `run` drops it right after installing (or discarding) the session and
/// refreshing [`RoomSessionSlots::tracked`], so the session is never
/// uncounted in between; an accept that fails before that drops it on its
/// own.
struct InboundSlot {
    slots: Arc<Mutex<RoomSessionSlots>>,
    room_id: RoomId,
}

impl InboundSlot {
    /// Admits one more member session in `room_id` if the room holds fewer
    /// than `limit` sessions on this device, counting it at once.
    fn admit(slots: &Arc<Mutex<RoomSessionSlots>>, room_id: RoomId, limit: usize) -> Option<Self> {
        let mut guard = slots.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.held(room_id) >= limit {
            return None;
        }
        *guard.admitting.entry(room_id).or_insert(0) += 1;
        Some(Self {
            slots: Arc::clone(slots),
            room_id,
        })
    }
}

impl Drop for InboundSlot {
    fn drop(&mut self) {
        let mut guard = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let remaining = match guard.admitting.get_mut(&self.room_id) {
            Some(admitting) => {
                *admitting = admitting.saturating_sub(1);
                *admitting
            }
            None => return,
        };
        if remaining == 0 {
            guard.admitting.remove(&self.room_id);
        }
    }
}

/// What one `outbound_attempts` task produced: either an ordinary
/// reconcile-driven attempt's own folded outcome (see [`run_outbound_attempt`]'s
/// doc on why every one of *its* own failure modes is just `None`) or a
/// caller-driven [`ScopedRoomSessionRuntime::redeem_invite`]'s own typed
/// `Result` (see [`run_redemption_attempt`]). Both kinds of attempt are
/// spawned onto the exact same `JoinSet` and complete through the exact
/// same arm in `run` below -- ADR 0055 plan slice S15's own "Invite
/// redemption" -- so this one type is what lets that arm stay singular
/// instead of duplicating `in_flight`/`install_session` handling per
/// attempt kind.
enum OutboundAttemptOutcome {
    Ordinary(Option<ScopedSyncHandle>),
    Redemption(Result<ScopedSyncHandle, ScopedInviteRedemptionError>),
    /// ADR 0055 plan slice S25b2: a caller-driven `redeem_join_link`
    /// attempt. Spawned onto this same `outbound_attempts` `JoinSet`, but
    /// its own completion is handled entirely through `join_link_replies`,
    /// never through `in_flight` -- see that map's own doc in `run` for
    /// why a join-link attempt has no `(RoomId, AccountId)` to be keyed by
    /// until it completes.
    JoinLinkRedemption(Result<JoinLinkRedemptionOutcome, ScopedJoinLinkRedemptionError>),
}

/// What one successful `JoinLinkRedemption` attempt learned (ADR 0055 plan
/// slice S25b2): the peer account the handshake authenticated -- discovered
/// only by dialing, unlike every other attempt kind here, which already
/// knows its target account up front -- alongside a live handle when the
/// exchange actually joined, or none when it merely stored or was refused
/// and already closed the session cleanly on its own.
struct JoinLinkRedemptionOutcome {
    room_id: RoomId,
    peer_account_id: AccountId,
    handle: Option<ScopedSyncHandle>,
}

#[allow(clippy::too_many_arguments)]
async fn run(
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    dialer: Arc<dyn ScopedDialer>,
    listener: Arc<dyn ScopedListener>,
    fanout: ScopedSessionFanout,
    cancel: CancellationToken,
    mut commands: mpsc::Receiver<RuntimeCommand>,
) {
    let local_account_id = identity.account_id();
    // Plan slice S44e: a device that went offline announces itself again
    // from this start on.
    super::space_presence::network_started(&app);
    let (mut accept_rx, accept_loop_task) = spawn_accept_loop(listener, cancel.clone());
    let mut listener_closed = false;
    let mut commands_closed = false;

    // ADR 0055 plan slices S27 and S27c: the inbound accept path runs each
    // link on its own spawned task (`inbound_accepts`, below) with no access
    // to this loop's own `sessions`/`in_flight` maps, so this is how it
    // learns how many sessions each room already holds, to enforce
    // `fanout.inbound_limit_per_room` (see [`run_inbound_accept`]). Its
    // `tracked` half is refreshed from `sessions` and `in_flight` right after
    // every change to either below ([`refresh_session_slots`]); its
    // `admitting` half is kept by the accept tasks themselves
    // ([`InboundSlot`]).
    let session_slots: Arc<Mutex<RoomSessionSlots>> =
        Arc::new(Mutex::new(RoomSessionSlots::default()));
    // ADR 0055 plan slice S27: the most recent instant this runtime
    // installed a session with each pair, in either direction -- the
    // candidate order [`reconcile_targets`] prefers before falling back to
    // a random pick among the rest (owner decision 24: "preferring members
    // it recently completed a session with"). Never pruned: a pair whose
    // room this device is no longer a member of simply stops being a
    // `reconcile_targets` candidate at all, so a stale entry here is
    // harmless dead weight, not a correctness problem.
    let mut recent: BTreeMap<(RoomId, AccountId), Instant> = BTreeMap::new();

    let mut sessions: BTreeMap<(RoomId, AccountId), SessionEntry> = BTreeMap::new();
    // Keyed by the spawned task's own id (not the pair it targets) so a
    // panicked attempt -- whose `JoinError` never carries this module's own
    // result -- can still be traced back to the pair it was trying to
    // connect and release that pair for a future attempt, exactly
    // `room_live_session_runtime.rs`'s own `worker_tasks`/`jobs` pattern.
    let mut in_flight: HashMap<tokio::task::Id, (RoomId, AccountId)> = HashMap::new();
    // A redemption task's own reply channel, keyed the same way as
    // `in_flight` (and always inserted alongside it -- see the `RuntimeCommand`
    // arm below): an ordinary reconcile-driven attempt's task id never gets
    // an entry here, so the completion arm's `redemption_replies.remove`
    // naturally returns `None` for one. Kept separate from `in_flight`
    // itself (rather than, say, widening that map's value) so `in_flight`'s
    // own long-established `(RoomId, AccountId)` shape -- read by
    // `reconcile_targets`' own caller to skip a pair that already has an
    // attempt running -- stays exactly what it always was.
    let mut redemption_replies: HashMap<
        tokio::task::Id,
        oneshot::Sender<Result<RoomId, ScopedInviteRedemptionError>>,
    > = HashMap::new();
    // ADR 0055 plan slice S25b2: a `RedeemJoinLink` task's own reply
    // channel, keyed by task id like `redemption_replies` but held
    // separately and never mirrored into `in_flight`: an invite ticket
    // already names its issuer account (so `redeem_invite` can key its
    // attempt into the ordinary `(RoomId, AccountId)` bookkeeping before
    // dialing), but a bare join link names only a room and an endpoint --
    // there is no account to key by until this exact attempt's own
    // handshake authenticates one. The completion arm below checks this map
    // first, before ever consulting `in_flight`.
    let mut join_link_replies: HashMap<
        tokio::task::Id,
        oneshot::Sender<Result<ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError>>,
    > = HashMap::new();
    // ADR 0055 plan slice S27: `EnsureSession` callers waiting on an
    // outbound attempt, keyed by that attempt's task id like
    // `redemption_replies`. The attempt may be one an `EnsureSession`
    // started or one already in flight for the same pair (an ordinary
    // reconcile dial, a redemption); either way every waiter is answered
    // when it completes, with whether the pair then has a live session.
    let mut ensure_session_replies: HashMap<tokio::task::Id, Vec<oneshot::Sender<bool>>> =
        HashMap::new();
    let mut retries: BTreeMap<(RoomId, AccountId), RetryState> = BTreeMap::new();
    let mut outbound_attempts: JoinSet<OutboundAttemptOutcome> = JoinSet::new();
    let mut inbound_accepts: JoinSet<Option<InboundEstablished>> = JoinSet::new();
    // ADR 0055 plan slice S23c2a: forwarded `RequestAttachmentPermit`
    // commands, each spawned so the up-to-`SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT`
    // wait for a session's own answer never blocks this loop's own
    // reconciliation pass -- see `ScopedRoomSessionRuntime::request_attachment_permit`'s
    // own doc. `JoinSet<()>`, not a richer outcome type: each task already
    // delivers its own result straight to its caller over the runtime-level
    // `oneshot` it captured, so this set exists purely to let the task run
    // detached from this loop's own stack while still being reaped (never
    // simply `tokio::spawn`-ed and forgotten) and aborted on shutdown.
    let mut permit_request_tasks: JoinSet<()> = JoinSet::new();
    // ADR 0055 plan slice S34d: one sweep watcher per room this device holds
    // or dials a session in, started by the reconcile pass below before the
    // room's first session admits anything (see `super::sweep`).
    let mut sweeps = ScopedSweeps::new(cancel.clone());
    // ADR 0055 plan slice S34f: the introductions this account's use cases
    // queue, taken by every reconcile pass while this loop runs.
    let introductions = app.scoped_room_runtime.introductions();
    introductions.open(local_account_id);

    // Run the first reconciliation pass immediately, before any tick has
    // fired -- this codebase's own established convention for "act once
    // immediately, then periodically" (see `sync.rs`'s own note on
    // `send_all_heads`), never a consumed first `Interval` tick.
    let mut tick = tokio::time::interval_at(Instant::now() + RECONCILE_TICK, RECONCILE_TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut reconcile_needed = true;
    // ADR 0055 plan slice M11h: when the next session rotation is due, and
    // whether the reconcile pass below runs one.
    let mut rotate_at = Instant::now() + rotation_delay();
    let mut rotation_due = false;

    loop {
        if reconcile_needed {
            reconcile_needed = false;
            reap_finished_sessions(local_account_id, &mut sessions, &mut retries, &mut recent)
                .await;
            stop_removed_member_sessions(&app, local_account_id, &mut sessions).await;
            let mut in_flight_pairs: BTreeSet<(RoomId, AccountId)> =
                in_flight.values().copied().collect();
            // ADR 0055 plan slice M11h: a rotation's dial goes first, and
            // the rest of this pass counts it as in flight.
            let mut targets = if rotation_due {
                rotation_due = false;
                rotate_sessions(
                    &app,
                    local_account_id,
                    &mut sessions,
                    &mut recent,
                    &in_flight_pairs,
                    &retries,
                    fanout.outbound_target_per_room,
                    Instant::now(),
                )
                .await
            } else {
                Vec::new()
            };
            in_flight_pairs.extend(targets.iter().copied());
            let session_keys: BTreeSet<(RoomId, AccountId)> = sessions.keys().copied().collect();
            // ADR 0055 plan slice S34f: then the introductions this
            // account's own operations asked for, counted as in flight too.
            let introduced = introduction_dials(
                introductions.take(local_account_id),
                local_account_id,
                &session_keys,
                &in_flight_pairs,
            );
            in_flight_pairs.extend(introduced.iter().copied());
            targets.extend(introduced);
            let outbound_session_keys: BTreeSet<(RoomId, AccountId)> = sessions
                .iter()
                .filter(|(_, entry)| entry.outbound)
                .map(|(key, _)| *key)
                .collect();
            targets.extend(reconcile_targets(
                &app,
                local_account_id,
                &session_keys,
                &outbound_session_keys,
                &in_flight_pairs,
                &retries,
                &recent,
                fanout.outbound_target_per_room,
                Instant::now(),
            ));
            // ADR 0055 plan slice M11d: a dial takes a slot under the
            // room's session cap before it starts, counted from the reap
            // just done, exactly as an inbound member's admission does.
            refresh_session_slots(&sessions, &in_flight, &session_slots);
            let targets = session_slots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take_dial_slots(targets, fanout.inbound_limit_per_room);
            for key in targets {
                let abort_handle = outbound_attempts.spawn(ordinary_attempt_outcome(
                    Arc::clone(&app),
                    Arc::clone(&dialer),
                    Arc::clone(&device),
                    local_account_id,
                    key.0,
                    key.1,
                ));
                in_flight.insert(abort_handle.id(), key);
            }
            refresh_session_slots(&sessions, &in_flight, &session_slots);
            let rooms = sessions.keys().chain(in_flight.values());
            sweeps.watch(&app, &device, rooms.map(|(room_id, _)| *room_id));
        }

        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            maybe_command = commands.recv(), if !commands_closed => {
                match maybe_command {
                    Some(RuntimeCommand::RedeemInvite { ticket, reply }) => {
                        let key = (ticket.room_id, invite_issuer_account_id(&ticket));
                        let abort_handle = outbound_attempts.spawn(redemption_attempt_outcome(
                            Arc::clone(&app),
                            Arc::clone(&dialer),
                            Arc::clone(&device),
                            ticket,
                        ));
                        in_flight.insert(abort_handle.id(), key);
                        redemption_replies.insert(abort_handle.id(), reply);
                        refresh_session_slots(&sessions, &in_flight, &session_slots);
                    }
                    Some(RuntimeCommand::RedeemJoinLink {
                        join_link,
                        display_name,
                        reply,
                    }) => {
                        let abort_handle =
                            outbound_attempts.spawn(join_link_redemption_attempt_outcome(
                                Arc::clone(&app),
                                Arc::clone(&dialer),
                                Arc::clone(&device),
                                join_link,
                                display_name,
                            ));
                        join_link_replies.insert(abort_handle.id(), reply);
                    }
                    Some(RuntimeCommand::RequestAttachmentPermit {
                        room_id,
                        peer_account_id,
                        origin_operation_id,
                        reply,
                    }) => {
                        match sessions.get(&(room_id, peer_account_id)) {
                            Some(entry) if !entry.handle.is_finished() => {
                                let requester = entry.handle.attachment_permit_requester();
                                permit_request_tasks.spawn(async move {
                                    let result = requester.request(origin_operation_id).await;
                                    let _ = reply.send(result);
                                });
                            }
                            _ => {
                                let _ = reply.send(Err(
                                    ScopedAttachmentPermitRequestError::NoLiveSession,
                                ));
                            }
                        }
                    }
                    Some(RuntimeCommand::ConnectedPeers { room_id, reply }) => {
                        let peers: Vec<AccountId> = sessions
                            .iter()
                            .filter(|((session_room_id, _), entry)| {
                                *session_room_id == room_id && !entry.handle.is_finished()
                            })
                            .map(|((_, peer_account_id), _)| *peer_account_id)
                            .collect();
                        let _ = reply.send(peers);
                    }
                    // ADR 0055 plan slice S27: see
                    // `ScopedRoomSessionRuntime::ensure_session_with`'s own
                    // doc. A live, non-finished session answers `true`
                    // immediately, with no new dial. A pair already being
                    // dialed (an ordinary reconcile attempt, a redemption,
                    // or another concurrent `EnsureSession`) is never dialed
                    // a second time in parallel -- this waits on that
                    // attempt instead. Otherwise this reuses
                    // `run_outbound_attempt` completely unchanged (see the
                    // module doc's "Targeted dial for fetches"), sharing the
                    // exact same `in_flight`/`outbound_attempts` bookkeeping
                    // an ordinary attempt does, so its completion is handled
                    // by the exact same arm below.
                    Some(RuntimeCommand::EnsureSession {
                        room_id,
                        peer_account_id,
                        reply,
                    }) => {
                        let key = (room_id, peer_account_id);
                        let already_live = sessions
                            .get(&key)
                            .is_some_and(|entry| !entry.handle.is_finished());
                        let in_flight_task = in_flight
                            .iter()
                            .find(|(_, in_flight_key)| **in_flight_key == key)
                            .map(|(task_id, _)| *task_id);
                        if already_live {
                            let _ = reply.send(true);
                        } else if let Some(task_id) = in_flight_task {
                            ensure_session_replies.entry(task_id).or_default().push(reply);
                        } else {
                            let abort_handle = outbound_attempts.spawn(ordinary_attempt_outcome(
                                Arc::clone(&app),
                                Arc::clone(&dialer),
                                Arc::clone(&device),
                                local_account_id,
                                room_id,
                                peer_account_id,
                            ));
                            in_flight.insert(abort_handle.id(), key);
                            ensure_session_replies.insert(abort_handle.id(), vec![reply]);
                            refresh_session_slots(&sessions, &in_flight, &session_slots);
                        }
                    }
                    // Test-only (ADR 0055 plan slice S27): see
                    // `ScopedRoomSessionRuntime::outbound_session_count`'s
                    // own doc.
                    #[cfg(test)]
                    Some(RuntimeCommand::OutboundSessionCount { room_id, reply }) => {
                        let count = sessions
                            .iter()
                            .filter(|((session_room_id, _), entry)| {
                                *session_room_id == room_id
                                    && entry.outbound
                                    && !entry.handle.is_finished()
                            })
                            .count();
                        let _ = reply.send(count);
                    }
                    // Every `ScopedRoomSessionRuntime` handle (hence every
                    // sender for this channel) was dropped without calling
                    // `shutdown` -- see that type's own doc on what
                    // dropping it leaves running. There is nothing left to
                    // ever send a command again, so this branch is simply
                    // disabled from here on, exactly `listener_closed`'s
                    // own treatment of `accept_rx` running dry.
                    None => commands_closed = true,
                }
            }
            maybe_link = accept_rx.recv(), if !listener_closed => {
                match maybe_link {
                    Some(link) => {
                        inbound_accepts.spawn(run_inbound_accept(
                            Arc::clone(&app),
                            Arc::clone(&device),
                            local_account_id,
                            link,
                            Arc::clone(&session_slots),
                            fanout.inbound_limit_per_room,
                        ));
                    }
                    None => listener_closed = true,
                }
            }
            completed = outbound_attempts.join_next_with_id(), if !outbound_attempts.is_empty() => {
                if let Some(outcome) = completed {
                    let (task_id, attempt) = match outcome {
                        Ok((task_id, attempt)) => (task_id, Some(attempt)),
                        Err(join_error) => (join_error.id(), None),
                    };
                    // ADR 0055 plan slice S25b2: checked first, and
                    // exclusive of the `in_flight`-keyed branch below -- a
                    // `RedeemJoinLink` task's id is only ever registered
                    // here, never in `in_flight` (see `join_link_replies`'
                    // own doc), so at most one of the two `if let`s below
                    // ever matches for a given completion.
                    if let Some(reply) = join_link_replies.remove(&task_id) {
                        match attempt {
                            Some(OutboundAttemptOutcome::JoinLinkRedemption(Ok(outcome))) => {
                                let key = (outcome.room_id, outcome.peer_account_id);
                                let resolved = match outcome.handle {
                                    Some(handle) => {
                                        install_session(
                                            &mut sessions,
                                            &mut recent,
                                            local_account_id,
                                            key,
                                            handle,
                                            true,
                                        )
                                        .await;
                                        ScopedJoinLinkRedemption::Joined(outcome.room_id)
                                    }
                                    None => ScopedJoinLinkRedemption::RequestPending(outcome.room_id),
                                };
                                retries.remove(&key);
                                let _ = reply.send(Ok(resolved));
                            }
                            Some(OutboundAttemptOutcome::JoinLinkRedemption(Err(error))) => {
                                tracing::warn!(
                                    account = ?local_account_id,
                                    ?error,
                                    "scoped session runtime: a join-link redemption failed"
                                );
                                let _ = reply.send(Err(error));
                            }
                            // A task whose id was registered in
                            // `join_link_replies` is always spawned by
                            // `join_link_redemption_attempt_outcome`, which
                            // only ever produces `JoinLinkRedemption` --
                            // unreachable other than a panic (`attempt:
                            // None`), which simply drops `reply` unanswered,
                            // surfacing `RuntimeShuttingDown` to the waiting
                            // caller exactly like every other never-answered
                            // reply in this file.
                            Some(_) | None => {}
                        }
                    } else if let Some(key) = in_flight.remove(&task_id) {
                        // Present only for a redemption's own task id (see
                        // `redemption_replies`' own doc); taken unconditionally
                        // so every arm below -- including a panic, which
                        // matches neither `Some` variant -- lets an
                        // unanswered reply simply drop, surfacing
                        // `RuntimeShuttingDown` to its waiting caller.
                        let redemption_reply = redemption_replies.remove(&task_id);
                        // ADR 0055 plan slice S27: answered after the
                        // match below, once this attempt's session is
                        // installed or not (see `ensure_session_replies`).
                        let ensure_session_waiters =
                            ensure_session_replies.remove(&task_id).unwrap_or_default();
                        match attempt {
                            Some(OutboundAttemptOutcome::Ordinary(Some(handle))) => {
                                install_session(
                                    &mut sessions,
                                    &mut recent,
                                    local_account_id,
                                    key,
                                    handle,
                                    true,
                                )
                                .await;
                                retries.remove(&key);
                            }
                            Some(OutboundAttemptOutcome::Ordinary(None)) => {
                                schedule_retry(&mut retries, key, Instant::now(), None);
                            }
                            Some(OutboundAttemptOutcome::Redemption(Ok(handle))) => {
                                install_session(
                                    &mut sessions,
                                    &mut recent,
                                    local_account_id,
                                    key,
                                    handle,
                                    true,
                                )
                                .await;
                                retries.remove(&key);
                                if let Some(redemption_reply) = redemption_reply {
                                    let _ = redemption_reply.send(Ok(key.0));
                                }
                            }
                            Some(OutboundAttemptOutcome::Redemption(Err(error))) => {
                                tracing::warn!(
                                    account = ?local_account_id,
                                    room = ?key.0,
                                    peer = ?key.1,
                                    ?error,
                                    "scoped session runtime: an invite redemption failed"
                                );
                                if let Some(redemption_reply) = redemption_reply {
                                    let _ = redemption_reply.send(Err(error));
                                }
                            }
                            // `JoinLinkRedemption` never reaches this branch
                            // (see the note above); kept as its own no-op arm
                            // so this match stays exhaustive over the full
                            // `OutboundAttemptOutcome` registry.
                            Some(OutboundAttemptOutcome::JoinLinkRedemption(_)) => {}
                            // The task panicked. An ordinary or `EnsureSession`
                            // attempt (no redemption reply registered) still
                            // gets the usual retry clock; a redemption
                            // instead never schedules one -- see
                            // `redeem_invite`'s own doc on why a redemption's
                            // own failure is never a "try again later" --
                            // and its `redemption_reply`, taken above, has
                            // already simply dropped by now.
                            None => {
                                if redemption_reply.is_none() {
                                    schedule_retry(&mut retries, key, Instant::now(), None);
                                }
                            }
                        }
                        if !ensure_session_waiters.is_empty() {
                            let live = sessions
                                .get(&key)
                                .is_some_and(|entry| !entry.handle.is_finished());
                            for waiter in ensure_session_waiters {
                                let _ = waiter.send(live);
                            }
                        }
                    }
                    refresh_session_slots(&sessions, &in_flight, &session_slots);
                }
            }
            completed = inbound_accepts.join_next(), if !inbound_accepts.is_empty() => {
                if let Some(Ok(Some(established))) = completed {
                    let InboundEstablished {
                        room_id,
                        peer_account_id,
                        handle,
                        slot,
                    } = established;
                    let key = (room_id, peer_account_id);
                    retries.remove(&key);
                    install_session(
                        &mut sessions,
                        &mut recent,
                        local_account_id,
                        key,
                        handle,
                        false,
                    )
                    .await;
                    // `tracked` counts the session from this refresh on, so
                    // only now may its admission slot go: releasing it first
                    // would leave a moment where neither counts it.
                    refresh_session_slots(&sessions, &in_flight, &session_slots);
                    drop(slot);
                }
            }
            // ADR 0055 plan slice S23c2a: reaps a finished
            // `RequestAttachmentPermit` forwarding task. Nothing to do with
            // either outcome -- a normal completion already delivered its
            // own result straight to its own caller over its own
            // runtime-level `oneshot`, and a panic only means that
            // `oneshot::Sender` simply dropped unanswered, surfacing
            // `SessionEnded` to that caller exactly like every other
            // never-answered reply in this file.
            _ = permit_request_tasks.join_next(), if !permit_request_tasks.is_empty() => {}
            // ADR 0055 plan slice S34f: a use case queued an introduction;
            // the pass it wakes takes it.
            () = introductions.requested() => {
                reconcile_needed = true;
            }
            () = tokio::time::sleep_until(rotate_at) => {
                rotation_due = true;
                reconcile_needed = true;
                rotate_at = Instant::now() + rotation_delay();
            }
            _ = tick.tick() => {
                reconcile_needed = true;
            }
        }
    }

    introductions.close(local_account_id);
    let mut shutdowns: JoinSet<()> = JoinSet::new();
    for (_, entry) in sessions {
        shutdowns.spawn(async move {
            let _ = entry.handle.stop().await;
        });
    }
    while shutdowns.join_next().await.is_some() {}
    outbound_attempts.shutdown().await;
    inbound_accepts.shutdown().await;
    permit_request_tasks.shutdown().await;
    sweeps.shutdown().await;
    let _ = accept_loop_task.await;
    // Plan slice S44e: every session ended; each Space's presence and
    // typing task ends with its books until the next start.
    super::space_presence::network_stopped(&app);
}

/// Installs `handle` as the session for `key`, resolving a same-tick
/// conflict with an already-active session of the *other* direction (both
/// members of a pair dialed each other at roughly the same moment; see the
/// module doc's "Same-pair double dial") by keeping whichever direction the
/// *smaller* of the two account ids initiated: this side's own outbound
/// dial was initiated by `local_account_id`, the inbound one by `key.1`
/// (the peer), so the two ends of a pair always compare the very same two
/// ids -- just from each side's own "local vs peer" view -- and always
/// agree on the one link that survives. A rule based on local role alone
/// (initiator vs responder) can never do this: it is the mirror image on
/// each side, so both sides would each keep a *different* one of the two
/// redundant links, and stopping the other cascades a clean `DONE` close
/// across to the peer's own kept link, tearing both down and restarting the
/// race forever. A same-direction arrival (a fresh reconnect superseding a
/// session that already ended) always just replaces the old one -- there is
/// no conflict to resolve.
///
/// A redemption's own successful session ([`ScopedRoomSessionRuntime::redeem_invite`],
/// ADR 0055 plan slice S15) is installed here the exact same way, always
/// with `outbound = true`: from the peer's own side, a session that landed
/// through the invitee having just redeemed a ticket is indistinguishable
/// from any other outbound dial, so nothing about this tie-break needs to
/// special-case it.
async fn install_session(
    sessions: &mut BTreeMap<(RoomId, AccountId), SessionEntry>,
    recent: &mut BTreeMap<(RoomId, AccountId), Instant>,
    local_account_id: AccountId,
    key: (RoomId, AccountId),
    handle: ScopedSyncHandle,
    outbound: bool,
) {
    if let Some(existing) = sessions.get(&key)
        && !existing.handle.is_finished()
        && existing.outbound != outbound
    {
        let smaller_id_is_outbound = local_account_id < key.1;
        let keep_new = outbound == smaller_id_is_outbound;
        tracing::debug!(
            account = ?local_account_id,
            room = ?key.0,
            peer = ?key.1,
            existing_outbound = existing.outbound,
            new_outbound = outbound,
            keep_new,
            "scoped session runtime: resolving a same-pair double dial"
        );
        if !keep_new {
            let _ = handle.stop().await;
            return;
        }
    }
    let entry = SessionEntry {
        handle,
        outbound,
        established: Instant::now(),
    };
    if let Some(previous) = sessions.insert(key, entry) {
        let _ = previous.handle.stop().await;
    }
    // ADR 0055 plan slice S27: record this pair as the most recently
    // sessioned -- [`reconcile_targets`]'s own candidate order reads this --
    // after the successful `insert` above, in either direction: a
    // `redeem_invite`/`redeem_join_link` success installs exactly the same
    // way an ordinary outbound or inbound session does (see this function's
    // own doc), and every one of those should count equally. The caller
    // refreshes the inbound cap's own count ([`refresh_session_slots`]).
    recent.insert(key, Instant::now());
}

/// Recomputes [`RoomSessionSlots::tracked`] from `sessions` -- live entries
/// only, so a session that already ended but is not yet reaped no longer
/// counts -- and `in_flight`, replacing it wholesale (ADR 0055 plan slices
/// S27 and S27c). `run` calls this right after every change to either:
/// each reconcile pass (reaps and new attempts), every caller-driven
/// attempt it spawns, every attempt that completes and every inbound
/// session it installs. While an attempt or an admitted member is being
/// installed, the shared count still holds it as that attempt or that
/// admission ([`InboundSlot`]), so no session this loop holds is ever
/// missing from it.
fn refresh_session_slots(
    sessions: &BTreeMap<(RoomId, AccountId), SessionEntry>,
    in_flight: &HashMap<tokio::task::Id, (RoomId, AccountId)>,
    session_slots: &Mutex<RoomSessionSlots>,
) {
    let mut tracked: BTreeMap<RoomId, usize> = BTreeMap::new();
    let live_rooms = sessions
        .iter()
        .filter(|(_, entry)| !entry.handle.is_finished())
        .map(|((room_id, _), _)| *room_id);
    let in_flight_rooms = in_flight.values().map(|(room_id, _)| *room_id);
    for room_id in live_rooms.chain(in_flight_rooms) {
        *tracked.entry(room_id).or_insert(0_usize) += 1;
    }
    session_slots
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .tracked = tracked;
}

/// Removes every tracked session whose handle already reports finished,
/// logging how it ended at debug level and scheduling a retry for each.
/// Awaiting `stop()` here never actually waits on live work: the handle
/// already finished on its own, so this only drains its already-computed
/// result (see [`super::ScopedSyncHandle::stop`]'s own doc for why
/// cancelling an already-finished task is a harmless no-op). A session the
/// peer ended with a `BUSY` close (ADR 0055 plan slice S27c; see the module
/// doc's "Backoff and the establishment deadline") holds its pair's next
/// attempt back for at least the close's own `retry_after_ms`, and leaves
/// `recent`: a refusal is not a session this device completed.
async fn reap_finished_sessions(
    local_account_id: AccountId,
    sessions: &mut BTreeMap<(RoomId, AccountId), SessionEntry>,
    retries: &mut BTreeMap<(RoomId, AccountId), RetryState>,
    recent: &mut BTreeMap<(RoomId, AccountId), Instant>,
) {
    let ended: Vec<(RoomId, AccountId)> = sessions
        .iter()
        .filter(|(_, entry)| entry.handle.is_finished())
        .map(|(key, _)| *key)
        .collect();
    for key in ended {
        if let Some(entry) = sessions.remove(&key) {
            let result = entry.handle.stop().await;
            let busy_retry_after = result
                .as_ref()
                .err()
                .and_then(sync::ScopedSyncError::busy_retry_after);
            tracing::debug!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                outbound = entry.outbound,
                ?result,
                ?busy_retry_after,
                "scoped session runtime: session ended; scheduling a retry"
            );
            if busy_retry_after.is_some() {
                recent.remove(&key);
            }
            schedule_retry(retries, key, Instant::now(), busy_retry_after);
        }
    }
}

/// Stops every tracked session whose peer this device's own state says a
/// kick, ban or leave removed from the session's Space (ADR 0055 plan slice
/// S31b) -- an account that joined there
/// (`authoring::space_joined_accounts`) and is no current member -- so a
/// denied member stops receiving anything within one [`RECONCILE_TICK`] of
/// this device admitting its denial; [`reconcile_targets`] never dials it
/// again. The stop is the session's own clean `DONE` close, and the pair
/// gets no retry. Only a removal this device has admitted counts: a peer it
/// has not seen join yet -- the issuer a freshly redeemed invite is still
/// catching up from -- keeps its session. So does every session of a Space
/// this device's own account left or was removed from: its peers end those
/// once they admit the denial, which that very session may be what carries
/// to them.
async fn stop_removed_member_sessions(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    sessions: &mut BTreeMap<(RoomId, AccountId), SessionEntry>,
) {
    let rooms: BTreeSet<RoomId> = sessions.keys().map(|(room_id, _)| *room_id).collect();
    let mut removed = Vec::new();
    for room_id in rooms {
        match removed_member_sessions(app, room_id, sessions) {
            Ok(room_removed) => removed.extend(room_removed),
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading space membership failed; keeping its sessions"
                );
            }
        }
    }
    for key in removed {
        if let Some(entry) = sessions.remove(&key) {
            tracing::debug!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                "scoped session runtime: the peer is no longer a member; ending its session"
            );
            let _ = entry.handle.stop().await;
        }
    }
}

/// Every session in `room_id` whose peer joined that Space and is no
/// current member of it, per this device's own state: see
/// [`stop_removed_member_sessions`]. The joined accounts are decoded only
/// when some peer is not a current member, so a pass with nothing to end
/// costs one cached fold.
fn removed_member_sessions(
    app: &Arc<HubApp>,
    room_id: RoomId,
    sessions: &BTreeMap<(RoomId, AccountId), SessionEntry>,
) -> Result<Vec<(RoomId, AccountId)>, ScopedRoomError> {
    let state = authoring::fetch_state(app, room_id, &[authoring::space_scope(room_id)])?;
    let mut not_members: Vec<(RoomId, AccountId)> = sessions
        .keys()
        .filter(|(session_room_id, peer_account_id)| {
            *session_room_id == room_id && !state.is_member(*peer_account_id)
        })
        .copied()
        .collect();
    if not_members.is_empty() {
        return Ok(not_members);
    }
    let joined = authoring::space_joined_accounts(app.store(), room_id)?;
    not_members.retain(|(_, peer_account_id)| joined.contains(peer_account_id));
    Ok(not_members)
}

/// Every `(room, peer)` pair that should start a fresh outbound attempt
/// this pass: a current member pairing with no active session, no attempt
/// already in flight, and no still-cooling-down retry, now additionally
/// bounded per room to at most `outbound_target_per_room` (ADR 0055 plan
/// slice S27, owner decision 24) -- counting, for that bound, only this
/// device's own outbound sessions for the room (`outbound_sessions`) and
/// its attempts already in `in_flight` for it. Inbound sessions never count
/// toward it (ADR 0055 plan slice S27c): a device whose inbound sessions
/// filled its target used to stop dialing, so devices that only accepted
/// clustered, and the twenty-member test's session graph settled into
/// components the owner could not reach. Every device dialing its own
/// random targets keeps the graph connected, while decision 24's inbound
/// cap still bounds what any one device serves. A room with fewer eligible
/// candidates than its own remaining budget simply returns all of them,
/// exactly this function's pre-S27 behaviour; see the module doc's own
/// reasoning for why the underlying per-pair filters alone already cover
/// "on startup", "after a new room/channel is authored" and "when a peer's
/// endpoint becomes known".
///
/// Candidate order within a room, once its remaining budget is known:
/// members `recent` already records an instant for, newest first (owner
/// decision 24: "preferring members it recently completed a session with"),
/// then every other eligible member in a fresh random order drawn this pass
/// ([`shuffle_randomly`]) -- never a stable order a peer could anticipate,
/// and never the same losing candidates starved pass after pass. Only the
/// first `remaining` of that ordered list are returned; the rest are simply
/// not dialed this pass; nothing already established is ever touched here.
///
/// Before that fill, [`PrivateChannelCover::dials`] picks the candidates
/// that bring every private channel this device reads back to its cover
/// (ADR 0055 plan slice M11f), counting the room's live sessions and dials
/// in flight: they come first in the room's targets and count toward its
/// outbound target, which they alone may exceed. `run`'s cap on the room's
/// sessions still applies to them, and a candidate is one as above, so a
/// peer that refused `BUSY` or is waiting out a retry is not dialed early.
#[allow(clippy::too_many_arguments)]
fn reconcile_targets(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    sessions: &BTreeSet<(RoomId, AccountId)>,
    outbound_sessions: &BTreeSet<(RoomId, AccountId)>,
    in_flight: &BTreeSet<(RoomId, AccountId)>,
    retries: &BTreeMap<(RoomId, AccountId), RetryState>,
    recent: &BTreeMap<(RoomId, AccountId), Instant>,
    outbound_target_per_room: usize,
    now: Instant,
) -> Vec<(RoomId, AccountId)> {
    let store = app.store();
    let room_ids = match store.room_scoped_known_rooms() {
        Ok(room_ids) => room_ids,
        Err(error) => {
            tracing::warn!(
                account = ?local_account_id,
                ?error,
                "scoped session runtime: listing known scoped rooms failed; dialing nothing this pass"
            );
            return Vec::new();
        }
    };
    let mut targets = Vec::new();
    for room_id in room_ids {
        let space_scope = authoring::space_scope(room_id);
        let state = match authoring::fetch_state(app, room_id, &[space_scope]) {
            Ok(state) => state,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading space state failed; skipping this room"
                );
                continue;
            }
        };
        if !state.is_member(local_account_id) {
            continue;
        }
        let mut candidates = Vec::new();
        // Current members only (ADR 0055 plan slice S31b): an account a
        // kick, ban or leave removed is never dialed again.
        for (peer_account_id, _) in state.members() {
            if peer_account_id == local_account_id {
                continue;
            }
            let key = (room_id, peer_account_id);
            if sessions.contains(&key) || in_flight.contains(&key) {
                continue;
            }
            if retries
                .get(&key)
                .is_some_and(|retry| retry.next_attempt_at > now)
            {
                continue;
            }
            candidates.push(key);
        }
        if candidates.is_empty() {
            continue;
        }
        // ADR 0055 plan slice M11f: the private-channel cover dials first,
        // past the outbound target if it must.
        let cover = match PrivateChannelCover::load(app, room_id, local_account_id, &state) {
            Ok(cover) => cover,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading the room's private channels failed; \
                     covering none this pass"
                );
                PrivateChannelCover::default()
            }
        };
        let connected: BTreeSet<AccountId> = sessions
            .iter()
            .chain(in_flight)
            .filter(|key| key.0 == room_id)
            .map(|key| key.1)
            .collect();
        let peers: Vec<AccountId> = candidates.iter().map(|key| key.1).collect();
        let recent_at = |peer: AccountId| recent.get(&(room_id, peer)).copied();
        let cover_dials = cover.dials(&connected, &peers, recent_at);
        candidates.retain(|key| !cover_dials.contains(&key.1));
        targets.extend(cover_dials.iter().map(|peer| (room_id, *peer)));
        let held_for_room = outbound_sessions
            .iter()
            .filter(|key| key.0 == room_id)
            .count()
            + in_flight.iter().filter(|key| key.0 == room_id).count()
            + cover_dials.len();
        let remaining = outbound_target_per_room.saturating_sub(held_for_room);
        if remaining == 0 {
            continue;
        }
        let (mut recent_first, mut rest): (Vec<_>, Vec<_>) = candidates
            .into_iter()
            .partition(|key| recent.contains_key(key));
        recent_first.sort_by_key(|key| Reverse(recent.get(key).copied()));
        shuffle_randomly(&mut rest);
        recent_first.extend(rest);
        targets.extend(recent_first.into_iter().take(remaining));
    }
    targets
}

/// ADR 0055 plan slice S34f: the dials `introductions` asks for, in order
/// (see [`ScopedIntroductions`]): of each introduction's accounts, the first
/// [`MAX_INTRODUCTIONS_PER_OPERATION`] that are not the local account and
/// that this device holds no session with (`sessions`) and is not dialing
/// already (`in_flight`, or an earlier introduction of this pass). A room's
/// session cap applies to them afterwards, as to every dial of the pass;
/// retry cooldowns and the outbound target do not.
fn introduction_dials(
    introductions: Vec<Introduction>,
    local_account_id: AccountId,
    sessions: &BTreeSet<(RoomId, AccountId)>,
    in_flight: &BTreeSet<(RoomId, AccountId)>,
) -> Vec<(RoomId, AccountId)> {
    let mut dials: Vec<(RoomId, AccountId)> = Vec::new();
    for Introduction { room_id, accounts } in introductions {
        let mut introduced = 0;
        for peer_account_id in accounts {
            if introduced == MAX_INTRODUCTIONS_PER_OPERATION {
                break;
            }
            let key = (room_id, peer_account_id);
            if peer_account_id == local_account_id
                || sessions.contains(&key)
                || in_flight.contains(&key)
                || dials.contains(&key)
            {
                continue;
            }
            dials.push(key);
            introduced += 1;
        }
    }
    dials
}

/// ADR 0055 plan slice M11h: one session rotation in every room that allows
/// one. A device keeps each session until it ends, and each pass dials only
/// into free outbound slots, so once a network split heals, a Space whose
/// devices each filled their outbound slots with members of their own side
/// stays split: gossip and anti-entropy run only over sessions that exist.
/// Rotation is the shuffle HyParView performs, without its membership
/// protocol: in a room where [`rotation_victim`] finds a session to close,
/// this closes it -- a clean `DONE` close, with no retry, and the pair
/// leaves `recent` so the random fill does not dial it straight back -- and
/// returns a dial to a member drawn at random among those this device holds
/// no session with, dials nobody in, and is not waiting out a retry for.
/// With no such member it closes nothing. The session graph so stays a
/// random graph, and a split heals within a few rotations. `run` calls this
/// once every [`rotation_delay`], before the pass's other dials, which count
/// the returned ones as in flight.
#[allow(clippy::too_many_arguments)]
async fn rotate_sessions(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    sessions: &mut BTreeMap<(RoomId, AccountId), SessionEntry>,
    recent: &mut BTreeMap<(RoomId, AccountId), Instant>,
    in_flight: &BTreeSet<(RoomId, AccountId)>,
    retries: &BTreeMap<(RoomId, AccountId), RetryState>,
    outbound_target: usize,
    now: Instant,
) -> Vec<(RoomId, AccountId)> {
    let rooms: BTreeSet<RoomId> = sessions.keys().map(|(room_id, _)| *room_id).collect();
    let mut dials = Vec::new();
    for room_id in rooms {
        let room_sessions: Vec<RoomSession> = sessions
            .iter()
            .filter(|((session_room_id, _), entry)| {
                *session_room_id == room_id && !entry.handle.is_finished()
            })
            .map(|((_, peer), entry)| RoomSession {
                peer: *peer,
                outbound: entry.outbound,
                established: entry.established,
            })
            .collect();
        let outbound_held = room_sessions
            .iter()
            .filter(|session| session.outbound)
            .count()
            + in_flight.iter().filter(|key| key.0 == room_id).count();
        if !rotation_allowed(room_sessions.len(), outbound_held, outbound_target) {
            continue;
        }
        let space_scope = authoring::space_scope(room_id);
        let state = match authoring::fetch_state(app, room_id, &[space_scope]) {
            Ok(state) => state,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading space state failed; rotating nothing here"
                );
                continue;
            }
        };
        if !state.is_member(local_account_id) {
            continue;
        }
        let mut newcomers: Vec<AccountId> = state
            .members()
            .map(|(peer_account_id, _)| peer_account_id)
            .filter(|peer_account_id| {
                let key = (room_id, *peer_account_id);
                *peer_account_id != local_account_id
                    && !sessions.contains_key(&key)
                    && !in_flight.contains(&key)
                    && !retries
                        .get(&key)
                        .is_some_and(|retry| retry.next_attempt_at > now)
            })
            .collect();
        shuffle_randomly(&mut newcomers);
        let Some(&newcomer) = newcomers.first() else {
            continue;
        };
        let cover = match PrivateChannelCover::load(app, room_id, local_account_id, &state) {
            Ok(cover) => cover,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading the room's private channels failed; \
                     rotating nothing here"
                );
                continue;
            }
        };
        let victim = rotation_victim(&cover, &room_sessions, outbound_held, outbound_target);
        let Some(victim) = victim else {
            continue;
        };
        let key = (room_id, victim);
        if let Some(entry) = sessions.remove(&key) {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?victim,
                ?newcomer,
                "scoped session runtime: rotating the oldest outbound session to a random member"
            );
            let _ = entry.handle.stop().await;
        }
        recent.remove(&key);
        dials.push((room_id, newcomer));
    }
    dials
}

/// ADR 0055 plan slice M11h: whether a room holding `sessions` live
/// sessions, `outbound_held` of them dialed by this device or being dialed,
/// may rotate one: it holds at least [`SESSION_ROTATION_MIN_SESSIONS`], and
/// this device's outbound dials there, a nonzero `outbound_target`, are all
/// in use. A device configured to dial nobody never rotates.
fn rotation_allowed(sessions: usize, outbound_held: usize, outbound_target: usize) -> bool {
    sessions >= SESSION_ROTATION_MIN_SESSIONS
        && outbound_target > 0
        && outbound_held >= outbound_target
}

/// ADR 0055 plan slice M11h: the peer of the session [`rotate_sessions`]
/// closes in a room whose live sessions are `sessions`, if any: none unless
/// [`rotation_allowed`], and otherwise the oldest outbound session no
/// private channel's cover needs ([`PrivateChannelCover::needs`]), so a
/// rotation never takes a private channel below its cover.
pub(super) fn rotation_victim(
    cover: &PrivateChannelCover,
    sessions: &[RoomSession],
    outbound_held: usize,
    outbound_target: usize,
) -> Option<AccountId> {
    if !rotation_allowed(sessions.len(), outbound_held, outbound_target) {
        return None;
    }
    let connected: BTreeSet<AccountId> = sessions.iter().map(|session| session.peer).collect();
    sessions
        .iter()
        .filter(|session| session.outbound && !cover.needs(&connected, session.peer))
        .min_by_key(|session| (session.established, session.peer))
        .map(|session| session.peer)
}

/// ADR 0055 plan slice M11h: the wait until this device's next session
/// rotation: [`SESSION_ROTATION_PERIOD`] plus a uniformly random share of
/// [`SESSION_ROTATION_JITTER`], drawn from OS entropy; none of it should
/// that fail, as [`schedule_retry`]'s own jitter falls back.
fn rotation_delay() -> Duration {
    let mut entropy = OsEntropy;
    let mut bytes = [0_u8; 8];
    if entropy.fill(&mut bytes).is_err() {
        return SESSION_ROTATION_PERIOD;
    }
    let share = u64::from_le_bytes(bytes) as f64 / u64::MAX as f64;
    SESSION_ROTATION_PERIOD + SESSION_ROTATION_JITTER.mul_f64(share)
}

/// Shuffles `items` into a fresh, uniformly random order using OS entropy
/// (production's own convention for anything here that must not be
/// predictable -- see [`schedule_retry`]'s own identical use of
/// [`OsEntropy`] for retry jitter). Drawn fresh every call, never a seeded
/// or otherwise deterministic sequence: ADR 0055 plan slice S27, owner
/// decision 24 calls for "choosing randomly among the rest" on *each*
/// reconcile pass, not a stable pseudo-random order a peer -- or this
/// process's own future passes -- could anticipate or that could starve the
/// same losing candidates forever.
///
/// A plain Fisher-Yates shuffle: for each index from the end down to 1,
/// swap it with a uniformly random index at or before it. A `fill` failure
/// (practically unreachable -- see [`OsEntropy`]'s own doc) simply stops
/// the shuffle where it is, leaving the remaining prefix in whatever order
/// it already had -- exactly how [`schedule_retry`]'s own `jitter` closure
/// treats the identical failure (falls back rather than propagating an
/// error for something this deep in a best-effort scheduling pass).
fn shuffle_randomly<T>(items: &mut [T]) {
    let mut entropy = OsEntropy;
    for index in (1..items.len()).rev() {
        let mut bytes = [0_u8; 8];
        if entropy.fill(&mut bytes).is_err() {
            break;
        }
        let random_index = (u64::from_le_bytes(bytes) % (index as u64 + 1)) as usize;
        items.swap(index, random_index);
    }
}

/// Records `key`'s next attempt time via [`RoomRecoveryRetrySchedule`],
/// drawing jitter from OS entropy (production's own convention for this
/// schedule -- see that type's doc comment -- rather than a deterministic
/// test seed: every test here asserts a *bound* on the resulting delay,
/// never an exact value). `busy_retry_after` -- the `retry_after_ms` of the
/// `BUSY` close that ended the pair's last session, if that is how it
/// ended (ADR 0055 plan slice S27c) -- is a floor on the delay: the next
/// attempt waits for whichever of it and the schedule's own delay is
/// longer.
fn schedule_retry(
    retries: &mut BTreeMap<(RoomId, AccountId), RetryState>,
    key: (RoomId, AccountId),
    now: Instant,
    busy_retry_after: Option<Duration>,
) {
    let schedule = RoomRecoveryRetrySchedule;
    let consecutive_retries = retries
        .get(&key)
        .map_or(0, |retry| retry.consecutive_retries);
    let mut jitter = |max_ms: u64| -> u64 {
        if max_ms == 0 {
            return 0;
        }
        let mut entropy = OsEntropy;
        let mut bytes = [0_u8; 8];
        if entropy.fill(&mut bytes).is_err() {
            return 0;
        }
        u64::from_le_bytes(bytes) % (max_ms + 1)
    };
    let (delay, next_consecutive_retries) = schedule.next_delay(consecutive_retries, &mut jitter);
    let delay = busy_retry_after.map_or(delay, |retry_after| delay.max(retry_after));
    retries.insert(
        key,
        RetryState {
            consecutive_retries: next_consecutive_retries,
            next_attempt_at: now + delay,
        },
    );
}

/// One outbound attempt: resolve an endpoint, dial and handshake (bounded by
/// [`SCOPED_SESSION_ESTABLISH_DEADLINE`]), then hand the established session
/// to [`spawn_scoped_sync`]. Returns `None` -- never an error the caller
/// must inspect further -- for every failure mode alike (no endpoint known
/// yet, dial failure, handshake failure, the deadline): every one of them is
/// equally "try again later", per the module doc's own reasoning.
async fn run_outbound_attempt(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> Option<ScopedSyncHandle> {
    let endpoint_ids = match app
        .scoped_rooms()
        .peer_active_endpoint_ids(room_id, peer_account_id)
    {
        Ok(endpoint_ids) => endpoint_ids,
        Err(error) => {
            tracing::warn!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                ?error,
                "scoped session runtime: reading a peer's endpoints failed"
            );
            return None;
        }
    };
    let Some(endpoint_id) = endpoint_ids.into_iter().next() else {
        tracing::debug!(
            account = ?local_account_id,
            room = ?room_id,
            peer = ?peer_account_id,
            "scoped session runtime: no endpoint known for the peer yet"
        );
        return None;
    };
    let remote = match endpoint_addr_from_device_route(endpoint_id, None) {
        Ok(remote) => remote,
        Err(error) => {
            tracing::warn!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                ?error,
                "scoped session runtime: a peer's endpoint route is unusable"
            );
            return None;
        }
    };

    let outcome = tokio::time::timeout(
        SCOPED_SESSION_ESTABLISH_DEADLINE,
        dial_and_handshake(&app, &dialer, &device, room_id, peer_account_id, remote),
    )
    .await;

    match outcome {
        Ok(Some((link, session))) => Some(spawn_scoped_sync(app, link, session, device)),
        Ok(None) => {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                "scoped session runtime: dial or handshake did not establish a session"
            );
            None
        }
        Err(_elapsed) => {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                "scoped session runtime: dial and handshake exceeded the establishment deadline"
            );
            None
        }
    }
}

async fn dial_and_handshake(
    app: &Arc<HubApp>,
    dialer: &Arc<dyn ScopedDialer>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    peer_account_id: AccountId,
    remote: IrohEndpointAddr,
) -> Option<(Arc<dyn ScopedLink>, EstablishedScopedSession)> {
    let link = dialer.dial(remote, ALPN_ROOM_SCOPED_SESSION).await.ok()?;
    let now_ms = current_time_ms()?;
    let session = scoped_session_initiate(app, Arc::clone(&link), room_id, device, now_ms)
        .await
        .ok()?;
    // Defensive: only ever trust a handshake that authenticated the exact
    // account this attempt targeted. `scoped_session_initiate` already
    // verifies the peer's proof against their own accepted authority; this
    // just refuses to file the result under the wrong key if it somehow
    // didn't.
    if session.peer_account_id != peer_account_id {
        return None;
    }
    Some((link, session))
}

/// Runs [`run_outbound_attempt`] and folds its result into the
/// [`OutboundAttemptOutcome`] both it and [`redemption_attempt_outcome`]
/// feed into the shared `outbound_attempts` [`JoinSet`] -- see that type's
/// own doc. A thin wrapper rather than changing `run_outbound_attempt`'s
/// own return type: that function is `reconcile_targets`' own established,
/// separately-reasoned-about attempt shape, and nothing about it needs to
/// know its result is about to be wrapped.
async fn ordinary_attempt_outcome(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> OutboundAttemptOutcome {
    OutboundAttemptOutcome::Ordinary(
        run_outbound_attempt(
            app,
            dialer,
            device,
            local_account_id,
            room_id,
            peer_account_id,
        )
        .await,
    )
}

/// Runs [`run_redemption_attempt`] and folds its result into the same
/// [`OutboundAttemptOutcome`] [`ordinary_attempt_outcome`] produces -- see
/// that function's own doc for why this wrapping, rather than changing
/// either attempt function's own return type, is what lets both share one
/// `JoinSet`.
async fn redemption_attempt_outcome(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    ticket: ScopedInviteTicket,
) -> OutboundAttemptOutcome {
    OutboundAttemptOutcome::Redemption(run_redemption_attempt(app, dialer, device, ticket).await)
}

/// The ticket's own issuer account id: whoever authored the
/// `TARGET_INVITE_CREATED` operation it carries. Read entirely off the
/// ticket's own already-signed content, with no store lookup -- exactly
/// what lets the `RuntimeCommand::RedeemInvite` arm in `run` key its
/// attempt into the loop's ordinary `(RoomId, AccountId)` bookkeeping
/// before any dial has even started.
fn invite_issuer_account_id(ticket: &ScopedInviteTicket) -> AccountId {
    ticket.invite_operation.unsigned.id_body.author_account_id
}

/// One caller-driven [`ScopedRoomSessionRuntime::redeem_invite`] attempt --
/// see the module doc's "Invite redemption" for the overall shape, and
/// [`run_outbound_attempt`], which this mirrors closely: resolve an
/// endpoint, then run a dial/handshake/join sequence bounded by
/// [`SCOPED_SESSION_ESTABLISH_DEADLINE`] -- the join exchange included,
/// since for a first-time invitee it is as much a part of establishing this
/// session as the handshake is: there is no ordinary sync loop to hand off
/// to until it completes.
///
/// Two differences from `run_outbound_attempt`, both structural rather than
/// incidental:
///
/// - The address is the full one the ticket's own
///   [`super::ScopedEndpointHint`] carries
///   ([`super::ScopedEndpointHint::endpoint_addr`]: the issuer's endpoint id
///   plus its direct addresses and relay URLs, ADR 0055 plan slice S17b --
///   a bare id would resolve only where discovery does, never in
///   local-only mode), never
///   [`super::ScopedRoomUseCases::peer_active_endpoint_ids`]: that helper
///   resolves an endpoint from an *already accepted* account authority, and
///   a first-time invitee holds none for the issuer at all until the
///   handshake below completes.
/// - Every failure is a distinct, typed [`ScopedInviteRedemptionError`]
///   rather than `run_outbound_attempt`'s own folded `None`. That function's
///   only caller is this same reconciliation loop, which always has a next
///   tick to try again on; this function's result instead flows straight
///   back to a person who just asked to join a Space and is waiting to be
///   told whether it worked -- see `redeem_invite`'s own doc.
async fn run_redemption_attempt(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    ticket: ScopedInviteTicket,
) -> Result<ScopedSyncHandle, ScopedInviteRedemptionError> {
    let issuer_account_id = invite_issuer_account_id(&ticket);
    let remote = ticket
        .issuer_endpoint_hint
        .as_ref()
        .ok_or(ScopedInviteRedemptionError::NoEndpointHint)?
        .endpoint_addr()?;
    tokio::time::timeout(
        SCOPED_SESSION_ESTABLISH_DEADLINE,
        redeem_over_dial(&app, &dialer, device, issuer_account_id, ticket, remote),
    )
    .await
    .map_err(|_elapsed| ScopedInviteRedemptionError::TimedOut)?
}

/// The dial, handshake and join-exchange sequence [`run_redemption_attempt`]
/// bounds by [`SCOPED_SESSION_ESTABLISH_DEADLINE`]. Split out only so the
/// outer function can bound exactly this span with one `timeout` while every
/// step here still returns early through `?` -- the same shape
/// `run_outbound_attempt`/[`dial_and_handshake`] already use. `device` is
/// owned (ADR 0055 plan slice S23c2a), not borrowed, since
/// [`establish_and_join_scoped_session`] below must move it into its own
/// spawned session task.
async fn redeem_over_dial(
    app: &Arc<HubApp>,
    dialer: &Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    issuer_account_id: AccountId,
    ticket: ScopedInviteTicket,
    remote: IrohEndpointAddr,
) -> Result<ScopedSyncHandle, ScopedInviteRedemptionError> {
    let link = dialer.dial(remote, ALPN_ROOM_SCOPED_SESSION).await?;
    let now_ms = current_time_ms().ok_or(ScopedInviteRedemptionError::ClockUnavailable)?;
    let session =
        scoped_session_initiate(app, Arc::clone(&link), ticket.room_id, &device, now_ms).await?;
    // Defensive, exactly like `dial_and_handshake`'s own identical check:
    // only ever trust a handshake that authenticated as the exact account
    // this ticket names as its issuer, never merely whoever answered at the
    // hinted address -- an out-of-band hint is, unlike `peer_active_endpoint_ids`'
    // own already-accepted authority, entirely unverified before this dial.
    if session.peer_account_id != issuer_account_id {
        return Err(ScopedInviteRedemptionError::IssuerMismatch);
    }
    establish_and_join_scoped_session(
        Arc::clone(app),
        link,
        session,
        device,
        Some(&ticket),
        now_ms,
    )
    .await
    .map_err(ScopedInviteRedemptionError::from)
}

/// Runs [`run_join_link_redemption_attempt`] and folds its result into the
/// same [`OutboundAttemptOutcome`] [`ordinary_attempt_outcome`]/
/// [`redemption_attempt_outcome`] produce -- see the latter's own doc for why
/// this wrapping is what lets every attempt kind share one `JoinSet`.
async fn join_link_redemption_attempt_outcome(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    join_link: ScopedJoinLink,
    display_name: Option<String>,
) -> OutboundAttemptOutcome {
    OutboundAttemptOutcome::JoinLinkRedemption(
        run_join_link_redemption_attempt(app, dialer, device, join_link, display_name).await,
    )
}

/// One caller-driven [`ScopedRoomSessionRuntime::redeem_join_link`] attempt
/// (ADR 0055 plan slice S25b2, owner decision 23) -- mirrors
/// [`run_redemption_attempt`] closely (dial the full address the link's own
/// hint carries, ADR 0055 plan slice S17b, then run a
/// dial/handshake/join-link sequence bounded by
/// [`SCOPED_SESSION_ESTABLISH_DEADLINE`], for the same reason that
/// function's own doc gives for bounding its join exchange too), with the
/// one structural difference
/// [`RuntimeCommand::RedeemJoinLink`]'s own doc already names: there is no
/// expected peer account to cross-check the dialed endpoint's handshake
/// against (unlike [`dial_and_handshake`]/[`redeem_over_dial`]'s identical
/// defensive checks) -- a join link is meaningful purely by the *device* it
/// names, so whichever account answers there is exactly who this attempt
/// asks to join.
async fn run_join_link_redemption_attempt(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    join_link: ScopedJoinLink,
    display_name: Option<String>,
) -> Result<JoinLinkRedemptionOutcome, ScopedJoinLinkRedemptionError> {
    let remote = join_link.issuer_endpoint_hint().endpoint_addr()?;
    tokio::time::timeout(
        SCOPED_SESSION_ESTABLISH_DEADLINE,
        redeem_join_link_over_dial(&app, &dialer, device, join_link, display_name, remote),
    )
    .await
    .map_err(|_elapsed| ScopedJoinLinkRedemptionError::TimedOut)?
}

/// The dial, handshake and join-link-exchange sequence
/// [`run_join_link_redemption_attempt`] bounds -- split out for the same
/// reason [`redeem_over_dial`] is its own function. `device` is owned,
/// since [`establish_and_redeem_join_link`] must move it into its own
/// spawned session task on success.
async fn redeem_join_link_over_dial(
    app: &Arc<HubApp>,
    dialer: &Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    join_link: ScopedJoinLink,
    display_name: Option<String>,
    remote: IrohEndpointAddr,
) -> Result<JoinLinkRedemptionOutcome, ScopedJoinLinkRedemptionError> {
    let link = dialer.dial(remote, ALPN_ROOM_SCOPED_SESSION).await?;
    let now_ms = current_time_ms().ok_or(ScopedJoinLinkRedemptionError::ClockUnavailable)?;
    let room_id = join_link.room_id();
    let session = scoped_session_initiate(app, Arc::clone(&link), room_id, &device, now_ms).await?;
    let peer_account_id = session.peer_account_id;
    let outcome = establish_and_redeem_join_link(
        Arc::clone(app),
        link,
        session,
        device,
        display_name,
        now_ms,
    )
    .await?;
    Ok(JoinLinkRedemptionOutcome {
        room_id,
        peer_account_id,
        handle: match outcome {
            ScopedJoinLinkRequesterOutcome::Joined(handle) => Some(handle),
            ScopedJoinLinkRequesterOutcome::Pending => None,
        },
    })
}

async fn run_inbound_accept(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    link: Arc<dyn ScopedLink>,
    session_slots: Arc<Mutex<RoomSessionSlots>>,
    inbound_limit_per_room: usize,
) -> Option<InboundEstablished> {
    let Some(now_ms) = current_time_ms() else {
        return None;
    };
    let session = match scoped_session_accept(&app, Arc::clone(&link), &device, now_ms).await {
        Ok(session) => session,
        Err(error) => {
            tracing::debug!(
                account = ?local_account_id,
                ?error,
                "scoped session runtime: an inbound handshake was refused"
            );
            return None;
        }
    };
    let room_id = session.room_id;
    let peer_account_id = session.peer_account_id;
    // ADR 0055 plan slices S27 and S27c, owner decision 24: an ordinary
    // `Member` is admitted only while its room holds fewer than
    // `inbound_limit_per_room` sessions on this device (see
    // `RoomSessionSlots` for exactly what that counts), and is refused
    // `BUSY` otherwise -- here, before `establish_and_join_scoped_session`
    // ever runs, so an `Invitee` join or a `Requester` join-link exchange
    // (handled below; neither is ever refused by this cap) never reaches
    // this check at all. The admission counts from this moment: its slot
    // travels back to the run loop with the session, which releases it once
    // the session is installed, and an accept that fails before that
    // releases it on its own.
    let slot = if session.visibility == ScopedSessionVisibility::Member {
        match InboundSlot::admit(&session_slots, room_id, inbound_limit_per_room) {
            Some(slot) => Some(slot),
            None => {
                if let Err(error) = sync::refuse_inbound_member_busy(&link).await {
                    tracing::debug!(
                        account = ?local_account_id,
                        room = ?room_id,
                        peer = ?peer_account_id,
                        ?error,
                        "scoped session runtime: refusing an over-cap member with BUSY failed"
                    );
                }
                return None;
            }
        }
    } else {
        None
    };
    // ADR 0055 plan slice S25b2, owner decision 23: a `Requester` peer runs
    // the join-link exchange instead of `establish_and_join_scoped_session`
    // -- that function's own dispatch only ever fires for `Invitee`, so a
    // `Requester` reaching it would fall straight through to the ordinary
    // sync loop with no join exchange at all, which a peer this device has
    // not yet decided to admit must never reach. See
    // `join::establish_and_answer_join_link`'s own doc.
    if session.visibility == ScopedSessionVisibility::Requester {
        return match establish_and_answer_join_link(app, link, session, device, now_ms).await {
            Ok(ScopedJoinLinkAnswer::Joined(handle)) => Some(InboundEstablished {
                room_id,
                peer_account_id,
                handle,
                slot,
            }),
            Ok(ScopedJoinLinkAnswer::Ended) => None,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    peer = ?peer_account_id,
                    ?error,
                    "scoped session runtime: answering a join-link request failed"
                );
                None
            }
        };
    }
    let handle =
        match establish_and_join_scoped_session(app, link, session, device, None, now_ms).await {
            Ok(handle) => handle,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    peer = ?peer_account_id,
                    ?error,
                    "scoped session runtime: establishing an accepted session failed"
                );
                return None;
            }
        };
    Some(InboundEstablished {
        room_id,
        peer_account_id,
        handle,
        slot,
    })
}

/// Spawns the dedicated task that continuously drives `listener.accept()`
/// and forwards each accepted link through a channel, exactly
/// `super::sync::spawn_frame_reader`'s own reasoning for why this must be a
/// separate task rather than a bare future re-created on every `select!`
/// pass: `select!` needs a fresh, freely-droppable future each iteration,
/// and a plain `listener.accept()` call recreated every loop would either
/// lose an in-progress accept on a losing `select!` branch or (once the
/// listener is exhausted) spin hot re-polling an always-ready `None`. The
/// task also races the same `cancel` token this runtime's own main loop
/// does, so a listener with no pending inbound link still stops promptly on
/// shutdown instead of lingering until its next accept happens to resolve.
fn spawn_accept_loop(
    listener: Arc<dyn ScopedListener>,
    cancel: CancellationToken,
) -> (mpsc::Receiver<Arc<dyn ScopedLink>>, JoinHandle<()>) {
    let (tx, rx) = mpsc::channel(INBOUND_LINK_CHANNEL_CAPACITY);
    let task = tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                accepted = listener.accept() => accepted,
            };
            let Ok(link) = accepted else {
                return;
            };
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                sent = tx.send(link) => {
                    if sent.is_err() {
                        return;
                    }
                }
            }
        }
    });
    (rx, task)
}

/// The wall clock in milliseconds since the Unix epoch, `None` when it is
/// unavailable or out of range: what this runtime, and the sweep it runs
/// (`super::sweep`), author at.
pub(super) fn current_time_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .filter(|now_ms| *now_ms != 0)
}
