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
//! - **On start**, it records the store's known Spaces and the account's
//!   directory once. Governance, membership, viewing, dial completion and
//!   session-end events mark the affected rooms dirty. Retry deadlines wake
//!   their rooms from an update-key timer queue. Event passes reconcile only
//!   dirty rooms; a separate one-second audit visits at most eight known rooms
//!   in round-robin order. Each room seeks a random AccountId and examines at
//!   most 128 members, wrapping once, before eligibility filters. Private
//!   reader candidates come directly from a cover cached by the committed
//!   governance revision, so a rare reader can enter beyond that sample.
//! - Under a bound (ADR 0055 plan slice S27, decision 24; see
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
//! - P-PRESENCE-SCALE section 5 (D5): the target holds for the Space the
//!   desktop shows; every other joined Space keeps
//!   [`super::viewing::OFF_SCREEN_OUTBOUND_TARGET`] (2) outbound sessions,
//!   the newest beyond it ending as its Space leaves the screen, so a device
//!   with many Spaces keeps few sessions while each stays live. A device
//!   whose desktop never said what it shows keeps the full target
//!   everywhere ([`super::viewing::ScopedViewing::outbound_target`]). The
//!   Space on screen also keeps two sessions with other viewers of the
//!   channel open there, dialed past the target when it must
//!   ([`super::viewing::ScopedViewing::cover_dials`]).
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
//!   B8: the delay doubles with each rotation, from a minute up to about half
//!   an hour, so a quiet device stops churning sessions, and starts over at a
//!   minute when this account's network routes change -- what a split
//!   healing, or this device moving, shows.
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
//!   (ADR 0055 plan slice S27, decision 24): a peer this handshake
//!   classifies an ordinary `Member`, in a room whose member places on this
//!   device are full -- 15 accounts ([`ScopedSessionFanout::inbound_limit_per_room`]),
//!   twice that many devices (SW-18) -- is refused a typed `BUSY` close
//!   instead, unless its device already holds a place or takes an extra
//!   device's place -- see
//!   [`run_inbound_accept`]/[`sync::refuse_inbound_member_busy`], and
//!   [`RoomSessionSlots`] for exactly what that count holds. Since ADR 0055
//!   plan slice S27c an `Invitee` join or a join-link `Requester` exchange
//!   is never refused by this authenticated room cap. Before authentication,
//!   pending accepts are bounded to two per transport endpoint and 32 per
//!   node. Unknown endpoints share eight places and must open their first
//!   stream within five seconds; known members keep the usual deadline.
//! - A completed sync task publishes its room and unique task id. Its next
//!   dirty pass removes the matching handle, logs the end and starts its retry
//!   clock. Completion hints arriving before installation remain bounded
//!   tombstones; an old hint never closes a replacement task. Selected-room
//!   audits also check `is_finished`, recovering a missed completion hint.
//! - A session whose peer this device's own state says a kick, ban or leave
//!   removed from the Space is stopped on the same pass, with no retry
//!   (ADR 0055 plan slice S31b; see [`stop_removed_member_sessions`]), so a
//!   denied member stops receiving as that room is reconciled after the denial.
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
//! ## Reconnect discipline (SYNC-ROBUST, research recommendation 3)
//!
//! > Live delivery is best-effort; completeness is guaranteed by
//! > receiver-paced, resumable pull over per-chain positions; no amount of
//! > load ever closes a session.
//!
//! A session ends only for a protocol or authorization violation, a peer
//! proven dead (`super::writer`'s "Dead peers"), or this device's own
//! decision -- a rotation, a double dial, a removal, a block. What follows
//! keeps the ends that remain from turning into dial storms, which throw
//! away progress and re-run handshakes exactly when there is no capacity to
//! spare.
//!
//! - **Dial only to refill or to serve.** A pass dials only toward its
//!   outbound target -- the active view -- the private-channel cover, a
//!   sibling, an introduction or a Space being fetched;
//!   [`ScopedRoomSessionRuntime::ensure_session_with`] serves one specific
//!   fetch. Candidates the presence book shows online go first, then the most
//!   recently seen, then the rest in random order.
//! - **A node-wide dial budget** ([`DialBudget`]): at most
//!   [`MAX_CONCURRENT_DIALS`] attempts dialing at once -- one that gets no
//!   answer within [`DIAL_HOLD`] is most likely dialing an offline device and
//!   stops holding a slot, though it still runs to its own deadline; the
//!   token bucket still bounds how many dials start -- and a token bucket
//!   that refills one dial per [`DIAL_TOKEN_INTERVAL`] up to a burst of the
//!   outbound target of every room the device dials in. A pass's dials past it
//!   wait for a later pass, and a rotation waits for a token before it closes
//!   anything. Dials asked for once -- a redemption, a targeted fetch, an
//!   introduction -- skip the bucket, though they hold dials too.
//! - **Per-pair backoff with full jitter** ([`schedule_retry`]): the n-th
//!   retry of a pair waits a uniformly random delay up to
//!   min([`REDIAL_BACKOFF_CAP`], [`REDIAL_BACKOFF_BASE`] x 2^n), for a dial
//!   that failed -- no endpoint, a dial or handshake error, the deadline --
//!   as for a session that ended. A session that ran [`HEALTHY_SESSION`]
//!   starts its pair's count afresh; one that ended sooner goes on with it,
//!   so a pair that keeps ending right after it connects backs off as a
//!   failing dial does. How the session ended sets a floor ([`SessionEnd`]):
//!   the peer's clean close [`PEER_DONE_RETRY`], so a rotation is not undone
//!   at once; a `BUSY` refusal its own `retry_after_ms`, and a run of long
//!   ones ([`LONG_BUSY`]) 5 s doubled per refusal up to [`LONG_BUSY_CAP`]
//!   ([`long_busy_floor`]); `UNAUTHORIZED`
//!   [`UNAUTHORIZED_RETRY`]; a protocol violation [`PROTOCOL_RETRY`]; a
//!   transport failure none; and a dial that every endpoint of the peer
//!   refused in the handshake with a confirmed refusal (P-FORWARD-COMPAT
//!   D7, `PeerLacksProtocol` with a `retry_after`) the shortest block left,
//!   so it is never redialed on the backoff meanwhile; an unconfirmed
//!   refusal backs off as any failed dial. A peer's `BUSY`
//!   close arrives after the S11a handshake succeeded, so the session was
//!   installed, and its task ends almost at once with
//!   [`super::ScopedSyncError::ClosedByPeer`] (see
//!   [`super::sync`]'s own "Inbound admission control"), which
//!   [`reap_finished_sessions`] reads. Every end but a transport failure
//!   also takes the pair out of the recently-sessioned members
//!   [`reconcile_targets`] prefers.
//! - **Parked pairs.** A pair that failed [`MAX_REDIAL_FAILURES`] times in a
//!   row waits for a wake instead of a deadline: a view of its room, a push,
//!   a route or authority change, or -- since a healed path need not change
//!   any address -- a post authored here in its room, at most once per room
//!   every 30 s (C3-05).
//! - **One session per pair.** Both members of a pair run this exact
//!   reconciliation independently, so both may dial each other at roughly
//!   the same moment, which leaves two links, one each way.
//!   [`install_session`] keeps the one the lower id dialed ([`dials_first`]),
//!   on both ends alike -- see its own doc for why a rule based on local
//!   role alone can never agree with itself across both sides. After a drop,
//!   only that side redials at once: the other waits at least
//!   [`REDIAL_YIELD`], so the two do not dial each other again.
//!
//! Each attempt's dial and S11a handshake -- and, for an invite or join-link
//! redemption, the join exchange that follows -- is bounded by its own
//! [`SCOPED_SESSION_ESTABLISH_DEADLINE`], so one slow or unreachable peer
//! never holds up a room's other dials. Within it, each endpoint of a peer
//! with several devices but the last is bounded by [`ENDPOINT_DIAL_CAP`], so
//! one device that never answers cannot use up the deadline its peer's others
//! need.
//!
//! ## Invite redemption
//!
//! [`ScopedRoomSessionRuntime::redeem_invite`] (ADR 0055 plan slice S15) is
//! the one caller-driven entry point into this otherwise fully
//! self-scheduled loop. A person who has just accepted an out-of-band
//! [`super::ScopedInviteTicket`] (G15) has, by construction, no local Space
//! state yet -- [`reconcile_targets`] only ever proposes a pairing this
//! store already holds as a current member of an already-known room, so it
//! can never be the thing that discovers an invite's issuer. `redeem_invite`
//! sends a [`RuntimeCommand`] into this exact loop over a small channel and
//! awaits a `oneshot` reply, so the attempt it starts is spawned onto this
//! loop's own `outbound_attempts` [`tokio::task::JoinSet`] -- identical in
//! kind to an ordinary reconcile-driven attempt, sharing the same
//! `in_flight` bookkeeping and, on success, the exact same [`install_session`]
//! call (`outbound = true`; see that function's own doc for why a
//! redemption's session needs no special-casing there). A redemption's own
//! `(RoomId, SessionPeer)` key is read entirely off the ticket itself -- the
//! room id it names, and the account that signed its `TARGET_INVITE_CREATED`
//! -- never a store lookup, since this side has no local record of either
//! yet.
//!
//! [`run_redemption_attempt`] otherwise mirrors [`run_outbound_attempt_toward`]
//! closely: it dials the full address the ticket's own
//! [`super::ScopedEndpointHint`] carries -- the issuer's endpoint id plus
//! its direct addresses and relay URLs (ADR 0055 plan slice S17b), so the
//! dial needs no discovery at all -- never
//! [`super::ScopedRoomUseCases::peer_active_endpoint_ids`], which needs an
//! authority this side does not have yet (that is exactly the gap a
//! redemption exists to close). Once authenticated, the join gets a final
//! frame allowance for the issuer to seal and acknowledge the join. It calls
//! [`super::establish_and_join_scoped_session`] with the ticket
//! attached, rather than [`spawn_scoped_sync`] directly, since this side is
//! not yet a member and must run the S11b2 join exchange first -- the same
//! function, and the same branch, [`run_inbound_accept`]'s own issuer-side
//! call into it already takes for a peer classified as an invitee. A
//! join-link redemption ([`run_join_link_redemption_attempt`]) dials its
//! link's own hint the same way.
//!
//! The one deliberate asymmetry with every other failure mode in this file:
//! a failed redemption is never scheduled for a retry ([`schedule_retry`]).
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
//! here, it reuses [`run_outbound_attempt_toward`] completely unchanged: that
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
//! SW-4b: a member's file lives only on the device that uploaded it, so a
//! fetch may need one device of an account while its session with the
//! account runs with another. [`ScopedRoomSessionClient::ensure_session_with_device`]
//! dials that one device ([`DialToward::Device`]) the same way, its waiters
//! answered with whether that device's session is live; one device is never
//! dialed twice in parallel, and a failed device dial starts no retry clock
//! for the account. For the local account's own file it dials a sibling the
//! same way: a device keeps one sibling session per Space, which may run
//! with a sibling that never held the file.
//!
//! ## Introductions (ADR 0055 plan slice S34f)
//!
//! A use case that gives accounts a private channel they could not read
//! queues them in [`ScopedIntroductions`], and the next reconcile pass dials
//! the ones this device holds no session with, so they hear of the channel
//! from a reader at once; see that type's own doc.
//!
//! ## Own devices and the Space directory (ADR 0055 plan slices S37c and S37d)
//!
//! The local account's other active devices are session peers too (owner
//! decision 63), each keyed by its own device ([`SessionPeer::Sibling`]),
//! outside the outbound target but under the room's session cap. Every
//! Space the local account is a member of, or that needs sync, keeps one
//! outbound session with a sibling: the next one along the account's
//! devices ordered by id that has no session and no retry to wait out
//! ([`sibling_ring`], [`sibling_dial`]). Every sibling's inbound session is
//! accepted beside it, so with any number of devices each dials one and
//! they form a ring, which stays connected, and nothing churns. Both ends
//! of a double dial between two siblings keep the link the smaller device
//! id dialed.
//!
//! A Space that needs sync (`super::space_directory`'s "Needs sync") --
//! one this device holds no state of, or whose live incarnation in the
//! directory it has not admitted -- is fetched from a sibling first. A
//! session with a sibling that brought nothing the Space needs within
//! [`SIBLING_SYNC_GRACE`] ends, and the next sibling along is tried; once
//! none is left to try and no session of the Space is live, the members
//! the directory's record hints at are dialed at the endpoints the hints
//! name. The sync loop pulls the whole Space from any of them, as it would
//! any member's. How that goes is reported per Space on every pass
//! (`registry::ScopedRoomRuntime::set_bootstrap_states`), for the Space
//! list's placeholders.
//!
//! A Space whose current incarnation the directory lists as left -- a leave
//! or removal another device of the account recorded -- is hidden unless it
//! needs sync: its sessions end, dials to it land in nothing, its sweep
//! watcher stops, and it is dialed for no more, a fetch's targeted dial
//! included; this device leaves its voice channel there. Decision
//! (2026-10-25): it must look like a Space this device never held, so any
//! other account dialing for it, member or not, runs the governance
//! catch-up a Space this device holds nothing of gets, blind to what it
//! holds (`super::session::ScopedSessionVisibility::Hidden`); only a device
//! of the account itself is refused `UNAUTHORIZED`. The directory is kept, and
//! read again, as the runtime starts and whenever the local account's own
//! membership or its account view changes
//! (`ScopedRoomUseCases::reconcile_space_directory`); a change of the local
//! account's authority -- a sibling paired or revoked -- is announced to the
//! sweep watchers, which then check the account's devices (plan slice
//! S37e), and ends every session with a device it shows revoked, as a
//! member's changed authority does for that member's sessions.
//!
//! ## Blocks (plan slice S40)
//!
//! No device of an account the local account blocked (`super::blocks`) gets
//! a session here: no pass, rotation, introduction or targeted dial names
//! it; its inbound handshake is refused as a stranger's to the Space is
//! (`super::session::scoped_session_accept`), whatever it came for, so a
//! join exchange with a blocked joiner never starts; an invite whose issuer is
//! blocked is refused before anything is dialed, and a join link whose
//! device answers for a blocked account right after the handshake. A block
//! landing -- the local account's `AccountProjection` invalidation -- ends
//! every live session with the account's devices at once
//! ([`stop_blocked_member_sessions`]), with no retry; every pass checks
//! again, so a session a dial in flight installs meanwhile ends on the next.
//! After an unblock the account is an ordinary candidate from the next pass
//! on. Every check reads the cached set, never the store. Nothing about a
//! Space's sync changes: the other members relay the blocked account's
//! operations and carry everyone else's to it.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    ALPN_ROOM_SCOPED_SESSION,
    ids::{AccountId, DeviceId, IrohEndpointId, RoomId, RoomOperationId},
    room_scoped_session::{RoomScopedCloseCode, RoomScopedMemberInviteCard},
    space_blob_get::SpaceBlobChunkRanges,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    EndpointHintError, IrohEndpointAddr, ScopedDialer, ScopedLink, ScopedLinkError, ScopedListener,
    endpoint_addr_from_device_route,
};
mod priority_runtime;
#[path = "session_runtime/retirement.rs"]
mod retirement;
use retirement::{RuntimeSession, SessionRetirements};
mod reconcile_book;
use priority_runtime::PriorityRuntime;
#[cfg(any(test, feature = "scale-lab"))]
pub(crate) use priority_runtime::SessionBudgetSnapshot;
use reconcile_book::{RetryBook, RetryStore, RoomWork, ServingSessions};
const CANDIDATE_EXAMINED_BUDGET: usize = 128;

use hub_core::room_scoped_session::{
    RoomScopedFrame, RoomScopedJoinLinkDisplayName, RoomScopedJoinLinkNote, typed_join_link_text,
};
use hub_room::GovernanceState;
use hub_store::{LocalIdentity, RoomAccountAuthorityStamp};
use hub_viewbase::SpaceDirectoryReduction;
use tokio::{
    sync::{
        Notify,
        broadcast::error::{RecvError, TryRecvError},
        mpsc, oneshot,
    },
    task::{JoinHandle, JoinSet},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{HubApp, ScopedJoinLink, StateInvalidationScope};

use super::{
    EstablishedScopedSession, ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError,
    ScopedInviteTicket, ScopedJoinError, ScopedRoomError, ScopedSessionError,
    ScopedSessionVisibility, ScopedSyncHandle, ScopedSyncingState, blocks,
    derived::ScopedDecryptWorkers,
    establish_and_join_scoped_session, governance,
    join::{
        ScopedJoinLinkAnswer, ScopedJoinLinkRequesterOutcome, ScopedLinkAsk,
        establish_and_answer_join_link, establish_and_redeem_join_link, serve_removal_notice,
    },
    join_guard::{JoinWorkError, solve_join_work},
    session::{AuthorityAllowance, scoped_session_initiate_within},
    space_directory::{self, DirectoryRecordKey},
    spawn_scoped_sync,
    sweep::ScopedSweeps,
    sync,
    voice_presence::presence_now_ms,
};

mod inbound_admission;
mod join_retry;

use inbound_admission::{
    InboundAcceptPool, InboundStanding, KnownInboundEndpoints, PendingInboundAccept,
};

impl HubApp {
    /// DM calls share the same verified peer-authority wakeups as room sessions.
    pub(crate) fn subscribe_peer_authority_changes(
        &self,
    ) -> tokio::sync::broadcast::Receiver<AccountId> {
        self.scoped_room_runtime.authority_changes().subscribe()
    }

    /// R-NET-1: the endpoints this app's account router gives a handshake
    /// budget of their own, a shared handle each owner replaces its group
    /// of: the account network the account's devices and contacts, the
    /// session runtime the Space members.
    pub(crate) fn known_peer_endpoints(&self) -> hub_net::KnownPeerEndpoints {
        self.scoped_room_runtime.known_peers().clone()
    }

    /// A friend's standing changed without a new card (its device removal's lane cutoffs
    /// arrived): room sessions with it re-evaluate its authority and re-dial.
    pub(crate) fn notify_scoped_peer_standing_changed(&self, peer_account: AccountId) {
        self.scoped_room_runtime
            .authority_changes()
            .publish(peer_account);
    }

    /// Pure contact imports may not publish an account projection. Wake room
    /// admission only when their successful commit changed peer authority.
    pub(crate) fn notify_scoped_peer_authority_changed(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        before: Option<RoomAccountAuthorityStamp>,
    ) {
        if let Some(before) = before
            && let Ok(after) = self
                .store()
                .peer_account_authority_stamp(local_account, peer_account)
            && before != after
        {
            self.scoped_room_runtime
                .authority_changes()
                .publish(peer_account);
        }
    }
}

/// Bound on the inbound-link forwarding channel between [`spawn_accept_loop`]
/// and the main reconciliation loop. One slot is enough: the main loop only
/// ever does cheap work (spawn a task, loop back) before reading the next
/// one, exactly `super::sync::spawn_frame_reader`'s own one-slot precedent.
const INBOUND_LINK_CHANNEL_CAPACITY: usize = 1;
/// Node-wide bound before the peer's room or account has been authenticated.
pub(super) const MAX_INBOUND_ACCEPTS: usize = 32;
pub(super) const MAX_INBOUND_ACCEPTS_PER_ENDPOINT: usize = 2;
/// NW-5: what endpoints known only as members of the account's Spaces may hold together.
/// Joining a public Space is free, so members never hold every place: the account's own
/// devices and link joiners always find one.
pub(super) const MAX_MEMBER_INBOUND_ACCEPTS: usize = MAX_INBOUND_ACCEPTS / 2;
/// NW-5: what one member endpoint may hold of them.
pub(super) const MAX_MEMBER_INBOUND_ACCEPTS_PER_ENDPOINT: usize = 1;
pub(super) const MAX_UNKNOWN_INBOUND_ACCEPTS: usize = 8;
/// Of those, what one source address may hold (R03): eight fresh endpoint
/// keys from one host would otherwise keep every newcomer out.
pub(super) const MAX_UNKNOWN_INBOUND_ACCEPTS_PER_SOURCE: usize = 2;
/// Of those, what relayed links may hold together (R-NET-2): they carry no
/// address of their own, so one relayed host minting fresh keys would
/// otherwise fill the pool; half of it stays for direct newcomers.
pub(super) const MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS: usize = MAX_UNKNOWN_INBOUND_ACCEPTS / 2;
pub(super) const UNKNOWN_INBOUND_FIRST_STREAM_DEADLINE: Duration = Duration::from_secs(5);
/// A BUSY this short is a ready-soon answer: no redial yield applies to it.
const SHORT_BUSY: Duration =
    Duration::from_millis(super::join::JOIN_NOT_READY_RETRY_AFTER_MS as u64);
/// Bound on the [`RuntimeCommand`] channel [`ScopedRoomSessionRuntime::redeem_invite`]
/// sends into. Generous relative to `INBOUND_LINK_CHANNEL_CAPACITY`'s own
/// single slot: unlike an inbound link (a continuous stream this process
/// does not control the pace of), a redemption is a rare, person-initiated
/// action, so a handful may reasonably queue up (for example, one per
/// pending invite in a UI that lets someone accept several before this
/// runtime's loop gets back around to the first) without ever needing the
/// caller to block on a full channel in practice.
const COMMAND_CHANNEL_CAPACITY: usize = 8;
/// Base deadline for one outbound dial, handshake and possible join (ADR 0055
/// plan slice S27c; see the module doc's "Reconnect discipline"). Scoped
/// dials used to share the legacy recovery flow's 125 s
/// total deadline, so one dead peer could stall a room's dialing for two
/// minutes; a live peer finishes all of this in well under a second. Sized
/// to the handshake's own Hello lifetime (`session.rs`'s
/// `SCOPED_SESSION_HELLO_TTL_MS`, also 20 s).
const SCOPED_SESSION_ESTABLISH_DEADLINE: Duration = Duration::from_secs(20);
/// How long a person pressing "Add friend" on a member's profile waits for
/// a session with that member ([`ScopedRoomSessionClient::request_member_invite`])
/// before hearing the member is unreachable. A live peer answers a dial in
/// well under a second; the dial itself, or a background attempt it joined,
/// keeps running to [`SCOPED_SESSION_ESTABLISH_DEADLINE`], so a press after
/// the member came back finds the session.
pub(crate) const MEMBER_INVITE_DIAL_DEADLINE: Duration = Duration::from_secs(3);
/// How long that same person waits, once the session is live, for the
/// member's device to answer the ask for its friend invite: it answers from
/// its own state alone, so a live peer takes well under a second. With
/// [`MEMBER_INVITE_DIAL_DEADLINE`], the press is answered within 8 s.
pub(crate) const MEMBER_INVITE_ASK_DEADLINE: Duration = Duration::from_secs(5);
/// 6e E2: the most sessions one join-link redemption opens: the first, and
/// one more for each `WorkRequired` answer, whose work it solves between.
const JOIN_LINK_WORK_TRIES: usize = 3;
/// ADR 0055 plan slice S37d: how long a session with a sibling may run in a
/// Space that still needs sync before it counts as no progress and ends
/// ([`stop_unproductive_sibling_sessions`]), its pair's backoff going on.
/// Two anti-entropy rounds: a sibling holding what the Space needs shows it in
/// its opening round, and the topic pull that follows brings it (ADR 0055
/// plan slice S46g).
const SIBLING_SYNC_GRACE: Duration = Duration::from_secs(60);
/// ADR 0055 plan slice S37f: after how many failed dials, since one last
/// connected, a Space that needs sync shows no peer reachable
/// ([`report_bootstraps`]) until a session with it goes live again.
const BOOTSTRAP_UNREACHABLE_FAILURES: u32 = 3;
/// ADR 0055 plan slice S37f: the least a pair waits to dial again after its
/// session was closed `UNAUTHORIZED` -- a removed account's device served
/// its removal notice, or refused one -- so it does not redial a member
/// every few seconds.
const UNAUTHORIZED_RETRY: Duration = Duration::from_secs(600);
/// Review G3-04: a BUSY at least this long is a refusal for now -- a governance catch-up
/// that made no progress, from a device that may not hold the Space at all.
const LONG_BUSY: Duration =
    Duration::from_millis(super::join::JOIN_WORK_BUSY_RETRY_AFTER_MS as u64);
/// The most a run of [`LONG_BUSY`] ends holds a pair off ([`long_busy_floor`]).
const LONG_BUSY_CAP: Duration = Duration::from_secs(120);
/// How many short BUSY ends in a row redial at their hint; the rest back off as any failure
/// does, so a peer whose catch-up keeps failing locally is not redialed twice a second.
const SHORT_BUSY_AT_HINT: u32 = 3;
/// A catch-up BUSY's redial waits its hint plus up to this fraction of it more.
const CATCH_UP_BUSY_JITTER_DIVISOR: u32 = 10;
/// The floor of a run's first [`LONG_BUSY`] end, doubled for each further one.
const LONG_BUSY_FLOOR_BASE: Duration = Duration::from_secs(5);
/// 0.0.1 test #63: how many accepted friends one pass dials for a Space that needs sync and
/// whose directory records hint at nobody ([`bootstrap_hint_dials`]).
const MAX_FRIEND_BOOTSTRAP_DIALS: usize = 3;
/// SYNC-ROBUST: the most outbound attempts this device runs at once,
/// caller-driven ones included (see the module doc's "Reconnect
/// discipline"): enough that one unreachable peer never stalls the rest,
/// few enough that concurrent handshakes cannot starve each other.
const MAX_CONCURRENT_DIALS: usize = 3;
/// SYNC-ROBUST: how long an attempt holds one of the
/// [`MAX_CONCURRENT_DIALS`]. A dial with no answer after this long is most
/// likely to an offline device and stops holding a slot; it still runs to
/// its own [`SCOPED_SESSION_ESTABLISH_DEADLINE`], and the token bucket
/// ([`DIAL_TOKEN_INTERVAL`]) still bounds how many dials start.
const DIAL_HOLD: Duration = Duration::from_secs(1);
/// How long one endpoint of a peer with several devices may hold up an
/// outbound attempt's dial and S11a handshake before the attempt tries the
/// peer's next. It has its own wait, longer than [`DIAL_HOLD`], so one
/// device that never answers cannot use up the
/// [`SCOPED_SESSION_ESTABLISH_DEADLINE`] the others need -- about four fit in
/// it -- while the last endpoint keeps whatever the deadline leaves.
const ENDPOINT_DIAL_CAP: Duration = Duration::from_secs(5);
/// SYNC-ROBUST: the dial budget's refill, one dial token per this long.
const DIAL_TOKEN_INTERVAL: Duration = Duration::from_secs(1);
/// SYNC-ROBUST: the full-jitter ceiling of a pair's first retry; each
/// further retry doubles it.
const REDIAL_BACKOFF_BASE: Duration = Duration::from_secs(1);
/// SYNC-ROBUST: the most a retry's full-jitter ceiling grows to.
const REDIAL_BACKOFF_CAP: Duration = Duration::from_secs(60);
/// SYNC-ROBUST: how long a session runs before its end starts its pair's
/// backoff afresh.
const HEALTHY_SESSION: Duration = Duration::from_secs(30);
/// How long a session a join exchange just ran over wins a double dial ([`install_session`]):
/// the joiner's first sync round crosses it well within this.
const JOIN_SESSION_GRACE: Duration = HEALTHY_SESSION;
/// SYNC-ROBUST: the least the side whose dial does not win a pair waits to
/// redial it after their session dropped. The winning side redials within
/// [`REDIAL_BACKOFF_BASE`] and a reconcile tick of the drop, so its dial
/// arrives first.
const REDIAL_YIELD: Duration = Duration::from_secs(5);
/// SYNC-ROBUST: the least a pair waits to redial after the peer closed their
/// session cleanly -- it rotated this side away, stopped, or removed or
/// blocked it -- one anti-entropy interval, so a rotation is not undone at
/// once.
const PEER_DONE_RETRY: Duration = Duration::from_secs(30);
/// A peer that closed `DORMANT` asked not to be dialed again without a wake. A dormant Space
/// still gets its coarse catch-up; six hours matches that cadence.
const DORMANT_RETRY: Duration = Duration::from_secs(6 * 60 * 60);
/// SYNC-ROBUST: the least a pair waits to redial after a protocol violation,
/// found by either side: the backoff's cap.
const PROTOCOL_RETRY: Duration = REDIAL_BACKOFF_CAP;

/// Bounds on how many members of a Space this device keeps sessions with,
/// per room (ADR 0055 plan slice S27, decision 24 -- read
/// `docs/adr/0055-public-mvp-protocol.md`, item 24 under "Decisions").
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
/// PlumTree runs over since milestone M11 (decision 36, see
/// [`super::gossip`]), with this dialing choosing the active view in
/// HyParView's place; see the ADR's own text for decision 24.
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

/// ADR 0055 plan slice M11f (decision 35 as the M11 design amends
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

/// B8: how many times the rotation period doubles while nothing signals a
/// change: 60 s up to 32 min.
const SESSION_ROTATION_DOUBLINGS: u32 = 5;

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

/// ROOM-D01 holders: the most bundle hashes whose holder rounds one device
/// remembers.
const MAX_BUNDLE_DIAL_ROUNDS: usize = 256;

/// The accounts one committed operation gave a private channel in `room_id`
/// they could not read.
struct Introduction {
    room_id: RoomId,
    accounts: Vec<AccountId>,
}

/// ADR 0055 plan slice S34f (decisions 32 and 35): the introductions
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
    /// Test-only: every (room, account) a runtime introduced itself to --
    /// dialed, or found already dialing -- in order: what an introduction
    /// test counts instead of all dials, which rotation, cover and retries
    /// also make.
    #[cfg(test)]
    introduced: Mutex<Vec<(RoomId, AccountId)>>,
    /// ROOM-D01 holders: per bundle hash, how many holder introductions this
    /// device asked for its own part (`super::key_bundle_holders`). Bounded:
    /// past [`MAX_BUNDLE_DIAL_ROUNDS`] hashes it starts over, which only
    /// repeats a holder round.
    bundle_rounds: Mutex<BTreeMap<[u8; 32], u8>>,
    /// Test-only: every (room, account) asked for through [`Self::request`],
    /// whether or not a runtime ran to take it.
    #[cfg(test)]
    requested: Mutex<Vec<(RoomId, AccountId)>>,
}

impl ScopedIntroductions {
    /// Queues `accounts`, whom one operation `local_account_id` committed in
    /// `room_id` gave a private channel they could not read -- or whom a
    /// mention notice found no session with (P-PRESENCE-SCALE D4,
    /// `super::mention_notice`) -- for that account's runtime to dial, and
    /// wakes it. A no-op for no accounts, or when the account runs no
    /// runtime.
    pub(super) fn request(
        &self,
        local_account_id: AccountId,
        room_id: RoomId,
        accounts: Vec<AccountId>,
    ) {
        if accounts.is_empty() {
            return;
        }
        #[cfg(test)]
        self.requested
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(accounts.iter().map(|account| (room_id, *account)));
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

    /// Test-only: notes every account of `taken` that `local_account_id`'s
    /// runtime introduces itself to: one it holds no session with
    /// (`sessions`), whether its pass dials it or found it dialing already.
    #[cfg(test)]
    fn note_introduced(
        &self,
        taken: &[Introduction],
        local_account_id: AccountId,
        sessions: &BTreeSet<SessionKey>,
    ) {
        let mut introduced = self
            .introduced
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for Introduction { room_id, accounts } in taken {
            for account in accounts {
                let key = (*room_id, SessionPeer::Member(*account));
                if *account != local_account_id && !sessions.contains(&key) {
                    introduced.push((*room_id, *account));
                }
            }
        }
    }

    /// The holder round for `hash` this device is on, then one more.
    pub(super) fn next_bundle_round(&self, hash: [u8; 32]) -> u8 {
        let mut rounds = self
            .bundle_rounds
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if rounds.len() >= MAX_BUNDLE_DIAL_ROUNDS && !rounds.contains_key(&hash) {
            rounds.clear();
        }
        let round = rounds.entry(hash).or_default();
        let current = *round;
        // The holder rotation wraps, so a long series of failed picks keeps
        // cycling instead of sticking at one round.
        *round = round.wrapping_add(1);
        current
    }

    /// Test-only: how many times `account` in `room_id` was asked for
    /// through [`Self::request`].
    #[cfg(test)]
    pub(super) fn requested_count(&self, room_id: RoomId, account: AccountId) -> usize {
        self.requested
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|requested| **requested == (room_id, account))
            .count()
    }

    /// Test-only: how many times a runtime introduced itself to `account`
    /// in `room_id` ([`Self::note_introduced`]).
    #[cfg(test)]
    pub(super) fn introductions_to(&self, room_id: RoomId, account: AccountId) -> usize {
        self.introduced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|introduced| **introduced == (room_id, account))
            .count()
    }
}

/// The private channels of one room this device reads, each by its other
/// current readers (ADR 0055 plan slice M11f, decisions 35 and 37):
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
    /// reads, by `space`, the room's governance. The owner and Admins are
    /// read only when there is such a channel.
    fn load(
        app: &HubApp,
        room_id: RoomId,
        local_account_id: AccountId,
        space: &GovernanceState,
    ) -> Result<Self, ScopedRoomError> {
        let mut channels = Vec::new();
        for channel_id in super::projection::known_channel_ids(app, room_id)? {
            if !space.is_private(channel_id)
                || space.channel_access(local_account_id, channel_id).is_none()
            {
                continue;
            }
            let mut readers = space.channel_readers(channel_id);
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
    #[error("The Space directory is full ({limit} Spaces). Leave a Space to join another.")]
    SpaceLimitReached { limit: usize },
    #[error("local action admission changed; retry")]
    ActionAdmissionUnavailable,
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
    /// Plan slice S40: the local account blocked the account that signed
    /// this ticket's invite, so nothing was dialed (`super::blocks`).
    #[error("the invite's issuer is blocked")]
    IssuerBlocked,
    /// The S11b2 join exchange itself did not complete: see [`super::join`]'s
    /// own "Failure handling" for the exact reasons (an unknown, cancelled,
    /// already-accepted or expired invite reference; a structural protocol
    /// violation; or the issuer's own typed close).
    #[error("the issuer refused the join: {0}")]
    JoinRefused(#[from] ScopedJoinError),
    /// The dial, handshake and join exceeded the deadline including allowances.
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
/// slice S25b2, decision 23).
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
    /// the same link again later (decision 23: nothing is pushed to
    /// a non-member).
    RequestPending(RoomId),
    /// 0.0.1 test #165: no member answered the link, so the join is queued
    /// on this device and asked again in the background until a member comes
    /// online. Nothing was installed here and nothing reached the Space.
    Queued(RoomId),
}

/// Why [`ScopedRoomSessionRuntime::redeem_join_link`] could not resolve a
/// [`ScopedJoinLink`] to either outcome above (ADR 0055 plan slice S25b2).
/// Mirrors [`ScopedInviteRedemptionError`]'s own shape and its "own doc" note
/// on why each variant names a distinct reason rather than wrapping an inner
/// error verbatim. Connection startup failures have a bounded retry below.
#[derive(Debug, thiserror::Error)]
pub enum ScopedJoinLinkRedemptionError {
    #[error("The Space directory is full ({limit} Spaces). Leave a Space to join another.")]
    SpaceLimitReached { limit: usize },
    #[error("local action admission changed; retry")]
    ActionAdmissionUnavailable,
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
    /// Plan slice S40: the link device answered for an account the local
    /// account blocked; the link was closed right after the handshake
    /// (`super::blocks`).
    #[error("the join link's issuer is blocked")]
    IssuerBlocked,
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
    /// 6e E2: the work the link device asked could not be made, or it asked
    /// more than any join pays.
    #[error(transparent)]
    JoinWork(#[from] JoinWorkError),
    /// The local system clock is unavailable or out of range (see
    /// [`current_time_ms`]'s own doc).
    #[error("the local system clock is unavailable")]
    ClockUnavailable,
    /// The runtime's own loop was not available to run this redemption --
    /// see [`ScopedInviteRedemptionError::RuntimeShuttingDown`]'s own doc.
    #[error("the scoped room session runtime is shutting down")]
    RuntimeShuttingDown,
}

/// Why a join link redemption is worth queueing rather than failing (#165):
/// the link's device was never reached. A typed refusal, a full Space, a
/// blocked issuer, a broken link or a clock failure stays an error.
fn join_link_unreachable(error: &ScopedJoinLinkRedemptionError) -> bool {
    match error {
        ScopedJoinLinkRedemptionError::DialFailed(error) => join_retry::unreachable(error),
        ScopedJoinLinkRedemptionError::TimedOut => true,
        _ => false,
    }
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
// Commands move admitted protocol values through the existing queue without per-value boxing.
#[cfg(test)]
#[derive(Clone)]
struct OutboundInstallPause {
    created: Arc<Notify>,
    release: Arc<Notify>,
}

struct LinkRedemption {
    join_link: ScopedJoinLink,
    display_name: Option<RoomScopedJoinLinkDisplayName>,
    note: Option<RoomScopedJoinLinkNote>,
    /// #35: when this device first asked, when it asks again.
    pending_since_ms: Option<u64>,
    transfer: AuthorityAllowance,
}

#[allow(clippy::large_enum_variant)]
enum RuntimeCommand {
    AcquireServiceDemand {
        key: SessionKey,
        reply: oneshot::Sender<Option<ScopedSessionServiceDemand>>,
    },
    #[cfg(any(test, feature = "scale-lab"))]
    BudgetSnapshot {
        probe: Option<RoomId>,
        reply: oneshot::Sender<SessionBudgetSnapshot>,
    },
    #[cfg(any(test, feature = "scale-lab"))]
    MirrorPriority {
        room: RoomId,
        mirrored: bool,
        reply: oneshot::Sender<()>,
    },
    #[cfg(test)]
    PauseOutboundInstall { pause: OutboundInstallPause },
    #[cfg(test)]
    OpeningDiagnostics {
        room: RoomId,
        reply: oneshot::Sender<Vec<String>>,
    },
    #[cfg(test)]
    InstalledSessionCount {
        room: RoomId,
        reply: oneshot::Sender<usize>,
    },
    #[cfg(any(test, feature = "scale-lab"))]
    ReconcileWork {
        reset: bool,
        reply: oneshot::Sender<(u64, u64)>,
    },
    RedeemInvite {
        ticket: ScopedInviteTicket,
        transfer: AuthorityAllowance,
        reservation: crate::action_limits::ActionReservation,
        cancel: CancellationToken,
        reply: oneshot::Sender<Result<RoomId, ScopedInviteRedemptionError>>,
    },
    /// ADR 0055 plan slice S25b2, decision 23: redeem a join link --
    /// see [`ScopedRoomSessionRuntime::redeem_join_link`]'s own doc. Unlike
    /// `RedeemInvite`, this carries no account id at all: a join link names
    /// only a room and an endpoint, so there is nothing to key an in-flight
    /// attempt by until the dial's own handshake authenticates a peer.
    RedeemJoinLink {
        request: LinkRedemption,
        reservation: crate::action_limits::ActionReservation,
        cancel: CancellationToken,
        reply: oneshot::Sender<Result<ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError>>,
    },
    /// ADR 0055 plan slice S23c2a, decision 21: forward a requester's
    /// attachment-permit request onto `peer_account_id`'s own live session
    /// in `room_id`, if one currently exists -- see
    /// [`ScopedRoomSessionRuntime::request_attachment_permit`]'s own doc.
    RequestAttachmentPermit {
        room_id: RoomId,
        peer: SessionPeer,
        /// SW-4b: the one device whose session is asked; `None` asks any
        /// live session with `peer`.
        device_id: Option<DeviceId>,
        origin_operation_id: RoomOperationId,
        chunk_ranges: SpaceBlobChunkRanges,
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
    #[cfg(any(test, feature = "scale-lab"))]
    ConnectedPeers {
        room_id: RoomId,
        reply: oneshot::Sender<Vec<AccountId>>,
    },
    ConnectedAttachmentProviders {
        room_id: RoomId,
        reply: oneshot::Sender<Vec<ScopedAttachmentProvider>>,
    },
    /// R-FRIEND-1: forward a member invite request onto `peer_account_id`'s
    /// live session in `room_id`, if one exists -- see
    /// [`ScopedRoomSessionClient::request_member_invite`]'s own doc.
    RequestMemberInvite {
        room_id: RoomId,
        peer_account_id: AccountId,
        reply: oneshot::Sender<Result<RoomScopedMemberInviteCard, sync::ScopedMemberInviteError>>,
    },
    /// ADR 0055 plan slice S27, decision 24: ensure a session with one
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
    /// SW-4b: [`Self::EnsureSession`] for one device of the member, or one
    /// sibling when `peer_account_id` is the local account -- see
    /// [`ScopedRoomSessionClient::ensure_session_with_device`]. `reply`
    /// carries whether a session with that very device ended up live.
    EnsureDeviceSession {
        room_id: RoomId,
        peer_account_id: AccountId,
        device_id: DeviceId,
        reply: oneshot::Sender<bool>,
    },
    /// Test-only (ADR 0055 plan slice S27): see
    /// [`ScopedRoomSessionRuntime::outbound_session_count`]'s own doc.
    #[cfg(test)]
    OutboundSessionCount {
        room_id: RoomId,
        reply: oneshot::Sender<usize>,
    },
    /// Test-only (ADR 0055 plan slice S37d): see
    /// [`ScopedRoomSessionRuntime::sibling_peers`]'s own doc.
    SiblingPeers {
        room_id: Option<RoomId>,
        reply: oneshot::Sender<Vec<DeviceId>>,
    },
    /// #170: send one sealed Space wake registration through the live session
    /// with that exact endpoint; answers the waker's ack, or none when no
    /// live session or no answer arrived.
    SendSpaceWake {
        room_id: RoomId,
        endpoint_id: IrohEndpointId,
        revision: u32,
        registration: hub_core::space_wake::SealedSpaceWakeRegistration,
        reply: oneshot::Sender<Option<super::space_wake::SpaceWakeAck>>,
    },
}

/// One account's scheduler for scoped-room sessions (see the module doc).
/// Construct with [`Self::spawn`]; stop with [`Self::shutdown`]. Dropping
/// this without calling `shutdown` leaves the runtime's task running
/// detached, exactly like [`super::ScopedSyncHandle`]'s own documented
/// behaviour.
///
/// Everything the loop answers goes through its [`ScopedRoomSessionClient`],
/// which this derefs to: a caller that must not borrow the runtime for the
/// whole wait (an attachment transfer, R-DESK-2) clones the client instead.
pub(crate) struct ScopedRoomSessionRuntime {
    cancel: CancellationToken,
    join: JoinHandle<()>,
    client: ScopedRoomSessionClient,
    /// ADR 0055 plan slice PB-B: the task putting what these sessions admit
    /// on disk (`super::relayed_flush`).
    relayed_flush: JoinHandle<()>,
    /// OR-3: the task showing content dated ahead once it is due
    /// (`super::due_content`).
    due_content: JoinHandle<()>,
    /// M17 and L4: owed join seals and purged content, at start and on a timer
    /// (`super::maintenance`).
    maintenance: JoinHandle<()>,
    /// #35: the task asking again about the join requests this device
    /// waits on (`super::outgoing_join`).
    outgoing_joins: JoinHandle<()>,
}

/// A bounded explicit service pin spanning the caller's ensure/permit handoff.
/// Dropping or cancelling the caller releases it to a short continuation grace.
pub(crate) struct ScopedSessionServiceDemand {
    _pin: reconcile_book::ServingPin,
}

/// The requests a [`ScopedRoomSessionRuntime`]'s loop answers, as a cheap
/// clone of its command channel. Every request fails or comes back empty
/// once the runtime is shut down, as each method's doc says.
#[derive(Clone)]
pub(crate) struct ScopedRoomSessionClient {
    commands: mpsc::Sender<RuntimeCommand>,
    app: std::sync::Weak<HubApp>,
}

#[cfg(test)]
impl ScopedRoomSessionClient {
    /// A client whose runtime is gone: every request it makes finds nobody.
    pub(crate) fn disconnected(app: &Arc<HubApp>) -> Self {
        Self {
            commands: mpsc::channel(1).0,
            app: Arc::downgrade(app),
        }
    }
}

impl std::ops::Deref for ScopedRoomSessionRuntime {
    type Target = ScopedRoomSessionClient;

    fn deref(&self) -> &ScopedRoomSessionClient {
        &self.client
    }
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
        Self::spawn_configured(
            app,
            identity,
            device,
            dialer,
            listener,
            fanout,
            #[cfg(test)]
            None,
        )
    }

    #[cfg(test)]
    pub(crate) fn spawn_with_candidate_start_for_test(
        app: Arc<HubApp>,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        dialer: Arc<dyn ScopedDialer>,
        listener: Arc<dyn ScopedListener>,
        start: AccountId,
    ) -> Self {
        Self::spawn_configured(
            app,
            identity,
            device,
            dialer,
            listener,
            ScopedSessionFanout::default(),
            Some(start),
        )
    }

    fn spawn_configured(
        app: Arc<HubApp>,
        identity: LocalIdentity,
        device: Arc<DeviceKeyBundle>,
        dialer: Arc<dyn ScopedDialer>,
        listener: Arc<dyn ScopedListener>,
        fanout: ScopedSessionFanout,
        #[cfg(test)] initial_candidate_start: Option<AccountId>,
    ) -> Self {
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let (commands_tx, commands_rx) = mpsc::channel(COMMAND_CHANNEL_CAPACITY);
        let relayed_flush = super::relayed_flush::spawn(Arc::clone(&app), cancel.clone());
        let due_content = super::due_content::spawn(Arc::clone(&app), cancel.clone());
        let maintenance =
            super::maintenance::spawn(Arc::clone(&app), Arc::clone(&device), cancel.clone());
        let client_app = Arc::downgrade(&app);
        let client = ScopedRoomSessionClient {
            commands: commands_tx,
            app: client_app,
        };
        let outgoing_joins =
            super::outgoing_join::spawn(Arc::clone(&app), client.clone(), cancel.clone());
        let join = tokio::spawn(run(
            app,
            identity,
            device,
            dialer,
            listener,
            fanout,
            task_cancel,
            commands_rx,
            #[cfg(test)]
            initial_candidate_start,
        ));
        Self {
            cancel,
            join,
            client,
            relayed_flush,
            due_content,
            maintenance,
            outgoing_joins,
        }
    }

    /// Signals the loop to stop, tears down every tracked session and
    /// in-flight attempt, and awaits the task's own clean exit and the
    /// relayed flusher's after its last flush.
    pub(crate) async fn shutdown(self) -> Result<(), ScopedRoomSessionRuntimeError> {
        self.cancel.cancel();
        let sessions = self.join.await;
        let flush = self.relayed_flush.await;
        let due = self.due_content.await;
        let maintenance = self.maintenance.await;
        let outgoing = self.outgoing_joins.await;
        sessions
            .and(flush)
            .and(due)
            .and(maintenance)
            .and(outgoing)
            .map_err(|_join_error| ScopedRoomSessionRuntimeError::TaskPanicked)
    }
}

impl ScopedRoomSessionClient {
    /// Redeems an out-of-band [`ScopedInviteTicket`] this account was
    /// handed (G15), joining the Space it names -- ADR 0055 plan slice S15,
    /// the piece nothing before it wired up: [`reconcile_targets`] only
    /// ever dials a peer this store already holds as a current member of an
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
        let app = self
            .app
            .upgrade()
            .ok_or(ScopedInviteRedemptionError::RuntimeShuttingDown)?;
        let reservation =
            app.reserve_space_action(ticket.room_id)
                .map_err(|error| match error {
                    ScopedRoomError::SpaceLimitReached { limit } => {
                        ScopedInviteRedemptionError::SpaceLimitReached { limit }
                    }
                    _ => ScopedInviteRedemptionError::ActionAdmissionUnavailable,
                })?;
        let cancel = CancellationToken::new();
        let _caller = crate::action_limits::ActionCancellation(cancel.clone());
        let (reply, reply_rx) = oneshot::channel();
        let transfer = AuthorityAllowance::default();
        join_retry::bounded(
            &transfer,
            async {
                self.commands
                    .send(RuntimeCommand::RedeemInvite {
                        ticket,
                        transfer: transfer.clone(),
                        reply,
                        reservation,
                        cancel,
                    })
                    .await
                    .map_err(|_| ScopedInviteRedemptionError::RuntimeShuttingDown)?;
                reply_rx
                    .await
                    .map_err(|_| ScopedInviteRedemptionError::RuntimeShuttingDown)?
            },
            ScopedInviteRedemptionError::TimedOut,
        )
        .await
    }

    /// Redeems a [`ScopedJoinLink`] (ADR 0055 plan slice S25b2, owner
    /// decision 23): dials the link's own device, asks to join, and either
    /// installs a joined session (`ScopedJoinLinkRedemption::Joined`,
    /// through the exact same [`install_session`] call `redeem_invite`'s
    /// own successful redemption uses) or leaves nothing installed
    /// (`RequestPending`) when the request was merely stored for later
    /// approval. Sent into this runtime's own loop as a [`RuntimeCommand`]
    /// exactly like [`Self::redeem_invite`], for the same reason that
    /// method's own doc gives. Transient connection startup failures retry
    /// after 0.5, 1 and 2 seconds. A pending requester learns the outcome by
    /// redeeming the same link again later.
    pub(crate) async fn redeem_join_link(
        &self,
        join_link: ScopedJoinLink,
        display_name: Option<String>,
        note: Option<String>,
    ) -> Result<ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError> {
        let asked_at_ms = current_time_ms();
        // Capture the prior row before dialing. A refusal must never end a
        // replacement request that appeared while this attempt was in flight.
        let prior = self.app.upgrade().and_then(|app| {
            app.store()
                .outgoing_join(join_link.room_id())
                .ok()
                .flatten()
        });
        let redemption = self
            .redeem_join_link_since(join_link.clone(), display_name.clone(), note.clone(), None)
            .await;
        // #35: a stored request is waited on in the background
        // (`super::outgoing_join`); a join ends any wait. #165: a link no
        // member answered is queued there instead of failing, so pressing
        // Join always works and the join lands when a member comes online.
        if let Some(app) = self.app.upgrade() {
            if let Err(error) = &redemption
                && join_link_unreachable(error)
                && let Some(asked_at_ms) = asked_at_ms
                && super::outgoing_join::note_unreachable(
                    &app,
                    &join_link,
                    display_name.clone(),
                    note.clone(),
                    asked_at_ms,
                )
            {
                return Ok(ScopedJoinLinkRedemption::Queued(join_link.room_id()));
            }
            if let (Err(error), Some(prior)) = (&redemption, prior) {
                super::outgoing_join::note_refusal(&app, &join_link, &prior, error);
            }
            if let Ok(redemption) = &redemption {
                super::outgoing_join::note_redeemed(
                    &app,
                    &join_link,
                    display_name,
                    note,
                    asked_at_ms,
                    *redemption,
                );
            }
        }
        redemption
    }

    /// [`Self::redeem_join_link`] once, without noting its outcome: with
    /// `pending_since_ms`, as a requester asking again about the request it
    /// first signed then (#35).
    pub(crate) async fn redeem_join_link_since(
        &self,
        join_link: ScopedJoinLink,
        display_name: Option<String>,
        note: Option<String>,
        pending_since_ms: Option<u64>,
    ) -> Result<ScopedJoinLinkRedemption, ScopedJoinLinkRedemptionError> {
        let app = self
            .app
            .upgrade()
            .ok_or(ScopedJoinLinkRedemptionError::RuntimeShuttingDown)?;
        // A member is joined: its first answer may have been lost, or the
        // join finished in the background (#35). It asks the link device
        // nothing, whose second dial of the pair the double-dial rule could
        // close; its sessions bring the Space as they do for any member.
        let room_id = join_link.room_id();
        // G4: a link join stores the 30-day default unless the device
        // already chose a window (the link dialog writes its choice first).
        if app
            .store()
            .room_scoped_history_window_row(room_id)
            .is_ok_and(|row| row.is_none())
            && let Some(now_ms) = presence_now_ms()
        {
            let _ = app.store().put_room_scoped_history_window(
                room_id,
                hub_store::RoomScopedHistoryWindow::at(
                    hub_store::RoomScopedHistoryChoice::Last30Days,
                    now_ms,
                ),
            );
        }
        if let Ok(local_account_id) = app.scoped_rooms().local_account_id()
            && governance::state(&app, room_id).is_ok_and(|state| state.is_member(local_account_id))
        {
            return Ok(ScopedJoinLinkRedemption::Joined(room_id));
        }
        let (display_name, note) = typed_join_link_text(display_name.as_deref(), note.as_deref())
            .map_err(ScopedJoinError::from)?;
        let reservation =
            app.reserve_space_action(join_link.room_id())
                .map_err(|error| match error {
                    ScopedRoomError::SpaceLimitReached { limit } => {
                        ScopedJoinLinkRedemptionError::SpaceLimitReached { limit }
                    }
                    _ => ScopedJoinLinkRedemptionError::ActionAdmissionUnavailable,
                })?;
        let cancel = CancellationToken::new();
        let _caller = crate::action_limits::ActionCancellation(cancel.clone());
        let (reply, reply_rx) = oneshot::channel();
        let transfer = AuthorityAllowance::default();
        join_retry::bounded(
            &transfer,
            async {
                self.commands
                    .send(RuntimeCommand::RedeemJoinLink {
                        request: LinkRedemption {
                            join_link,
                            display_name,
                            note,
                            pending_since_ms,
                            transfer: transfer.clone(),
                        },
                        reply,
                        reservation,
                        cancel,
                    })
                    .await
                    .map_err(|_| ScopedJoinLinkRedemptionError::RuntimeShuttingDown)?;
                reply_rx
                    .await
                    .map_err(|_| ScopedJoinLinkRedemptionError::RuntimeShuttingDown)?
            },
            ScopedJoinLinkRedemptionError::TimedOut,
        )
        .await
    }

    /// ADR 0055 plan slice S23c2a, decision 21: requests a one-use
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
    /// enforces once it reaches the session. `chunk_ranges` are exactly those
    /// of the Blob GET the caller is about to send: the provider reserves the
    /// permit for that one intent.
    #[cfg(test)]
    pub(crate) async fn request_attachment_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        origin_operation_id: RoomOperationId,
        chunk_ranges: SpaceBlobChunkRanges,
    ) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
        self.request_attachment_permit_peer(
            room_id,
            SessionPeer::Member(peer_account_id),
            None,
            origin_operation_id,
            chunk_ranges,
        )
        .await
    }

    pub(crate) async fn request_attachment_permit_from_provider(
        &self,
        room_id: RoomId,
        provider: ScopedAttachmentProvider,
        origin_operation_id: RoomOperationId,
        chunk_ranges: SpaceBlobChunkRanges,
    ) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
        self.request_attachment_permit_peer(
            room_id,
            provider.peer,
            Some(provider.device_id),
            origin_operation_id,
            chunk_ranges,
        )
        .await
    }

    async fn request_attachment_permit_peer(
        &self,
        room_id: RoomId,
        peer: SessionPeer,
        device_id: Option<DeviceId>,
        origin_operation_id: RoomOperationId,
        chunk_ranges: SpaceBlobChunkRanges,
    ) -> Result<ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError> {
        let (reply, reply_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::RequestAttachmentPermit {
                room_id,
                peer,
                device_id,
                origin_operation_id,
                chunk_ranges,
                reply,
            })
            .await
            .map_err(|_send_error| ScopedAttachmentPermitRequestError::SessionEnded)?;
        match reply_rx.await {
            Ok(result) => result,
            Err(_recv_error) => Err(ScopedAttachmentPermitRequestError::SessionEnded),
        }
    }

    /// R-FRIEND-1: asks `peer_account_id`, a member of `room_id`, for its
    /// account's friend invite over their session -- dialing one first when
    /// none is live ([`Self::ensure_session_with`]) -- and answers the
    /// canonical bytes of the HubCard it hands out, unchecked. The member's
    /// own device decides (`super::sync`'s module doc, "Member invite
    /// requests"). A person is waiting, so the wait for a session -- a new
    /// dial or a background attempt already in flight -- is bounded by
    /// [`MEMBER_INVITE_DIAL_DEADLINE`], not the attempt's own deadline:
    /// [`sync::ScopedMemberInviteError::NoLiveSession`] once it passes. The
    /// session is held as a service demand across the dial and the ask, as an
    /// attachment fetch holds it ([`Self::acquire_service_demand`]); the wait
    /// for the answer is bounded by [`MEMBER_INVITE_ASK_DEADLINE`]
    /// ([`sync::ScopedMemberInviteError::TimedOut`] once it passes) and runs
    /// on the loop's `permit_request_tasks`, as a permit request's does.
    pub(crate) async fn request_member_invite(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
    ) -> Result<RoomScopedMemberInviteCard, sync::ScopedMemberInviteError> {
        let _service = self.acquire_service_demand(room_id, peer_account_id).await;
        let session = tokio::time::timeout(
            MEMBER_INVITE_DIAL_DEADLINE,
            self.ensure_session_with(room_id, peer_account_id),
        )
        .await;
        if !matches!(session, Ok(true)) {
            return Err(sync::ScopedMemberInviteError::NoLiveSession);
        }
        let (reply, reply_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::RequestMemberInvite {
                room_id,
                peer_account_id,
                reply,
            })
            .await
            .map_err(|_send_error| sync::ScopedMemberInviteError::SessionEnded)?;
        reply_rx
            .await
            .unwrap_or(Err(sync::ScopedMemberInviteError::SessionEnded))
    }

    /// ADR 0055 plan slice S23c2a: the account ids of every member this
    /// runtime currently holds a live scoped sync session with in
    /// `room_id` -- for a caller (S23c2b) that wants to try more than one
    /// peer in turn for the same attachment. Sessions with the local
    /// account's own devices (ADR 0055 plan slice S37d) are no member's.
    /// Empty, never an error, when this runtime's own loop is not available
    /// to ask (already shut down, or every handle dropped without calling
    /// [`ScopedRoomSessionRuntime::shutdown`]): unlike
    /// every other method here, there is no meaningfully distinct failure
    /// to report for a request this simple, and "no peers reachable" is
    /// already the honest answer in that case.
    #[cfg(any(test, feature = "scale-lab"))]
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

    /// Current authenticated member and sibling sessions that can serve retained ciphertext.
    /// This internal provider handle preserves the actual sibling device instead of pretending
    /// it is a remote member account. Existing account-only callers keep their old contract.
    pub(crate) async fn connected_attachment_providers(
        &self,
        room_id: RoomId,
    ) -> Vec<ScopedAttachmentProvider> {
        let (reply, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::ConnectedAttachmentProviders { room_id, reply })
            .await
            .is_err()
        {
            return Vec::new();
        }
        reply_rx.await.unwrap_or_default()
    }

    /// ADR 0055 plan slice S27, decision 24: ensures this account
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

    /// SW-4b: [`Self::ensure_session_with`] for one device, `device_id` of
    /// the member `peer_account_id`: a member's file lives only on the
    /// device that uploaded it, so a fetch that needs that device cannot
    /// make do with a session another of the account's devices answered,
    /// which `ensure_session_with` counts as enough. Dials that device's
    /// active endpoint alone, by its signed routes, when no session with it
    /// is live -- outside the fan-out target, bounded by the same
    /// [`SCOPED_SESSION_ESTABLISH_DEADLINE`]; a dial of this same device
    /// already in flight is joined, never repeated. A failed dial starts no
    /// retry clock for the member: it says nothing of its other devices.
    /// `peer_account_id` the local account names a sibling, `device_id`
    /// itself, which the one sibling session a device keeps per Space may
    /// not be with; this device itself answers `false`. Answers whether a
    /// session with that very device is live.
    pub(crate) async fn ensure_session_with_device(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        device_id: DeviceId,
    ) -> bool {
        let (reply, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::EnsureDeviceSession {
                room_id,
                peer_account_id,
                device_id,
                reply,
            })
            .await
            .is_err()
        {
            return false;
        }
        reply_rx.await.unwrap_or(false)
    }

    /// #170: sends one sealed Space wake registration through the live session
    /// with `endpoint_id` in `room_id`, if one exists, and waits for the
    /// waker's `WakeRegistered` answer. No dial is made here; the caller may
    /// [`Self::ensure_session_with_device`] first.
    pub(crate) async fn send_space_wake(
        &self,
        room_id: RoomId,
        endpoint_id: IrohEndpointId,
        revision: u32,
        registration: hub_core::space_wake::SealedSpaceWakeRegistration,
    ) -> Option<super::space_wake::SpaceWakeAck> {
        let (reply, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::SendSpaceWake {
                room_id,
                endpoint_id,
                revision,
                registration,
                reply,
            })
            .await
            .is_err()
        {
            return None;
        }
        // A waker's answer is small and local; a missing one is a lost wake,
        // not something to hold the member's pass on.
        tokio::time::timeout(std::time::Duration::from_secs(5), reply_rx)
            .await
            .ok()?
            .ok()?
    }

    /// Test-only (ADR 0055 plan slice S27): the number of sessions this
    /// runtime currently tracks for `room_id` that it dialed itself
    /// (`SessionEntry::outbound`, live -- not yet reaped as finished). The
    /// bounded-fan-out tests need to observe this directly, keyed by
    /// direction; no production caller needs anything this specific --
    /// [`Self::connected_peers`] already answers "who", not "which
    /// direction", for every real caller.
    pub(crate) async fn acquire_service_demand(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
    ) -> Option<ScopedSessionServiceDemand> {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::AcquireServiceDemand {
                key: (room_id, SessionPeer::Member(peer_account_id)),
                reply,
            })
            .await
            .ok()?;
        receive.await.ok().flatten()
    }
    #[cfg(any(test, feature = "scale-lab"))]
    pub(crate) async fn session_budget_snapshot(
        &self,
        probe: Option<RoomId>,
    ) -> SessionBudgetSnapshot {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::BudgetSnapshot { probe, reply })
            .await
            .expect("runtime alive");
        receive.await.expect("runtime replies")
    }
    #[cfg(any(test, feature = "scale-lab"))]
    pub(crate) async fn set_mirror_priority(&self, room: RoomId, mirrored: bool) {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::MirrorPriority {
                room,
                mirrored,
                reply,
            })
            .await
            .expect("runtime alive");
        receive.await.expect("runtime replies");
    }
    #[cfg(test)]
    pub(crate) async fn pause_next_outbound_install(&self) -> (Arc<Notify>, Arc<Notify>) {
        let pause = OutboundInstallPause {
            created: Arc::new(Notify::new()),
            release: Arc::new(Notify::new()),
        };
        let result = (Arc::clone(&pause.created), Arc::clone(&pause.release));
        self.commands
            .send(RuntimeCommand::PauseOutboundInstall { pause })
            .await
            .expect("runtime alive");
        result
    }
    #[cfg(test)]
    pub(crate) async fn opening_diagnostics(&self, room: RoomId) -> Vec<String> {
        let (reply, receiver) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::OpeningDiagnostics { room, reply })
            .await
            .is_err()
        {
            return vec!["runtime closed".to_owned()];
        }
        receiver.await.unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) async fn installed_session_count(&self, room: RoomId) -> usize {
        let (reply, receive) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::InstalledSessionCount { room, reply })
            .await
            .expect("runtime alive");
        receive.await.expect("runtime replies")
    }

    #[cfg(any(test, feature = "scale-lab"))]
    pub(crate) async fn reconcile_work(&self, reset: bool) -> (u64, u64) {
        let (reply, receive) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::ReconcileWork { reset, reply })
            .await
            .is_err()
        {
            return (0, 0);
        }
        receive.await.unwrap_or_default()
    }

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

    /// Test-only (ADR 0055 plan slice S37d): the other devices of the local
    /// account this runtime holds a live session with in `room_id`, in
    /// either direction; empty when its loop is not available.
    #[cfg(test)]
    pub(crate) async fn sibling_peers(&self, room_id: RoomId) -> Vec<DeviceId> {
        self.sibling_devices(Some(room_id)).await
    }
    pub(crate) async fn active_sibling_devices(&self) -> Vec<DeviceId> {
        self.sibling_devices(None).await
    }
    async fn sibling_devices(&self, room_id: Option<RoomId>) -> Vec<DeviceId> {
        let (reply, reply_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::SiblingPeers { room_id, reply })
            .await
            .is_err()
        {
            return Vec::new();
        }
        reply_rx.await.unwrap_or_default()
    }
}

/// One pair's redial backoff (see the module doc's "Reconnect discipline").
#[derive(Clone, Copy)]
struct RetryState {
    /// Retries scheduled since the pair's last healthy session.
    attempts: u32,
    next_attempt_at: Instant,
    /// The pair's run of sessions that ended with a [`LONG_BUSY`] (see [`LongBusy::after`]).
    long_busy: LongBusy,
}

/// Review G3-04, 0.0.1 test #63: a pair's run of [`LONG_BUSY`] session ends since its last
/// healthy one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct LongBusy {
    streak: u32,
    /// Short BUSY ends in a row; past [`SHORT_BUSY_AT_HINT`] they back off as usual.
    short: u32,
}

impl LongBusy {
    /// The run after a session that ended `end`. A long BUSY counts; a short BUSY -- a
    /// ready-soon answer, the newcomer catch-up's own -- neither counts nor breaks the run; any
    /// other end breaks it.
    fn after(self, end: SessionEnd) -> Self {
        match end {
            SessionEnd::Busy(delay) if delay >= LONG_BUSY => Self {
                streak: self.streak.saturating_add(1),
                ..self
            },
            SessionEnd::Busy(delay) if delay <= SHORT_BUSY => self,
            _ => Self::default(),
        }
    }
}

/// Test only: every reaped session's end and the long BUSY run it left, by local account and
/// room.
#[cfg(test)]
pub(super) static LONG_BUSY_RUNS: Mutex<Vec<(AccountId, RoomId, SessionEnd, u32)>> =
    Mutex::new(Vec::new());

/// The least a pair waits after a long BUSY end that leaves its run at `streak`:
/// [`LONG_BUSY_FLOOR_BASE`] for the first, doubled for each further one, at most
/// [`LONG_BUSY_CAP`] -- 5 s, 10 s, 20 s and so on, so a peer that keeps refusing (one that
/// does not hold the Space yet) is not redialed every few seconds for good.
fn long_busy_floor(streak: u32) -> Duration {
    let doublings = streak.saturating_sub(1);
    LONG_BUSY_FLOOR_BASE
        .saturating_mul(1_u32.checked_shl(doublings).unwrap_or(u32::MAX))
        .min(LONG_BUSY_CAP)
}
const MAX_REDIAL_FAILURES: u32 = 8;
impl RetryState {
    fn ready(&self, now: Instant) -> bool {
        self.attempts < MAX_REDIAL_FAILURES && self.next_attempt_at <= now
    }
}

/// SYNC-ROBUST (research recommendation 3): this device's budget for the
/// dials its reconcile passes start: at most [`MAX_CONCURRENT_DIALS`]
/// attempts holding a dial ([`holding_dials`]), and a token bucket refilling
/// one dial per [`DIAL_TOKEN_INTERVAL`] up to a burst -- the outbound target
/// of every room the device dials in, its active views' size ([`Self::fit`])
/// -- so a device that lost its sessions refills its views at once, and one
/// whose dials keep failing dials about once a second, however many rooms
/// and members it has.
#[derive(Debug)]
pub(super) struct DialBudget {
    /// The dial credit banked, one [`DIAL_TOKEN_INTERVAL`] per token.
    credit: Duration,
    /// The most credit the bucket banks.
    burst: Duration,
    refilled_at: Instant,
}

impl DialBudget {
    /// A full bucket of `burst` tokens at `now`.
    pub(super) fn new(burst: usize, now: Instant) -> Self {
        let burst = Self::tokens(burst);
        Self {
            credit: burst,
            burst,
            refilled_at: now,
        }
    }

    /// `tokens` dials' worth of credit, one at the least.
    fn tokens(tokens: usize) -> Duration {
        DIAL_TOKEN_INTERVAL.saturating_mul(u32::try_from(tokens.max(1)).unwrap_or(u32::MAX))
    }

    /// Sizes the bucket to `burst` tokens -- the outbound target of every
    /// room the device dials in -- a room new to it bringing its own burst.
    pub(super) fn fit(&mut self, burst: usize) {
        let burst = Self::tokens(burst);
        if burst > self.burst {
            self.credit = self.credit.saturating_add(burst - self.burst);
        }
        self.burst = burst;
        self.credit = self.credit.min(burst);
    }

    /// Whether a dial may start at `now` while `holding` attempts hold a
    /// dial ([`holding_dials`]).
    pub(super) fn allows(&mut self, now: Instant, holding: usize) -> bool {
        let elapsed = now.saturating_duration_since(self.refilled_at);
        self.credit = self.credit.saturating_add(elapsed).min(self.burst);
        self.refilled_at = now;
        holding < MAX_CONCURRENT_DIALS && self.credit >= DIAL_TOKEN_INTERVAL
    }

    /// Takes one dial's token at `now` when [`Self::allows`] one.
    pub(super) fn take(&mut self, now: Instant, holding: usize) -> bool {
        let allowed = self.allows(now, holding);
        if allowed {
            self.credit -= DIAL_TOKEN_INTERVAL;
        }
        allowed
    }
    fn next_credit<'a>(
        &self,
        now: Instant,
        started: impl IntoIterator<Item = &'a Instant>,
    ) -> Instant {
        let token = now + DIAL_TOKEN_INTERVAL.saturating_sub(self.credit);
        let holding: Vec<_> = started
            .into_iter()
            .copied()
            .filter(|at| now.saturating_duration_since(*at) < DIAL_HOLD)
            .collect();
        if holding.len() >= MAX_CONCURRENT_DIALS {
            token.max(holding.into_iter().min().unwrap() + DIAL_HOLD)
        } else {
            token
        }
    }
}

/// SYNC-ROBUST: how many of the attempts that started at `started` still
/// hold one of the [`MAX_CONCURRENT_DIALS`] at `now`: those younger than
/// [`DIAL_HOLD`].
pub(super) fn holding_dials<'a>(
    now: Instant,
    started: impl IntoIterator<Item = &'a Instant>,
) -> usize {
    started
        .into_iter()
        .filter(|at| now.saturating_duration_since(**at) < DIAL_HOLD)
        .count()
}

/// SYNC-ROBUST: how a session this device did not stop itself ended, which
/// sets its pair's backoff floor (see the module doc's "Reconnect
/// discipline").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionEnd {
    /// The peer closed it cleanly (`DONE`): it rotated this side away,
    /// stopped, or removed or blocked it.
    PeerDone,
    /// The peer refused it `BUSY`, asking for this long before a redial.
    Busy(Duration),
    /// The peer is dormant in this Space and asked not to be dialed until a wake.
    Dormant,
    /// The peer closed it `UNAUTHORIZED`.
    Unauthorized,
    /// A protocol violation, found by either side.
    Protocol,
    /// The link, the stream or the session task failed: the transport, a
    /// peer the writer took for dead, or this device.
    Transport,
}

impl SessionEnd {
    fn of(result: &Result<(), sync::ScopedSyncError>) -> Self {
        let Err(error) = result else {
            return Self::PeerDone;
        };
        if let Some(retry_after) = error.busy_retry_after() {
            return Self::Busy(retry_after);
        }
        if error.closed_unauthorized() {
            return Self::Unauthorized;
        }
        if error.closed_dormant() {
            return Self::Dormant;
        }
        match error {
            sync::ScopedSyncError::ClosedByPeer { .. }
            | sync::ScopedSyncError::Protocol(_)
            | sync::ScopedSyncError::Canonical(_) => Self::Protocol,
            _ => Self::Transport,
        }
    }

    /// The least the pair waits before its next dial. A sibling's refusal
    /// is its state lagging the account's own, which the next session with
    /// it may already mend.
    fn floor(self, sibling: bool) -> Option<Duration> {
        match self {
            Self::PeerDone => Some(PEER_DONE_RETRY),
            Self::Busy(retry_after) => Some(retry_after),
            Self::Dormant => Some(DORMANT_RETRY),
            Self::Unauthorized if sibling => None,
            Self::Unauthorized => Some(UNAUTHORIZED_RETRY),
            Self::Protocol => Some(PROTOCOL_RETRY),
            Self::Transport => None,
        }
    }

    /// Test and scale-lab only: the G2 counter this end counts toward.
    #[cfg(any(test, feature = "scale-lab"))]
    fn event(self) -> super::metrics::SessionEvent {
        match self {
            Self::PeerDone | Self::Dormant => super::metrics::SessionEvent::EndedByPeer,
            Self::Busy(_) => super::metrics::SessionEvent::EndedBusy,
            Self::Unauthorized => super::metrics::SessionEvent::EndedUnauthorized,
            Self::Protocol => super::metrics::SessionEvent::EndedProtocol,
            Self::Transport => super::metrics::SessionEvent::EndedTransport,
        }
    }
}

/// Who one session or dial of a room is with (ADR 0055 plan slice S37d): an
/// account sharing the Space -- one session per account, whichever of its
/// devices answers -- or one other active device of the local account, each
/// keyed apart, so every sibling holds a session of its own and a new one
/// never waits for another's to end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum SessionPeer {
    Member(AccountId),
    Sibling(DeviceId),
}

/// One live session that may serve an attachment: its peer, the peer's
/// account and the very device the session runs with (SW-4b), so a permit
/// request goes to that device, and a fetch can tell an author's devices
/// apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScopedAttachmentProvider {
    peer: SessionPeer,
    account_id: AccountId,
    device_id: DeviceId,
    /// The endpoint this session authenticated as the device's, known before
    /// a permit so the blob connection and a stream slot come first.
    endpoint_id: IrohEndpointId,
}

impl ScopedAttachmentProvider {
    pub(crate) const fn account_id(self) -> AccountId {
        self.account_id
    }

    pub(crate) const fn device_id(self) -> DeviceId {
        self.device_id
    }

    pub(crate) const fn endpoint_id(self) -> IrohEndpointId {
        self.endpoint_id
    }
}

impl SessionPeer {
    /// The peer a handshake authenticated as `peer_device_id` of
    /// `peer_account_id`, the local account being `local_account_id`.
    fn of(
        peer_account_id: AccountId,
        peer_device_id: DeviceId,
        local_account_id: AccountId,
    ) -> Self {
        if peer_account_id == local_account_id {
            Self::Sibling(peer_device_id)
        } else {
            Self::Member(peer_account_id)
        }
    }

    /// The member account, `None` for a sibling.
    const fn member(self) -> Option<AccountId> {
        match self {
            Self::Member(account_id) => Some(account_id),
            Self::Sibling(_) => None,
        }
    }

    const fn is_sibling(self) -> bool {
        matches!(self, Self::Sibling(_))
    }

    /// The sibling's device, `None` for a member.
    const fn sibling_device(self) -> Option<DeviceId> {
        match self {
            Self::Sibling(device_id) => Some(device_id),
            Self::Member(_) => None,
        }
    }
}

/// One dial, and the peer it counts toward: its room and its peer. A member
/// counts as connected while a session with any of its devices is live.
pub(super) type SessionKey = (RoomId, SessionPeer);

/// One session: its room, its peer, and the peer's device it runs with. A
/// member account's devices each hold a session of their own, so two online
/// devices of one account never displace each other's (ADR 0055 plan slice
/// S37d); a sibling's device is its peer's own.
type SessionSlot = (RoomId, SessionPeer, DeviceId);

/// SW-18: whether `slot`'s session is busy with content -- this device
/// fetches over it (service demand, for its device or its whole account) or
/// it serves its peer a transfer ([`sync::ServingWindow`]). No path ends
/// such a session for another one's sake until that transfer ends or passes
/// its own deadline.
fn session_busy(
    serving: &ServingSessions,
    slot: SessionSlot,
    entry: Option<&SessionEntry>,
    now: Instant,
) -> bool {
    serving.needed_device(slot, now)
        || entry.is_some_and(|entry| entry.handle.serving_window().in_use(now))
}

/// The dial `slot` counts toward.
const fn slot_key(slot: &SessionSlot) -> SessionKey {
    (slot.0, slot.1)
}

/// A live session toward `key`, with any of its devices.
fn live_session(
    sessions: &BTreeMap<SessionSlot, SessionEntry>,
    key: SessionKey,
) -> Option<&SessionEntry> {
    let first = (key.0, key.1, DeviceId::from_bytes([0; 32]));
    let last = (key.0, key.1, DeviceId::from_bytes([255; 32]));
    sessions
        .range(first..=last)
        .find(|(_, entry)| !entry.handle.is_finished())
        .map(|(_, entry)| entry)
}

/// ADR 0055 plan slice S37c: the local account's Space directory as the
/// run loop last read it, shared with its inbound accepts, which refuse a
/// session of a Space it hides. `None` until the first read, or while the
/// directory cannot be read: then it hides nothing.
type SharedDirectory = Arc<Mutex<Option<Arc<SpaceDirectoryReduction>>>>;

/// A tracked, currently-installed session, tagged with the direction it was
/// established in -- to resolve the same-pair double-dial conflict (see
/// [`install_session`]) and, with when it was installed, to choose which
/// session a rotation closes (see [`rotate_sessions`]) and when a session
/// with a sibling has had its chance ([`stop_unproductive_sibling_sessions`]).
struct SessionEntry {
    handle: RuntimeSession,
    outbound: bool,
    established: Instant,
    visit: bool,
    /// Whether a join exchange just ran over this session ([`ScopedSyncHandle::mark_joined`]).
    joined: bool,
}

struct InboundEstablished {
    room_id: RoomId,
    peer_account_id: AccountId,
    handle: ScopedSyncHandle,
    /// The admission this session took against its room's inbound cap,
    /// released by `run` once the session is installed; `None` for an
    /// invitee join or a join-link requester, which the cap never refuses.
    slot: Option<InboundSlot>,
    /// SW-18: the session of another account's extra device this admission
    /// takes the place of in a full room, which `run` ends once this one is
    /// installed.
    evict: Option<SessionSlot>,
}

/// ADR 0055 plan slice S37d, SW-18: the sessions one member account's
/// devices are sure of in one room on this device. Each device of an account
/// keeps a session of its own ([`SessionSlot`]) while the room has room; a
/// device past these two holds an extra place, which a full room gives to a
/// device of an account holding fewer, so an account with many devices
/// never shuts another member out.
const MAX_MEMBER_DEVICE_SESSIONS: usize = 2;

/// SW-18: how long a newly established session keeps its place in a full
/// room. Any inbound member device may claim an extra device's place, even a
/// short-lived visitor; without this grace the extra device that reconnected
/// once the visitor left would give its place to the next visitor at once,
/// churning one session per visit. The same thirty seconds the budget gives a
/// new session before it may be reaped.
const EVICTION_GRACE: Duration = Duration::from_secs(30);

/// Per-room session accounting behind decision 24's inbound cap
/// ([`ScopedSessionFanout::inbound_limit_per_room`]), shared between `run`
/// and every [`run_inbound_accept`] task it spawns (ADR 0055 plan slices S27
/// and S27c). A room counts its member places by account and by device
/// (SW-18): every member device this device has a session with there or is
/// about to have -- its live tracked sessions in either direction, its
/// outbound attempts in flight (whose device is not known yet), and its
/// member sessions admitted but not yet installed -- each device once,
/// however many sessions or attempts it has. Up to the cap's number of
/// member accounts hold places, and up to [`MAX_MEMBER_DEVICE_SESSIONS`]
/// times the cap member devices, so the room never holds more sessions than
/// it did when every account was held to two devices.
///
/// A device that already holds a place -- a reconnect after a restart while
/// its old session has not ended yet, a double dial -- is always admitted:
/// one place per peer device. Any other member device is admitted while the
/// room has places for it. In a full room a device of an account holding
/// fewer than [`MAX_MEMBER_DEVICE_SESSIONS`] places takes the place of an
/// extra device -- a live session past those two of the account holding the
/// most -- and `run` ends that session ([`InboundEstablished::evict`]); an
/// extra device is refused. A session in use for content -- serving its peer
/// a transfer ([`sync::ServingWindow`]) or fetching one from it (the run
/// loop's service demand) -- never gives its place away until that transfer
/// ends or passes its own deadline, nor does one established less than
/// [`EVICTION_GRACE`] ago: another extra device gives way, or the newcomer
/// is refused. Each place given away is claimed by one admission
/// alone, so two can never count the same departing session. A sibling device of the local account is never refused, and
/// takes no member place. The admission counts from that very moment
/// ([`InboundSlot`]); a reconcile pass dials a member only into a place it
/// takes the same way ([`Self::take_dial_slots`], ADR 0055 plan slice M11d).
/// Concurrent accepts can therefore never overrun the cap together, nor can
/// inbound members and this device's own dials. An invitee join, a
/// join-link requester and a caller-driven dial (a redemption,
/// [`ScopedRoomSessionRuntime::ensure_session_with`]) are never refused by
/// it, though each counts once it is tracked.
#[derive(Default)]
pub(super) struct RoomSessionSlots {
    /// Per room, per peer: the places of live tracked sessions (either
    /// direction) and outbound attempts in flight, replaced wholesale by
    /// [`refresh_session_slots_for_rooms`].
    tracked: BTreeMap<RoomId, BTreeMap<SessionPeer, Places>>,
    /// Per room, per peer: the places of member sessions a
    /// [`run_inbound_accept`] task admitted that `run` has not yet installed
    /// or discarded, one per live [`InboundSlot`].
    admitting: BTreeMap<RoomId, BTreeMap<SessionPeer, Places>>,
    /// The live sessions whose places an admission in flight takes
    /// ([`InboundSlot::evict`]), counted for nobody until it is installed
    /// (and the session ended) or dropped.
    claimed: BTreeSet<SessionSlot>,
}

/// One peer's sessions and attempts in one room: by device, and those whose
/// device is not known yet (an outbound attempt in flight).
#[derive(Clone, Debug, Default)]
struct Places {
    devices: BTreeMap<DeviceId, usize>,
    unknown: usize,
    /// Of `tracked` only: each live session's [`sync::ServingWindow`], by
    /// its device.
    serving: BTreeMap<DeviceId, sync::ServingWindow>,
    /// Of `tracked` only: when each live session was established, by its
    /// device ([`EVICTION_GRACE`]).
    established: BTreeMap<DeviceId, Instant>,
    /// Of `tracked` only (NW-2): how many of these places are this device's
    /// own dials -- outbound sessions and attempts in flight -- which never
    /// count against the inbound share of the room's cap.
    dialed: usize,
}

impl Places {
    fn add(&mut self, device: Option<DeviceId>) {
        match device {
            Some(device) => *self.devices.entry(device).or_insert(0) += 1,
            None => self.unknown += 1,
        }
    }

    fn remove(&mut self, device: Option<DeviceId>) {
        match device {
            Some(device) => {
                if let Some(count) = self.devices.get_mut(&device) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        self.devices.remove(&device);
                    }
                }
            }
            None => self.unknown = self.unknown.saturating_sub(1),
        }
    }

    fn is_empty(&self) -> bool {
        self.devices.is_empty() && self.unknown == 0
    }
}

/// Whether one more session toward a peer device fits in its room
/// ([`RoomSessionSlots::fits`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fit {
    Yes,
    /// It fits once the session of this extra device ends.
    Evict(SessionSlot),
    No(Refusal),
}

/// Why a member device finds no place in its room on this device
/// ([`RoomSessionSlots::fits`]); each refusal logs its own cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    /// The room holds sessions with as many member accounts as its cap.
    Accounts,
    /// Every member place is taken, and the device's account already holds
    /// the two it is sure of.
    ExtraDevice,
    /// Every member place is taken by accounts' first two devices, or is
    /// already given to another admission.
    Places,
    /// Every member place is taken, and each extra device's session that
    /// could give way serves or fetches content, or was established less
    /// than [`EVICTION_GRACE`] ago.
    InUse,
}

impl Refusal {
    const fn cause(self) -> &'static str {
        match self {
            Self::Accounts => "accounts_full",
            Self::ExtraDevice => "extra_device",
            Self::Places => "places_full",
            Self::InUse => "places_in_use",
        }
    }

    const fn describe(self) -> &'static str {
        match self {
            Self::Accounts => "the room holds sessions with as many member accounts as it may",
            Self::ExtraDevice => {
                "the member's account already holds its two places and the room has none spare"
            }
            Self::Places => "every member place in the room is taken and none can give way",
            Self::InUse => {
                "every member place in the room is taken and each that could give way serves or \
                 fetches content, or has only just connected"
            }
        }
    }
}

/// One member account's places in a room ([`RoomSessionSlots::member_places`]): its devices,
/// its attempts of unknown device, and how many of them all are this device's own dials.
type MemberPlaces = (BTreeSet<DeviceId>, usize, usize);

impl RoomSessionSlots {
    /// The member places `room_id` holds: by account, its devices and
    /// attempts of unknown device together; a claimed session counts for
    /// nobody.
    fn member_places(&self, room_id: RoomId) -> BTreeMap<AccountId, MemberPlaces> {
        let mut places: BTreeMap<AccountId, MemberPlaces> = BTreeMap::new();
        for (map, live) in [(&self.tracked, true), (&self.admitting, false)] {
            for (peer, held) in map.get(&room_id).into_iter().flatten() {
                let SessionPeer::Member(account) = peer else {
                    continue;
                };
                let entry = places.entry(*account).or_default();
                entry.0.extend(
                    held.devices.keys().copied().filter(|device| {
                        !live || !self.claimed.contains(&(room_id, *peer, *device))
                    }),
                );
                entry.1 += held.unknown;
                entry.2 += held.dialed;
            }
        }
        places.retain(|_, held| !held.0.is_empty() || held.1 > 0);
        places
    }

    /// Whether `device` of `key`'s peer already holds a place in its room
    /// that no admission claimed.
    fn holds_device(&self, key: SessionKey, device: DeviceId) -> bool {
        let held = |map: &BTreeMap<RoomId, BTreeMap<SessionPeer, Places>>| {
            map.get(&key.0)
                .and_then(|peers| peers.get(&key.1))
                .is_some_and(|held| held.devices.contains_key(&device))
        };
        (held(&self.tracked) && !self.claimed.contains(&(key.0, key.1, device)))
            || held(&self.admitting)
    }

    /// Whether `slot`'s live session serves its peer content at `now`
    /// ([`sync::ServingWindow`]).
    fn serves(&self, slot: SessionSlot, now: Instant) -> bool {
        self.tracked
            .get(&slot.0)
            .and_then(|peers| peers.get(&slot.1))
            .and_then(|held| held.serving.get(&slot.2))
            .is_some_and(|window| window.in_use(now))
    }

    /// Whether `slot`'s live session was established less than
    /// [`EVICTION_GRACE`] before `now`.
    fn settling(&self, slot: SessionSlot, now: Instant) -> bool {
        self.tracked
            .get(&slot.0)
            .and_then(|peers| peers.get(&slot.1))
            .and_then(|held| held.established.get(&slot.2))
            .is_some_and(|at| now.saturating_duration_since(*at) < EVICTION_GRACE)
    }

    /// Whether one more session toward `key`'s peer -- its `device` when
    /// known -- fits under `limit`; see this type's own doc. `in_use` tells
    /// a live session busy with content or only just established, which
    /// never gives its place away.
    ///
    /// NW-2: an inbound admission passes the `reserve` this device's own
    /// dials keep (its outbound target): inbound members then hold at most
    /// `limit - reserve` accounts and twice that many devices, counted
    /// without the places of the device's own dials, so members dialing in
    /// -- fifteen Sybil accounts, say -- never take the places the device's
    /// own choice of peers needs. A dial passes 0 and fits under the whole
    /// `limit`.
    fn fits(
        &self,
        key: SessionKey,
        device: Option<DeviceId>,
        limit: usize,
        reserve: usize,
        in_use: impl Fn(SessionSlot) -> bool,
    ) -> Fit {
        let SessionPeer::Member(account) = key.1 else {
            return Fit::Yes;
        };
        if device.is_some_and(|device| self.holds_device(key, device)) {
            return Fit::Yes;
        }
        let places = self.member_places(key.0);
        let count = |held: &MemberPlaces| held.0.len() + held.1;
        let own = places.get(&account).map_or(0, count);
        if own == 0 && places.len() >= limit {
            return Fit::No(Refusal::Accounts);
        }
        let (devices, cap) = if reserve == 0 {
            (places.values().map(count).sum::<usize>(), limit)
        } else {
            let inbound = |held: &MemberPlaces| count(held).saturating_sub(held.2);
            let share = limit.saturating_sub(reserve);
            let own_inbound = places.get(&account).map_or(0, inbound);
            let accounts = places.values().filter(|held| inbound(held) > 0).count();
            if own_inbound == 0 && accounts >= share {
                return Fit::No(Refusal::Accounts);
            }
            (places.values().map(inbound).sum::<usize>(), share)
        };
        if devices < cap.saturating_mul(MAX_MEMBER_DEVICE_SESSIONS) {
            return Fit::Yes;
        }
        if own >= MAX_MEMBER_DEVICE_SESSIONS {
            return Fit::No(Refusal::ExtraDevice);
        }
        // A full room: an extra device of the account holding the most --
        // its highest live session neither claimed nor in use -- gives way.
        let mut crowded: Vec<(usize, AccountId)> = places
            .iter()
            .filter(|(_, held)| count(held) > MAX_MEMBER_DEVICE_SESSIONS)
            .map(|(peer, held)| (count(held), *peer))
            .collect();
        crowded.sort_unstable_by(|a, b| b.cmp(a));
        let mut busy = false;
        let victim = crowded.into_iter().find_map(|(_, peer)| {
            let peer = SessionPeer::Member(peer);
            self.tracked
                .get(&key.0)?
                .get(&peer)?
                .devices
                .keys()
                .rev()
                .map(|device| (key.0, peer, *device))
                .find(|slot| {
                    if self.claimed.contains(slot) {
                        return false;
                    }
                    let free = !in_use(*slot);
                    busy |= !free;
                    free
                })
        });
        match victim {
            Some(victim) => Fit::Evict(victim),
            None if busy => Fit::No(Refusal::InUse),
            None => Fit::No(Refusal::Places),
        }
    }

    /// Counts a live session toward `slot` in `tracked`, with its serving
    /// window -- what [`refresh_session_slots_for_rooms`] does for every
    /// live session -- for tests that stand up a room's places directly.
    #[cfg(test)]
    pub(super) fn track_for_test(&mut self, slot: SessionSlot, serving: sync::ServingWindow) {
        let held = self
            .tracked
            .entry(slot.0)
            .or_default()
            .entry(slot.1)
            .or_default();
        held.add(Some(slot.2));
        held.serving.insert(slot.2, serving);
    }

    /// Records when `slot`'s tracked session was established, as
    /// [`refresh_session_slots_for_rooms`] does for every live session.
    #[cfg(test)]
    pub(super) fn note_established_for_test(&mut self, slot: SessionSlot, at: Instant) {
        self.tracked
            .entry(slot.0)
            .or_default()
            .entry(slot.1)
            .or_default()
            .established
            .insert(slot.2, at);
    }

    /// ADR 0055 plan slice M11d: keeps of `targets`, a reconcile pass's
    /// dials in each room's preference order, each one while it fits
    /// ([`Self::fits`]; a dial never ends another's session), counting it in
    /// `tracked` at once, under the same lock an inbound admission takes.
    /// Before this, a pass dialed up to its outbound target whatever the
    /// room held: a device whose inbound members filled the room while one
    /// of its own dials was down (refused `BUSY`, or ended) dialed back up to
    /// its target, over the cap.
    pub(super) fn take_dial_slots(
        &mut self,
        targets: Vec<SessionKey>,
        limit: usize,
    ) -> Vec<SessionKey> {
        let mut taken = Vec::with_capacity(targets.len());
        for key in targets {
            let device = key.1.sibling_device();
            if self.fits(key, device, limit, 0, |_| true) != Fit::Yes {
                continue;
            }
            let held = self
                .tracked
                .entry(key.0)
                .or_default()
                .entry(key.1)
                .or_default();
            held.add(device);
            held.dialed += 1;
            taken.push(key);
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
pub(super) struct InboundSlot {
    slots: Arc<Mutex<RoomSessionSlots>>,
    key: SessionKey,
    device: DeviceId,
    /// The live session whose place this admission takes in a full room,
    /// claimed in [`RoomSessionSlots::claimed`] until this drops.
    evict: Option<SessionSlot>,
}

impl InboundSlot {
    /// Admits one more member session toward `key`'s `device` if it fits in
    /// its room on this device ([`RoomSessionSlots::fits`]), counting it at
    /// once; with the session of the extra device it takes the place of,
    /// when the room is full, claimed at once; or why it does not fit.
    /// `fetching` tells a live session this device fetches content over
    /// (the run loop's service demand, by device or for the whole account);
    /// it, a session serving content ([`RoomSessionSlots::serves`]) and one
    /// established less than [`EVICTION_GRACE`] ago keep their places.
    pub(super) fn admit(
        slots: &Arc<Mutex<RoomSessionSlots>>,
        key: SessionKey,
        device: DeviceId,
        limit: usize,
        reserve: usize,
        fetching: impl Fn(SessionSlot) -> bool,
    ) -> Result<(Self, Option<SessionSlot>), Refusal> {
        let now = Instant::now();
        let mut guard = slots.lock().unwrap_or_else(PoisonError::into_inner);
        let fit = guard.fits(key, Some(device), limit, reserve, |slot| {
            guard.serves(slot, now) || guard.settling(slot, now) || fetching(slot)
        });
        let evict = match fit {
            Fit::Yes => None,
            Fit::Evict(victim) => Some(victim),
            Fit::No(refusal) => return Err(refusal),
        };
        guard
            .admitting
            .entry(key.0)
            .or_default()
            .entry(key.1)
            .or_default()
            .add(Some(device));
        if let Some(victim) = evict {
            guard.claimed.insert(victim);
        }
        Ok((
            Self {
                slots: Arc::clone(slots),
                key,
                device,
                evict,
            },
            evict,
        ))
    }
}

impl Drop for InboundSlot {
    fn drop(&mut self) {
        let mut guard = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(victim) = self.evict {
            guard.claimed.remove(&victim);
        }
        let (room_id, peer) = self.key;
        let Some(peers) = guard.admitting.get_mut(&room_id) else {
            return;
        };
        if let Some(places) = peers.get_mut(&peer) {
            places.remove(Some(self.device));
            if places.is_empty() {
                peers.remove(&peer);
            }
        }
        if peers.is_empty() {
            guard.admitting.remove(&room_id);
        }
    }
}

/// What one `outbound_attempts` task produced: either an ordinary
/// reconcile-driven attempt's own folded outcome (see [`run_outbound_attempt_toward`]'s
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
    /// An ordinary attempt where every endpoint of the peer refused the
    /// session protocol with a confirmed refusal (P-FORWARD-COMPAT D7,
    /// `PeerLacksProtocol`): the pair waits out the shortest block left.
    OrdinaryPeerLacksProtocol(Duration),
    /// An ordinary attempt the handshake refused `BUSY` (audit NET-02
    /// follow-up): the pair waits at least its `retry_after`.
    OrdinaryBusy(Duration),
    Redemption(Result<ScopedSyncHandle, ScopedInviteRedemptionError>),
    /// ADR 0055 plan slice S25b2: a caller-driven `redeem_join_link`
    /// attempt. Spawned onto this same `outbound_attempts` `JoinSet`, but
    /// its own completion is handled entirely through `join_link_replies`,
    /// never through `in_flight` -- see that map's own doc in `run` for
    /// why a join-link attempt has no key to be keyed by until it
    /// completes.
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

/// ADR 0055 plan slices S37c, S37d and S37f: what one reconcile pass found
/// beside its dials ([`reconcile_targets`]).
#[derive(Default)]
struct PassPlan {
    protected: BTreeSet<SessionKey>,
    /// Cover order is scheduling priority, not an exception to hard budgets.
    preferred: BTreeSet<SessionKey>,
    /// The pass's dials, each room's in preference order.
    targets: Vec<SessionKey>,
    /// The endpoint a directory record hints at for each dial of a Space
    /// being fetched.
    hints: BTreeMap<SessionKey, IrohEndpointId>,
    /// Every Space that needs sync (`space_directory::space_needs_sync`).
    bootstrapping: BTreeSet<RoomId>,
    /// Every Space the account's directory hides.
    hidden: BTreeSet<RoomId>,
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
    #[cfg(test)] initial_candidate_start: Option<AccountId>,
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
    // every change to either below ([`refresh_session_slots_for_rooms`]); its
    // `admitting` half is kept by the accept tasks themselves
    // ([`InboundSlot`]).
    let session_slots: Arc<Mutex<RoomSessionSlots>> =
        Arc::new(Mutex::new(RoomSessionSlots::default()));
    // ADR 0055 plan slice S27: the most recent instant this runtime
    // installed a session with each pair, in either direction -- the
    // candidate order [`reconcile_targets`] prefers before falling back to
    // a random pick among the rest (decision 24: "preferring members
    // it recently completed a session with"). Disconnected history is bounded per room;
    // live pairs keep their preference until their last slot ends.
    let mut recent: BTreeMap<SessionKey, Instant> = BTreeMap::new();

    let retirements = Arc::new(SessionRetirements::default());
    let mut sessions: BTreeMap<SessionSlot, SessionEntry> = BTreeMap::new();
    // Keyed by the spawned task's own id (not the pair it targets) so a
    // panicked attempt -- whose `JoinError` never carries this module's own
    // result -- can still be traced back to the pair it was trying to
    // connect and release that pair for a future attempt, exactly
    // `room_live_session_runtime.rs`'s own `worker_tasks`/`jobs` pattern.
    let mut in_flight: HashMap<tokio::task::Id, SessionKey> = HashMap::new();
    // A redemption task's own reply channel, keyed the same way as
    // `in_flight` (and always inserted alongside it -- see the `RuntimeCommand`
    // arm below): an ordinary reconcile-driven attempt's task id never gets
    // an entry here, so the completion arm's `redemption_replies.remove`
    // naturally returns `None` for one.
    let mut redemption_replies: HashMap<
        tokio::task::Id,
        oneshot::Sender<Result<RoomId, ScopedInviteRedemptionError>>,
    > = HashMap::new();
    // ADR 0055 plan slice S25b2: a `RedeemJoinLink` task's own reply
    // channel, keyed by task id like `redemption_replies` but held
    // separately and never mirrored into `in_flight`: an invite ticket
    // already names its issuer account (so `redeem_invite` can key its
    // attempt before dialing), but a bare join link names only a room and
    // an endpoint -- there is no peer to key by until this exact attempt's
    // own handshake authenticates one. The completion arm below checks this
    // map first, before ever consulting `in_flight`.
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
    // SW-4b: `EnsureDeviceSession` callers, by the task id of the one
    // attempt that dials their device (also in `in_flight`, under the
    // member's key): the device, and each waiter, answered with whether a
    // session with that device is live once the attempt ends.
    let mut device_session_replies: HashMap<
        tokio::task::Id,
        (DeviceId, Vec<oneshot::Sender<bool>>),
    > = HashMap::new();
    let mut retries = RetryBook::default();
    let serving = ServingSessions::default();
    let mut room_work = RoomWork::default();
    let mut covers = CoverCache::default();
    let mut priorities = PriorityRuntime::new(fanout.outbound_target_per_room);
    priorities.set_mobile_background(app.mobile_background());
    let mut outbound_counts = BTreeMap::new();
    let mut completed_tasks = BTreeSet::new();
    let mut runtime_events = app.scoped_room_runtime.runtime_events().subscribe();
    let mut runtime_events_closed = false;
    let mut blocked_snapshot = blocks::blocked_accounts(&app);
    #[cfg(any(test, feature = "scale-lab"))]
    let mut reconcile_work = (0u64, 0u64);
    let mut deferred_rooms = BTreeSet::new();
    let mut deferred_at: Option<Instant> = None;
    // SYNC-ROBUST: the reconcile passes' dial budget (see the module doc's
    // "Reconnect discipline").
    let mut dial_budget = DialBudget::new(fanout.outbound_target_per_room, Instant::now());
    // When each attempt of `in_flight` started, for the dials it holds
    // ([`holding_dials`]).
    let mut dial_started: HashMap<tokio::task::Id, Instant> = HashMap::new();
    let mut visit_attempts: BTreeSet<tokio::task::Id> = BTreeSet::new();
    let mut outbound_attempts: JoinSet<OutboundAttemptOutcome> = JoinSet::new();
    #[cfg(test)]
    let mut outbound_install_pause: Option<OutboundInstallPause> = None;
    #[cfg(test)]
    let candidate_start = initial_candidate_start;
    let mut inbound_accepts: JoinSet<Option<InboundEstablished>> = JoinSet::new();
    let inbound_pool = InboundAcceptPool::default();
    let mut inbound_endpoints = KnownInboundEndpoints::default();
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
    // ADR 0055 plan slice S46f: one decrypt worker per room the sweeps
    // watch, deriving reactions and attachment references in the background
    // with this runtime's device (see `super::derived`).
    let mut decrypt_workers = ScopedDecryptWorkers::new(cancel.clone());
    // ADR 0055 plan slice S34f: the introductions this account's use cases
    // queue, taken by every reconcile pass while this loop runs.
    let introductions = app.scoped_room_runtime.introductions();
    introductions.open(local_account_id);
    // ADR 0055 plan slices S37c and S37d: the account's Space directory is
    // kept, and read again, on the first pass and after the local account's
    // own membership or its account view changed -- a membership counter
    // and the account's state invalidations tell, each only marking the
    // directory due for the next pass, however many arrive. The records
    // this run authored are never authored again. The local account's
    // authority stamp tells when a sibling was paired or revoked, and the
    // authority-change broadcast which peers' devices changed.
    let mut invalidations = app.subscribe_state_invalidations();
    let mut invalidations_closed = false;
    let mut membership = app.scoped_room_runtime.membership_changes().subscribe();
    let mut membership_closed = false;
    let mut authority_changes = app.scoped_room_runtime.authority_changes().subscribe();
    let mut authority_changes_closed = false;
    // P-PRESENCE-SCALE section 5: what the desktop shows sets each Space's
    // outbound target; a change of it takes a pass at once.
    let mut on_screen = app.scoped_room_runtime.viewing().subscribe_on_screen();
    let mut on_screen_closed = false;
    let mut group_call_changes = app.scoped_room_runtime.group_calls().subscribe();
    let mut group_call_changes_closed = false;
    // Accounts whose authority changed since the last pass; `None` for
    // every account, after the broadcast lagged.
    let mut changed_authorities: Option<BTreeSet<AccountId>> = Some(BTreeSet::new());
    let mut directory_due = true;
    let mut directory_authorship_due = true;
    let mut directory_authored: BTreeSet<DirectoryRecordKey> = BTreeSet::new();
    let directory: SharedDirectory = Arc::new(Mutex::new(None));
    // The directory the room book last took its Spaces from: whichever read
    // first sees a change marks the Spaces it changed
    // ([`mark_directory_changes`]).
    let mut booked_directory: Option<Arc<SpaceDirectoryReduction>> = None;
    let mut local_stamp: Option<RoomAccountAuthorityStamp> = None;
    // ADR 0055 plan slice S37f: the Spaces that needed sync on the last
    // pass, the dials to them that failed since one last connected, and
    // what the last pass reported of them.
    let mut bootstrapping: BTreeSet<RoomId> = BTreeSet::new();
    let mut bootstrap_failures: BTreeMap<RoomId, u32> = BTreeMap::new();
    let mut bootstraps: BTreeMap<RoomId, ScopedSyncingState> = BTreeMap::new();

    // Start once; later work is driven by state changes and concrete deadlines.
    let mut reconcile_needed = true;
    // ADR 0055 plan slice S34f: introductions a pass found a dial to the same member in
    // flight for, by that member's key; one whose dial then brings no session is carried
    // into the next pass's introductions, once (`carried_introductions`).
    let mut introductions_awaiting_dial: BTreeSet<SessionKey> = BTreeSet::new();
    let mut carried_introductions: Vec<Introduction> = Vec::new();
    // Only actual spawned introduction attempts are protected after installation. Like the
    // awaiting set, this bookkeeping is bounded by the runtime's in-flight dial slots.
    let mut introduction_attempts: BTreeSet<tokio::task::Id> = BTreeSet::new();
    // ADR 0055 plan slice M11h: when the next session rotation is due, and
    // whether the reconcile pass below runs one.
    let mut rotate_at = None;
    let mut rotation_due = false;
    // B8: how many rotations ran since the routes last changed.
    let mut rotations_quiet = 0_u32;

    loop {
        if reconcile_needed {
            reconcile_needed = false;
            if directory_due {
                directory_due = false;
                inbound_endpoints.invalidate();
                if std::mem::take(&mut directory_authorship_due) {
                    reconcile_directory(
                        &app,
                        &device,
                        local_account_id,
                        &recent,
                        &mut directory_authored,
                        None,
                    );
                }
                refresh_directory(&app, local_account_id, &directory);
                mark_directory_changes(&directory, &mut booked_directory, &mut room_work);
            } else if directory
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
            {
                // No read succeeded yet: every pass reads again until one does.
                refresh_directory(&app, local_account_id, &directory);
                mark_directory_changes(&directory, &mut booked_directory, &mut room_work);
            }
            if room_work.initialized() && !room_work.dirty_rooms().is_empty() {
                let rooms = room_work.dirty_rooms().clone();
                reconcile_directory(
                    &app,
                    &device,
                    local_account_id,
                    &recent,
                    &mut directory_authored,
                    Some(&rooms),
                );
                refresh_directory(&app, local_account_id, &directory);
                // This read may be the first to see a record account sync
                // committed but has not announced yet; its Spaces are marked
                // here, or the announcement finds nothing changed.
                if mark_directory_changes(&directory, &mut booked_directory, &mut room_work) {
                    inbound_endpoints.invalidate();
                }
            }
            let current_directory = directory
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if room_work_is_initial(&room_work) {
                booked_directory.clone_from(&current_directory);
                let mut known = app.store().room_scoped_known_rooms().unwrap_or_default();
                known.extend(
                    current_directory
                        .as_deref()
                        .into_iter()
                        .flat_map(|directory| {
                            directory.entries().iter().map(|entry| entry.room_id)
                        }),
                );
                // Rank 35: the Spaces a words-only restore learned, until they verify.
                known.extend(crate::account_restore::spaces::candidate_rooms(&app));
                for room in &known {
                    priorities.refresh(&app, *room);
                }
                room_work.replace_known(known);
            }
            let mut requested = introductions.take(local_account_id);
            requested.append(&mut carried_introductions);
            for introduction in &requested {
                room_work.mark(introduction.room_id);
            }
            let rotation_room = if rotation_due {
                room_work.next_rotation()
            } else {
                None
            };
            if let Some(room) = rotation_room {
                room_work.mark(room);
            }
            for room in priorities.take_allocation_changes() {
                room_work.mark(room);
            }
            for room in priorities.visit_rooms(&app, &sessions, Instant::now()) {
                room_work.mark(room);
            }
            #[cfg(any(test, feature = "scale-lab"))]
            let dirty_count = room_work.dirty_len();
            let (selected, _audited) = room_work.take_pass(false);
            #[cfg(any(test, feature = "scale-lab"))]
            {
                super::metrics::record_reconcile_work(dirty_count, _audited);
                reconcile_work.0 += dirty_count as u64;
                reconcile_work.1 += _audited as u64;
            }
            let mut active_sessions = take_selected_sessions(&mut sessions, &selected);
            let local_changed =
                note_local_authority_change(&app, local_account_id, &mut local_stamp);
            if local_changed {
                inbound_endpoints.invalidate_authority(local_account_id);
            }
            reap_finished_sessions(
                fanout.outbound_target_per_room.saturating_mul(4),
                &mut priorities,
                local_account_id,
                device.device_id(),
                &mut active_sessions,
                &mut retries,
                &mut recent,
                &mut completed_tasks,
            )
            .await;
            stop_removed_member_sessions(&app, local_account_id, &mut active_sessions).await;
            // Plan slice S40: no device of a blocked account keeps a
            // session, and none is dialed below.
            let blocked = blocks::blocked_accounts(&app);
            stop_blocked_member_sessions(
                local_account_id,
                &blocked,
                &mut active_sessions,
                &mut recent,
            )
            .await;
            stop_hidden_space_sessions(
                &app,
                local_account_id,
                current_directory.as_deref(),
                &mut active_sessions,
            )
            .await;
            stop_off_screen_excess_sessions(
                &app,
                local_account_id,
                fanout.outbound_target_per_room,
                &priorities,
                &mut active_sessions,
                &mut covers,
                &serving,
            )
            .await;
            // ADR 0055 plan slice S37d: a device a changed authority holds
            // inactive -- revoked -- keeps no session.
            let changed = changed_authorities.replace(BTreeSet::new());
            stop_inactive_device_sessions(
                &app,
                local_account_id,
                local_changed,
                changed.as_ref(),
                &mut active_sessions,
            )
            .await;
            stop_unproductive_sibling_sessions(
                &app,
                local_account_id,
                current_directory.as_deref(),
                &mut active_sessions,
                &mut retries,
                Instant::now(),
            )
            .await;
            let mut in_flight_keys: BTreeSet<SessionKey> = in_flight.values().copied().collect();
            // ADR 0055 plan slice M11h: a rotation's dial goes first, and
            // the rest of this pass counts it as in flight. SYNC-ROBUST: a
            // rotation waits for a dial token before it closes anything.
            let now = Instant::now();
            let holding = holding_dials(now, dial_started.values());
            let rotating = rotation_due
                && !priorities.is_mobile_background()
                && dial_budget.allows(now, holding);
            let mut targets = if rotating {
                rotation_due = false;
                rotate_sessions(
                    &app,
                    local_account_id,
                    &blocked,
                    &mut active_sessions,
                    &mut recent,
                    &in_flight_keys,
                    &retries,
                    fanout.outbound_target_per_room,
                    Instant::now(),
                    &mut covers,
                    rotation_room,
                    &serving,
                )
                .await
            } else {
                Vec::new()
            };
            in_flight_keys.extend(targets.iter().copied());
            let session_keys: BTreeSet<SessionKey> = active_sessions.keys().map(slot_key).collect();
            // ADR 0055 plan slice S34f: then the introductions this
            // account's own operations asked for, counted as in flight too.

            #[cfg(test)]
            introductions.note_introduced(&requested, local_account_id, &session_keys);
            let dialing: BTreeSet<SessionKey> = in_flight.values().copied().collect();
            introductions_awaiting_dial.extend(introductions_found_dialing(
                &requested,
                local_account_id,
                &blocked,
                &session_keys,
                &dialing,
            ));
            let introduced = introduction_dials(
                requested,
                local_account_id,
                &blocked,
                &session_keys,
                &in_flight_keys,
            );
            in_flight_keys.extend(introduced.iter().copied());
            let introduced_keys: BTreeSet<SessionKey> = introduced.iter().copied().collect();
            targets.extend(introduced);
            let outbound_session_keys: BTreeSet<SessionKey> = active_sessions
                .iter()
                .filter(|(_, entry)| entry.outbound)
                .map(|(slot, _)| slot_key(slot))
                .collect();
            update_outbound_counts(&active_sessions, &selected, &mut outbound_counts);
            let mut plan = reconcile_targets_with_budget(
                &app,
                local_account_id,
                (device.device_id(), device.generation()),
                &blocked,
                current_directory.as_deref(),
                &session_keys,
                &outbound_session_keys,
                &in_flight_keys,
                &retries,
                &recent,
                fanout.outbound_target_per_room,
                Some(&priorities),
                Instant::now(),
                &selected,
                &outbound_counts,
                &mut covers,
                #[cfg(test)]
                candidate_start,
            );
            // A Space this device just joined and holds nothing of yet redials the device it
            // joined through until its history comes (`note_joining`).
            joining_dials(
                &app,
                &session_keys,
                &in_flight_keys,
                &retries,
                Instant::now(),
                &mut plan,
            );
            priorities.reconcile_maintenance_handles(
                &app,
                &mut sessions,
                &mut active_sessions,
                &in_flight,
                &visit_attempts,
                &retirements.visiting(),
                Instant::now(),
            );
            let mut maintenance_busy = in_flight_keys.clone();
            maintenance_busy.extend(plan.targets.iter().copied());
            plan.targets.extend(priorities.maintenance_candidates(
                &app,
                local_account_id,
                &blocked,
                &selected,
                &sessions,
                &active_sessions,
                &maintenance_busy,
                &retries,
                Instant::now(),
            ));
            targets.extend(plan.targets.iter().copied());
            priorities.observe(&active_sessions, &selected, priorities.on_screen(&app));
            priorities
                .preempt_for_mentions(&mut sessions, &mut active_sessions, &serving)
                .await;
            let mut protected = plan.protected.clone();
            protected.extend(introduced_keys.iter().copied());
            let actual_in_flight: BTreeSet<_> = in_flight.values().copied().collect();
            targets = priorities.filter_targets(
                &app,
                targets,
                &protected,
                &plan.preferred,
                &sessions,
                &active_sessions,
                &actual_in_flight,
            );
            // ADR 0055 plan slice M11d: a dial takes a slot under the
            // room's session cap before it starts, counted from the reap
            // just done, exactly as an inbound member's admission does.
            refresh_session_slots_for_rooms(
                &active_sessions,
                &in_flight,
                &session_slots,
                &selected,
            );
            let targets = session_slots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take_dial_slots(targets, fanout.inbound_limit_per_room);
            // SYNC-ROBUST: each dial takes a token of the node's dial
            // budget, sized to every room it dials in; what it has no token
            // for waits for a later pass. An introduction, asked for once,
            // skips it as a targeted dial does.
            dial_budget.fit(
                fanout
                    .outbound_target_per_room
                    .saturating_mul(room_work.known_len()),
            );
            for key in targets {
                let budgeted = !introduced_keys.contains(&key);
                let now = Instant::now();
                let holding = holding_dials(now, dial_started.values());
                if retirements.full() || (budgeted && !dial_budget.take(now, holding)) {
                    #[cfg(any(test, feature = "scale-lab"))]
                    super::metrics::record_session_event(
                        super::metrics::SessionEvent::DialDeferred,
                    );
                    deferred_rooms.insert(key.0);
                    if !retirements.full() {
                        let at = dial_budget.next_credit(now, dial_started.values());
                        deferred_at = Some(deferred_at.map_or(at, |old| old.min(at)));
                    }
                    continue;
                }
                let abort_handle = outbound_attempts.spawn(ordinary_attempt_outcome(
                    Arc::clone(&app),
                    Arc::clone(&dialer),
                    Arc::clone(&device),
                    local_account_id,
                    key,
                    plan.hints
                        .get(&key)
                        .copied()
                        .map_or(DialToward::AnyDevice, DialToward::Hint),
                    #[cfg(test)]
                    outbound_install_pause.take(),
                ));
                in_flight.insert(abort_handle.id(), key);
                if introduced_keys.contains(&key) {
                    introduction_attempts.insert(abort_handle.id());
                }
                if priorities
                    .allocation(&app, key.0)
                    .is_some_and(|allocation| allocation.visit_only)
                    || priorities.is_maintenance_target(key)
                {
                    visit_attempts.insert(abort_handle.id());
                    if !priorities.note_maintenance_started(key) {
                        priorities.note_visit_started(key.0, now);
                    }
                }
                dial_started.insert(abort_handle.id(), now);
                #[cfg(any(test, feature = "scale-lab"))]
                super::metrics::record_session_event(super::metrics::SessionEvent::Dialed);
            }
            refresh_session_slots_for_rooms(
                &active_sessions,
                &in_flight,
                &session_slots,
                &selected,
            );
            // ADR 0055 plan slice S37c: nothing is swept in a hidden Space.
            recent.retain(|(room, _), _| !plan.hidden.contains(room));
            sweeps.unwatch(plan.hidden.iter().copied());
            decrypt_workers.unwatch(plan.hidden.iter().copied());
            let rooms = active_sessions
                .keys()
                .map(|slot| slot.0)
                .chain(in_flight.values().map(|key| key.0));
            let watched: Vec<RoomId> = rooms
                .filter(|room_id| !plan.hidden.contains(room_id))
                .collect();
            sweeps.watch(&app, &device, watched.iter().copied());
            decrypt_workers.watch(&app, &device, watched);
            for room in &selected {
                bootstrapping.remove(room);
            }
            bootstrapping.extend(plan.bootstrapping);
            update_outbound_counts(&active_sessions, &selected, &mut outbound_counts);
            sessions.append(&mut active_sessions);
            priorities.observe(&sessions, &selected, priorities.on_screen(&app));
            for room in priorities
                .maintain_budget(&app, &mut sessions, &mut covers, &serving)
                .await
            {
                room_work.mark(room);
            }
            for room in &selected {
                if !bootstrapping.contains(room) {
                    bootstrap_failures.remove(room);
                }
            }
            report_bootstraps(
                &app,
                local_account_id,
                &bootstrapping,
                &bootstrap_failures,
                &sessions,
                &in_flight,
                &mut bootstraps,
                &selected,
            );
        }

        inbound_endpoints.refresh(&app, local_account_id, &directory);
        // R-NET-1: the members' devices keep their handshake budget.
        // S5: the router's member group is replaced once at start; B12: only
        // what changed after that, never the whole set again.
        inbound_endpoints.sync_known_peers(app.scoped_room_runtime.known_peers());

        if sessions.values().all(|entry| entry.handle.is_finished()) {
            rotate_at = None;
        } else if rotate_at.is_none() {
            rotate_at = Some(Instant::now() + rotation_delay(rotations_quiet));
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            retired = retirements.completed(), if retirements.len() > 0 => {
                if let Some((Some(key), clean)) = retired { priorities.note_visit_end(key, clean, Instant::now()); }
                for room in &deferred_rooms { room_work.mark(*room); }
                reconcile_needed = true;
            }
            // ADR 0055 plan slices S37c and S37d: the local account's own
            // membership changed -- the directory is due on the next pass.
            // A closed counter only disables this arm, which would otherwise
            // be ready on every pass.
            changed = membership.changed(), if !membership_closed => {
                match changed {
                    Ok(()) => {
                        directory_due = true;
                        inbound_endpoints.invalidate();
                        reconcile_needed = true;
                    }
                    Err(_) => membership_closed = true,
                }
            }
            // P-PRESENCE-SCALE section 5: what is on screen changed -- each
            // Space's outbound target with it.
            changed = group_call_changes.changed(), if !group_call_changes_closed => {
                match changed {
                    Ok(()) => {
                        for room in app.scoped_room_runtime.group_calls().take_dirty() {
                            priorities.refresh(&app, room);
                            room_work.mark(room);
                            let _ = app.publish_state_invalidation(local_account_id, [StateInvalidationScope::Space { room_id: room }]);
                        }
                        reconcile_needed = true;
                    },
                    Err(_) => group_call_changes_closed = true,
                }
            }
            changed = on_screen.changed(), if !on_screen_closed => {
                match changed {
                    Ok(()) => reconcile_needed = true,
                    Err(_) => on_screen_closed = true,
                }
            }
            // ADR 0055 plan slices S37c and S37d: the local account's
            // account view changed -- a directory record synced from a
            // sibling among what may have -- so the directory is due on the
            // next pass. A burst takes one pass; a lagging receiver cannot
            // tell what it missed, so it marks the directory due too; a
            // closed one only disables this arm. Plan slice S40: the same
            // change may be a block, whose sessions end here and now.
            received = invalidations.recv(), if !invalidations_closed => {
                let mut blocks_changed = false;
                let mut received = Some(received);
                while let Some(next) = received.take() {
                    match next {
                        Ok(event) => {
                            let account_view_changed = event.account_id == local_account_id && event.scopes.as_slice().iter().any(|scope| matches!(scope,StateInvalidationScope::SpaceList|StateInvalidationScope::AccountProjection));
                            directory_due |= account_view_changed;
                            reconcile_needed |= account_view_changed;
                            let relevant = blocks::changes_blocks(&event, local_account_id);
                            directory_due |= relevant;
                            blocks_changed |= relevant;
                            if event.account_id == local_account_id
                                && (relevant || event.scopes.as_slice().iter().any(|scope| {
                                    matches!(scope,
                                        StateInvalidationScope::SpaceList
                                            | StateInvalidationScope::Space { .. }
                                            | StateInvalidationScope::SpaceMember { .. }
                                            | StateInvalidationScope::NetworkRoutes)
                                }))
                            {
                                let routes_changed = event.scopes.as_slice()
                                    .contains(&StateInvalidationScope::NetworkRoutes);
                                if routes_changed {
                                    // Contact/bootstrap refreshes announce root-authority changes
                                    // through the account routes as well as the room broadcast.
                                    inbound_endpoints.invalidate_all();
                                    // B8: a route change may be a split healing; rotation
                                    // starts over at its shortest period.
                                    note_rotation_traffic(&mut rotations_quiet, &mut rotate_at);
                                    // Accepted route updates wake only previously failed rooms.
                                    // Successful and unrelated rooms keep the separate audit cadence.
                                    for room in retries.route_changed_rooms(){room_work.mark(room);}
                                } else {
                                    // SP-09: a membership change diffs its room alone; only a
                                    // directory change rebuilds the whole book.
                                    inbound_endpoints.note_scopes(event.scopes.as_slice());
                                }
                                // Message/unread/profile Space invalidations refresh only the
                                // admission cache; normal session planning keeps its 1 Hz cadence.
                                reconcile_needed |= relevant || routes_changed;
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            directory_due = true;
                            blocks_changed = true;
                            room_work.audit_after_lag();
                            inbound_endpoints.invalidate_all();
                            reconcile_needed = true;
                        }
                        Err(RecvError::Closed) => {
                            invalidations_closed = true;
                            break;
                        }
                    }
                    received = match invalidations.try_recv() {
                        Ok(event) => Some(Ok(event)),
                        Err(TryRecvError::Empty) => None,
                        Err(TryRecvError::Lagged(skipped)) => Some(Err(RecvError::Lagged(skipped))),
                        Err(TryRecvError::Closed) => Some(Err(RecvError::Closed)),
                    };
                }
                if blocks_changed {
                    let blocked = blocks::blocked_accounts(&app);
                    if *blocked != *blocked_snapshot {
                    blocked_snapshot=Arc::clone(&blocked);
                    let affected:BTreeSet<_>=sessions.keys().map(|slot|slot.0).collect();
                    stop_blocked_member_sessions(
                        local_account_id,
                        &blocked,
                        &mut sessions,
                        &mut recent,
                    )
                    .await;
                    refresh_session_slots_for_rooms(&sessions, &in_flight, &session_slots,&affected);
                    update_outbound_counts(&sessions,&affected,&mut outbound_counts);
                    for room in affected {room_work.mark(room);}
                    room_work.audit_after_lag();
                    }
                }
            }
            // ADR 0055 plan slice S37d: an account's authority changed; the
            // next pass checks its sessions' devices. A lagging receiver
            // checks every session's; a closed one only disables this arm.
            changed = authority_changes.recv(), if !authority_changes_closed => {
                match changed {
                    Ok(account_id) => {
                        inbound_endpoints.invalidate_authority(account_id);
                        reconcile_needed = true;
                        let affected: BTreeSet<_> = sessions.iter().filter(|(slot,_)| account_id == local_account_id || slot.1.member() == Some(account_id)).map(|(slot,_)|slot.0).collect();
                        for room in retries.rearm(|key| account_id == local_account_id || key.1.member() == Some(account_id)) { room_work.mark(room); }
                        let changed = BTreeSet::from([account_id]);
                        stop_inactive_device_sessions(&app,local_account_id,account_id == local_account_id,Some(&changed),&mut sessions).await;
                        refresh_session_slots_for_rooms(&sessions,&in_flight,&session_slots,&affected);
                        update_outbound_counts(&sessions,&affected,&mut outbound_counts);
                        for room in affected {room_work.mark(room);}
                        if account_id == local_account_id { covers.clear(); room_work.audit_after_lag(); }
                        if let Some(accounts) = changed_authorities.as_mut() { accounts.insert(account_id); }
                    }
                    Err(RecvError::Lagged(_)) => {
                        changed_authorities = None;
                        let affected: BTreeSet<_> = sessions.keys().map(|slot|slot.0).collect();
                        stop_inactive_device_sessions(&app,local_account_id,true,None,&mut sessions).await;
                        refresh_session_slots_for_rooms(&sessions,&in_flight,&session_slots,&affected);
                        update_outbound_counts(&sessions,&affected,&mut outbound_counts);
                        room_work.audit_after_lag(); covers.clear();
                        inbound_endpoints.invalidate_all();
                        reconcile_needed = true;
                    }
                    Err(RecvError::Closed) => authority_changes_closed = true,
                }
            }
            completed = inbound_accepts.join_next(), if !inbound_accepts.is_empty() => {
                if let Some(Ok(Some(established))) = completed {
                    let InboundEstablished {
                        room_id,
                        peer_account_id,
                        handle,
                        slot,
                        evict,
                    } = established;
                    let peer =
                        SessionPeer::of(peer_account_id, handle.peer_device_id(), local_account_id);
                    let key = (room_id, peer);
                    room_work.mark(room_id);reconcile_needed=true;
                    install_session(
                        &retirements,
                        fanout.outbound_target_per_room.saturating_mul(4),
                        &mut sessions,
                        &mut recent,
                        local_account_id,
                        device.device_id(),
                        key,
                        handle,
                        false,
                    )
                    .await;
                    note_rotation_traffic(&mut rotations_quiet, &mut rotate_at);
                    retries.note_connected(key);
                    super::attachment_retries::holder_linked(&app, room_id, peer_account_id);
                    bootstrap_failures.remove(&room_id);
                    // SW-18: in a full room this session took an extra
                    // device's place, whose session ends now -- unless it
                    // came to serve or fetch content since the admission,
                    // which it then finishes, the room holding one more
                    // session until it ends.
                    let now = Instant::now();
                    let victim_in_use = evict.is_some_and(|victim| {
                        session_busy(&serving, victim, sessions.get(&victim), now)
                    });
                    if victim_in_use {
                        tracing::info!(
                            account = ?local_account_id,
                            room = ?room_id,
                            peer = ?evict.map(|victim| victim.1),
                            reason = "extra_device_in_use",
                            "scoped session runtime: an extra device's session serves or fetches \
                             content; it keeps its place until that ends"
                        );
                    } else if let Some(victim) = evict
                        && let Some(entry) = sessions.remove(&victim)
                    {
                        tracing::info!(
                            account = ?local_account_id,
                            room = ?victim.0,
                            peer = ?victim.1,
                            reason = "extra_device",
                            "scoped session runtime: a full room gives an extra device's place \
                             to a member's device; ending its session"
                        );
                        entry.handle.retire(false, None);
                    }
                    // `tracked` counts the session from this refresh on, so
                    // only now may its admission slot go: releasing it first
                    // would leave a moment where neither counts it.
                    refresh_session_slots_for_rooms(&sessions, &in_flight, &session_slots, &BTreeSet::from([room_id]));
                    update_outbound_counts(&sessions, &BTreeSet::from([room_id]), &mut outbound_counts);
                    drop(slot);
                }
            }
            completed = outbound_attempts.join_next_with_id(), if !outbound_attempts.is_empty() => {
                if let Some(outcome) = completed {
                    let (task_id, attempt) = match outcome {
                        Ok((task_id, attempt)) => (task_id, Some(attempt)),
                        Err(join_error) => (join_error.id(), None),
                    };
                    let mut completed_room = in_flight.get(&task_id).map(|key| key.0);
                    let dial_started_at = dial_started.remove(&task_id);
                    let visit_attempt = visit_attempts.remove(&task_id);
                    let hidden_directory = directory
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    // ADR 0055 plan slice S25b2: checked first, and
                    // exclusive of the `in_flight`-keyed branch below -- a
                    // `RedeemJoinLink` task's id is only ever registered
                    // here, never in `in_flight` (see `join_link_replies`'
                    // own doc), so at most one of the two `if let`s below
                    // ever matches for a given completion.
                    if let Some(reply) = join_link_replies.remove(&task_id) {
                        match attempt {
                            Some(OutboundAttemptOutcome::JoinLinkRedemption(Ok(outcome))) => {
                                let room_id = outcome.room_id;
                                completed_room = Some(room_id);
                                room_work.mark(room_id); reconcile_needed = true;
                                let resolved = match outcome.handle {
                                    Some(handle) => {
                                        let peer = SessionPeer::of(
                                            outcome.peer_account_id,
                                            handle.peer_device_id(),
                                            local_account_id,
                                        );
                                        let key = (room_id, peer);
                                        install_session(
                                            &retirements,
                                            fanout.outbound_target_per_room.saturating_mul(4),
                                            &mut sessions,
                                            &mut recent,
                                            local_account_id,
                                            device.device_id(),
                                            key,
                                            handle,
                                            true,
                                        )
                                        .await;
                                        note_rotation_traffic(&mut rotations_quiet,&mut rotate_at);
                                        retries.note_connected(key);
                                        ScopedJoinLinkRedemption::Joined(room_id)
                                    }
                                    None => ScopedJoinLinkRedemption::RequestPending(room_id),
                                };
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
                            // A RedeemJoinLink task always produces JoinLinkRedemption.
                            // A panic drops the reply, so the caller sees RuntimeShuttingDown.
                            Some(_) | None => {}
                        }
                    } else if let Some(key) = in_flight.remove(&task_id) {
                        room_work.mark(key.0);reconcile_needed=true;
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
                        // SW-4b: a device-targeted dial says nothing of the
                        // member's other devices, so its failure starts no
                        // retry clock for the member.
                        let device_waiters = device_session_replies.remove(&task_id);
                        match attempt {
                            Some(OutboundAttemptOutcome::Ordinary(Some(handle))) => {
                                // ADR 0055 plan slice S37c: a Space the
                                // directory came to hide while the dial ran
                                // takes no session.
                                let room_id = key.0;
                                let hidden = hidden_directory.as_deref().is_some_and(|directory| {
                                    space_hidden_here(&app, local_account_id, room_id, directory)
                                });
                                if hidden {
                                    if visit_attempt { priorities.note_visit_end(key, false, Instant::now()); }
                                    tracing::info!(
                                        account = ?local_account_id,
                                        room = ?room_id,
                                        peer = ?key.1,
                                        reason = "space_hidden",
                                        "scoped session runtime: ending a session a dial just \
                                         established; the account's directory hides the Space"
                                    );
                                    retirements.retire(handle, false, None);
                                } else {
                                    let reached = handle.peer_device_id();
                                    install_session(
                                        &retirements,
                                        fanout.outbound_target_per_room.saturating_mul(4),
                                        &mut sessions,
                                        &mut recent,
                                        local_account_id,
                                        device.device_id(),
                                        key,
                                        handle,
                                        true,
                                    )
                                    .await;
                                    note_rotation_traffic(&mut rotations_quiet,&mut rotate_at);
                                    if visit_attempt
                                        && !adopt_canonical_visit(&mut sessions, key, Some(reached), dial_started_at)
                                    {
                                        priorities.note_visit_end(key, false, Instant::now());
                                    }
                                    let failed_attempts = retries
                                        .get(&key)
                                        .map_or(0, |retry| retry.attempts);
                                    log_sibling_reconnected(
                                        local_account_id,
                                        key,
                                        failed_attempts,
                                    );
                                    retries.note_connected(key);
                                    if let Some(peer) = key.1.member() {
                                        super::attachment_retries::holder_linked(&app, room_id, peer);
                                    }
                                    bootstrap_failures.remove(&room_id);
                                }
                            }
                            Some(
                                failed @ (OutboundAttemptOutcome::Ordinary(None)
                                | OutboundAttemptOutcome::OrdinaryPeerLacksProtocol(_)
                                | OutboundAttemptOutcome::OrdinaryBusy(_)),
                            ) => {
                                if visit_attempt && !adopt_canonical_visit(&mut sessions, key, None, dial_started_at) { priorities.note_visit_end(key, false, Instant::now()); }
                                #[cfg(any(test, feature = "scale-lab"))]
                                super::metrics::record_session_event(
                                    super::metrics::SessionEvent::DialFailed,
                                );
                                let floor = match failed {
                                    OutboundAttemptOutcome::OrdinaryPeerLacksProtocol(block)
                                    | OutboundAttemptOutcome::OrdinaryBusy(block) => Some(block),
                                    _ => None,
                                };
                                if device_waiters.is_none() {
                                    let failed_attempts = retries
                                        .get(&key)
                                        .map_or(0, |retry| retry.attempts);
                                    log_sibling_dial_failure(
                                        local_account_id,
                                        key,
                                        failed_attempts,
                                        floor,
                                    );
                                    schedule_retry(&mut retries, key, Instant::now(), floor);
                                    if bootstrapping.contains(&key.0) {
                                        let failures = bootstrap_failures.entry(key.0).or_insert(0);
                                        *failures += 1;
                                        // SW-14: why a Space known only from
                                        // the directory stays unreachable. A
                                        // sibling's own per-window line covers
                                        // its failures.
                                        if !key.1.is_sibling() {
                                            tracing::info!(
                                                account = ?local_account_id,
                                                room = ?key.0,
                                                peer = ?key.1,
                                                failures = *failures,
                                                ?floor,
                                                "scoped session runtime: a dial for a Space this \
                                                 device still needs failed"
                                            );
                                        }
                                    }
                                }
                            }
                            Some(OutboundAttemptOutcome::Redemption(Ok(handle))) => {
                                refresh_directory(&app, local_account_id, &directory);
                                let issuer = key.1.member().unwrap_or(local_account_id);
                                let peer = SessionPeer::of(
                                    issuer,
                                    handle.peer_device_id(),
                                    local_account_id,
                                );
                                let installed = (key.0, peer);
                                install_session(
                                    &retirements,
                                    fanout.outbound_target_per_room.saturating_mul(4),
                                    &mut sessions,
                                    &mut recent,
                                    local_account_id,
                                    device.device_id(),
                                    installed,
                                    handle,
                                    true,
                                )
                                .await;
                                note_rotation_traffic(&mut rotations_quiet,&mut rotate_at);
                                retries.note_connected(installed);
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
                                if visit_attempt && !adopt_canonical_visit(&mut sessions, key, None, dial_started_at) { priorities.note_visit_end(key, false, Instant::now()); }
                                if redemption_reply.is_none() && device_waiters.is_none() {
                                    schedule_retry(&mut retries, key, Instant::now(), None);
                                }
                            }
                        }
                        // ADR 0055 plan slice S34f: an introduction that found this dial in
                        // flight is not lost with it: when it brought no session, the member
                        // is introduced again on the next pass.
                        let awaited_introduction = introductions_awaiting_dial.remove(&key);
                        let introduced_attempt = introduction_attempts.remove(&task_id);
                        if (awaited_introduction || introduced_attempt)
                            && live_session(&sessions, key).is_some()
                        {
                            // Introductions dial past the ordinary outbound target. Give the
                            // initial channel exchange the existing bounded service grace so
                            // the very next pass cannot prune the newly installed session.
                            serving.hold(key, Instant::now());
                        }
                        if awaited_introduction
                            && live_session(&sessions, key).is_none()
                            && let Some(account) = key.1.member()
                        {
                            carried_introductions.push(Introduction {
                                room_id: key.0,
                                accounts: vec![account],
                            });
                        }
                        if !ensure_session_waiters.is_empty() {
                            let live = live_session(&sessions, key).is_some() && serving.hold(key,Instant::now());
                            for waiter in ensure_session_waiters {
                                let _ = waiter.send(live);
                            }
                        }
                        if let Some((device_id, waiters)) = device_waiters {
                            let live = sessions
                                .get(&(key.0, key.1, device_id))
                                .is_some_and(|entry| !entry.handle.is_finished())
                                && serving.hold_device((key.0, key.1, device_id), Instant::now());
                            for waiter in waiters {
                                let _ = waiter.send(live);
                            }
                        }
                    }
                    if let Some(room) = completed_room {
                        let rooms = BTreeSet::from([room]);
                        refresh_session_slots_for_rooms(&sessions, &in_flight, &session_slots, &rooms);
                        update_outbound_counts(&sessions, &rooms, &mut outbound_counts);
                    }
                }
            }
            () = std::future::ready(()), if room_work.has_pending() => { reconcile_needed=true; }
            received=runtime_events.recv(),if !runtime_events_closed=>{
                match received {
                    Ok(super::registry::ScopedRuntimeEvent::PushWake)=>{priorities.push_wake();room_work.audit_after_lag();retries.rearm(|_|true);reconcile_needed=true;},
                    Ok(super::registry::ScopedRuntimeEvent::Room(room))=>{priorities.refresh(&app,room);room_work.mark(room);reconcile_needed=true;}
                    Ok(super::registry::ScopedRuntimeEvent::Priority(room))=>{priorities.refresh(&app,room);room_work.mark(room);reconcile_needed=true;},
                    Ok(super::registry::ScopedRuntimeEvent::Activity(room))=>{note_rotation_traffic(&mut rotations_quiet,&mut rotate_at);priorities.activity(&app,room);room_work.mark(room);reconcile_needed=true;},
                    Ok(super::registry::ScopedRuntimeEvent::Authored(room))=>{if retries.rearm_after_post(room,Instant::now()){room_work.mark(room);}reconcile_needed=true;},
                    Ok(super::registry::ScopedRuntimeEvent::MentionNotice{room_id,channel_id,operation_id})=>{priorities.notice(&app,room_id,channel_id,operation_id);room_work.mark(room_id);reconcile_needed=true;},
                    Ok(super::registry::ScopedRuntimeEvent::Viewing{before,after,first_told})=>{if let Some(room)=after{priorities.activity(&app,room);retries.rearm(|key|key.0==room);}priorities.record_plan(&app);for room in before.into_iter().chain(after){room_work.mark(room);}if first_told{room_work.audit_after_lag();}reconcile_needed=true;}
                    Ok(super::registry::ScopedRuntimeEvent::MobileBackground)=>{priorities.set_mobile_background(app.mobile_background());priorities.record_plan(&app);room_work.mark_all();reconcile_needed=true;}
                    Ok(super::registry::ScopedRuntimeEvent::SessionFinished{room_id,task_id})=>{if completed_tasks.len()>=512{completed_tasks.pop_first();}completed_tasks.insert(task_id);room_work.mark(room_id);reconcile_needed=true;}
                    Err(RecvError::Lagged(_))=>{room_work.audit_after_lag();covers.clear();reconcile_needed=true;}
                    Err(RecvError::Closed)=>runtime_events_closed=true,
                }
            }
            ()=serving.changed()=>{},
            ()=retry_due(serving.next_due())=>{for room in serving.take_due(Instant::now()){room_work.mark(room);}reconcile_needed=true;},
            ()=retry_due(priorities.next_due())=>priorities.expire(&app),
            ()=retry_due(retries.next_due())=>{let(rooms,overflow)=retries.take_due(Instant::now());for room in rooms{room_work.mark(room);}if overflow{room_work.audit_after_lag();}reconcile_needed=true;}
            ()=retry_due(deferred_at)=>{deferred_at=None;for room in std::mem::take(&mut deferred_rooms){room_work.mark(room);}reconcile_needed=true;}
            maybe_command = commands.recv(), if !commands_closed => {
                match maybe_command {
                    Some(RuntimeCommand::AcquireServiceDemand{key,reply})=>{
                        let lifetime=SCOPED_SESSION_ESTABLISH_DEADLINE+sync::SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT+Duration::from_secs(5);
                        let demand=if key.1.member().is_some_and(|peer|peer!=local_account_id&&!blocks::is_blocked(&app,peer)){serving.pin_for(key,Instant::now(),lifetime).map(|_pin|ScopedSessionServiceDemand{_pin})}else{None};let _=reply.send(demand);
                    }
                    #[cfg(any(test,feature="scale-lab"))]
                    Some(RuntimeCommand::BudgetSnapshot{probe,reply})=>{let _=reply.send(priorities.snapshot(&app,fanout.outbound_target_per_room,&sessions,&in_flight,probe));}
                    #[cfg(any(test,feature="scale-lab"))]
                    Some(RuntimeCommand::MirrorPriority{room,mirrored,reply})=>{priorities.mirror(&app,room,mirrored);let _=reply.send(());}
                    #[cfg(test)]
                    Some(RuntimeCommand::PauseOutboundInstall{pause})=>outbound_install_pause=Some(pause),
                    #[cfg(test)]
                    Some(RuntimeCommand::OpeningDiagnostics { room, reply }) => {
                        let (first,last)=room_session_bounds(room);
                        let details=sessions.range(first..=last).take(8).map(|(slot,entry)| format!("peer={:?} outbound={} visit={} age={:?} {}",slot.1,entry.outbound,entry.visit,entry.established.elapsed(),entry.handle.opening_debug_for_test())).collect();
                        let _=reply.send(details);
                    }
                    #[cfg(test)]
                    Some(RuntimeCommand::InstalledSessionCount{room,reply})=>{let(first,last)=room_session_bounds(room);let _=reply.send(sessions.range(first..=last).count());}
                    #[cfg(any(test,feature="scale-lab"))]
                    Some(RuntimeCommand::ReconcileWork {reset,reply}) => {
                        let _=reply.send(reconcile_work);if reset {reconcile_work=(0,0);}
                    }
                    Some(RuntimeCommand::RedeemInvite { ticket, transfer, reply, reservation, cancel }) => {
                        let issuer = invite_issuer_account_id(&ticket);
                        // Plan slice S40: a blocked issuer is never dialed.
                        if blocks::is_blocked(&app, issuer) {
                            let _ = reply.send(Err(ScopedInviteRedemptionError::IssuerBlocked));
                            continue;
                        }
                        let key = (ticket.room_id, SessionPeer::Member(issuer));
                        let redeem_app = Arc::clone(&app);
                        let redeem_dialer = Arc::clone(&dialer);
                        let redeem_device = Arc::clone(&device);
                        let abort_handle = outbound_attempts.spawn(async move {
                            let _slot = reservation;
                            tokio::select! { biased;
                                _ = cancel.cancelled() => OutboundAttemptOutcome::Redemption(Err(ScopedInviteRedemptionError::RuntimeShuttingDown)),
                                result = redemption_attempt_outcome(redeem_app, redeem_dialer, redeem_device, ticket, transfer) => result,
                            }
                        });
                        in_flight.insert(abort_handle.id(), key);
                        dial_started.insert(abort_handle.id(), Instant::now());
                        redemption_replies.insert(abort_handle.id(), reply);
                        refresh_session_slots_for_rooms(&sessions, &in_flight, &session_slots, &BTreeSet::from([key.0]));
                        #[cfg(any(test, feature = "scale-lab"))]
                        super::metrics::record_session_event(
                            super::metrics::SessionEvent::Dialed,
                        );
                    }
                    Some(RuntimeCommand::RedeemJoinLink {
                        request,
                        reply,
                        reservation,
                        cancel,
                    }) => {
                        let redeem_app = Arc::clone(&app);
                        let redeem_dialer = Arc::clone(&dialer);
                        let redeem_device = Arc::clone(&device);
                        let abort_handle = outbound_attempts.spawn(async move {
                            let _slot = reservation;
                            tokio::select! { biased;
                                _ = cancel.cancelled() => OutboundAttemptOutcome::JoinLinkRedemption(Err(ScopedJoinLinkRedemptionError::RuntimeShuttingDown)),
                                result = run_join_link_redemption_attempt(redeem_app, redeem_dialer, redeem_device, request) => OutboundAttemptOutcome::JoinLinkRedemption(result),
                            }
                        });
                        join_link_replies.insert(abort_handle.id(), reply);
                    }
                    Some(RuntimeCommand::RequestAttachmentPermit {
                        room_id,
                        peer,
                        device_id,
                        origin_operation_id,
                        chunk_ranges,
                        reply,
                    }) => {
                        let key = (room_id, peer);
                        let live = match device_id {
                            Some(device_id) => sessions
                                .get(&(room_id, peer, device_id))
                                .filter(|entry| !entry.handle.is_finished()),
                            None => live_session(&sessions, key),
                        };
                        match live {
                            Some(entry) => {
                                // SW-18: a permit asked of one device holds
                                // that device's session alone.
                                let lease = match device_id {
                                    Some(device_id) => serving.pin_device((room_id, peer, device_id), Instant::now()),
                                    None => serving.pin(key, Instant::now()),
                                };
                                let Some(lease)=lease else{let _=reply.send(Err(ScopedAttachmentPermitRequestError::TooManyOutstanding));continue;};
                                let requester = entry.handle.attachment_permit_requester();
                                permit_request_tasks.spawn(async move {
                                    let _lease=lease;
                                    let result=tokio::time::timeout(sync::SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT,requester.request(origin_operation_id,chunk_ranges)).await.unwrap_or(Err(ScopedAttachmentPermitRequestError::TimedOut));
                                    let _ = reply.send(result);
                                });
                            }
                            None => {
                                let _ = reply.send(Err(
                                    ScopedAttachmentPermitRequestError::NoLiveSession,
                                ));
                            }
                        }
                    }
                    Some(RuntimeCommand::RequestMemberInvite {
                        room_id,
                        peer_account_id,
                        reply,
                    }) => {
                        let key = (room_id, SessionPeer::Member(peer_account_id));
                        match live_session(&sessions, key) {
                            Some(entry) => {
                                let Some(lease) = serving.pin(key, Instant::now()) else {
                                    let _ = reply.send(Err(
                                        sync::ScopedMemberInviteError::TooManyOutstanding,
                                    ));
                                    continue;
                                };
                                let requester = entry.handle.member_invite_requester();
                                permit_request_tasks.spawn(async move {
                                    let _lease = lease;
                                    let _ = reply
                                        .send(requester.request(MEMBER_INVITE_ASK_DEADLINE).await);
                                });
                            }
                            None => {
                                let _ = reply.send(Err(
                                    sync::ScopedMemberInviteError::NoLiveSession,
                                ));
                            }
                        }
                    }
                    #[cfg(any(test, feature = "scale-lab"))]
                    Some(RuntimeCommand::ConnectedPeers { room_id, reply }) => {
                        let peers: BTreeSet<AccountId> = sessions
                            .iter()
                            .filter(|((session_room_id, _, _), entry)| {
                                *session_room_id == room_id && !entry.handle.is_finished()
                            })
                            .filter_map(|((_, peer, _), _)| peer.member())
                            .collect();
                        let _ = reply.send(peers.into_iter().collect());
                    }
                    // SW-4b: one provider per live session, so each device
                    // of an account is asked apart.
                    Some(RuntimeCommand::ConnectedAttachmentProviders { room_id, reply }) => {
                        let (first, last) = room_session_bounds(room_id);
                        let providers = sessions
                            .range(first..=last)
                            .filter(|(_, entry)| !entry.handle.is_finished())
                            .map(|((_, peer, device_id), entry)| ScopedAttachmentProvider {
                                peer: *peer,
                                account_id: peer.member().unwrap_or(local_account_id),
                                device_id: *device_id,
                                endpoint_id: entry.handle.peer_endpoint_id(),
                            })
                            .collect();
                        let _ = reply.send(providers);
                    }
                    // #170: one sealed member registration to the live session
                    // with that very endpoint. No session means no send; the
                    // caller keeps the old state for its next pass.
                    Some(RuntimeCommand::SendSpaceWake {
                        room_id,
                        endpoint_id,
                        revision,
                        registration,
                        reply,
                    }) => {
                        let (first, last) = room_session_bounds(room_id);
                        let sender = sessions
                            .range(first..=last)
                            .find(|(_, entry)| {
                                !entry.handle.is_finished()
                                    && entry.handle.peer_endpoint_id() == endpoint_id
                            })
                            .map(|(_, entry)| entry.handle.space_wake_sender());
                        match sender {
                            Some(sender) => {
                                permit_request_tasks.spawn(async move {
                                    let _ = reply.send(sender.send(revision, registration).await);
                                });
                            }
                            None => {
                                let _ = reply.send(None);
                            }
                        }
                    }
                    // ADR 0055 plan slice S27: see
                    // `ScopedRoomSessionRuntime::ensure_session_with`'s own
                    // doc. A live, non-finished session answers `true`
                    // immediately, with no new dial. A pair already being
                    // dialed (an ordinary reconcile attempt, a redemption,
                    // or another concurrent `EnsureSession`) is never dialed
                    // a second time in parallel -- this waits on that
                    // attempt instead. Otherwise this reuses
                    // `run_outbound_attempt_toward` completely unchanged (see the
                    // module doc's "Targeted dial for fetches"), sharing the
                    // exact same `in_flight`/`outbound_attempts` bookkeeping
                    // an ordinary attempt does, so its completion is handled
                    // by the exact same arm below. The local account itself
                    // is no member to fetch from, and a blocked account's
                    // devices are dialed for nothing (plan slice S40), nor is
                    // anyone for a Space the account's directory hides here
                    // (decision 2026-10-25).
                    Some(RuntimeCommand::EnsureSession {
                        room_id,
                        peer_account_id,
                        reply,
                    }) => {
                        let key = (room_id, SessionPeer::Member(peer_account_id));
                        let already_live = live_session(&sessions, key).is_some();
                        let in_flight_task = in_flight
                            .iter()
                            .find(|(_, in_flight_key)| **in_flight_key == key)
                            .map(|(task_id, _)| *task_id);
                        if peer_account_id == local_account_id
                            || blocks::is_blocked(&app, peer_account_id)
                            || hidden_here(&app, local_account_id, &directory, room_id)
                        {
                            let _ = reply.send(false);
                        } else if already_live {
                            let _ = reply.send(serving.hold(key,Instant::now()));
                        } else if let Some(task_id) = in_flight_task {
                            ensure_session_replies.entry(task_id).or_default().push(reply);
                        } else {
                            let abort_handle = outbound_attempts.spawn(ordinary_attempt_outcome(
                                Arc::clone(&app),
                                Arc::clone(&dialer),
                                Arc::clone(&device),
                                local_account_id,
                                key,
                                DialToward::AnyDevice,
                                #[cfg(test)]
                                outbound_install_pause.take(),
                            ));
                            in_flight.insert(abort_handle.id(), key);
                            dial_started.insert(abort_handle.id(), Instant::now());
                            ensure_session_replies.insert(abort_handle.id(), vec![reply]);
                            refresh_session_slots_for_rooms(&sessions, &in_flight, &session_slots, &BTreeSet::from([key.0]));
                            #[cfg(any(test, feature = "scale-lab"))]
                            super::metrics::record_session_event(
                                super::metrics::SessionEvent::Dialed,
                            );
                        }
                    }
                    // SW-4b: see `ScopedRoomSessionClient::
                    // ensure_session_with_device`'s own doc. A live session
                    // with the device answers at once; a dial of the same
                    // device already in flight is joined; otherwise one
                    // attempt dials that device alone, beside any dial of
                    // the member already in flight, which may land on
                    // another of its devices. A device of the local account
                    // is a sibling, keyed by itself; this one is refused, as
                    // is any device for a Space the directory hides here.
                    Some(RuntimeCommand::EnsureDeviceSession {
                        room_id,
                        peer_account_id,
                        device_id,
                        reply,
                    }) => {
                        let peer = SessionPeer::of(peer_account_id, device_id, local_account_id);
                        let key = (room_id, peer);
                        let live = sessions
                            .get(&(room_id, key.1, device_id))
                            .is_some_and(|entry| !entry.handle.is_finished());
                        let joined = device_session_replies
                            .iter()
                            .find(|(task_id, (target, _))| {
                                *target == device_id && in_flight.get(*task_id) == Some(&key)
                            })
                            .map(|(task_id, _)| *task_id);
                        let refused = match peer {
                            SessionPeer::Sibling(sibling) => sibling == device.device_id(),
                            SessionPeer::Member(account_id) => blocks::is_blocked(&app, account_id),
                        } || hidden_here(&app, local_account_id, &directory, room_id);
                        if refused {
                            let _ = reply.send(false);
                        } else if live {
                            let _ = reply
                                .send(serving.hold_device((room_id, key.1, device_id), Instant::now()));
                        } else if let Some((_, waiters)) =
                            joined.and_then(|task_id| device_session_replies.get_mut(&task_id))
                        {
                            waiters.push(reply);
                        } else {
                            let abort_handle = outbound_attempts.spawn(ordinary_attempt_outcome(
                                Arc::clone(&app),
                                Arc::clone(&dialer),
                                Arc::clone(&device),
                                local_account_id,
                                key,
                                DialToward::Device(device_id),
                                #[cfg(test)]
                                outbound_install_pause.take(),
                            ));
                            in_flight.insert(abort_handle.id(), key);
                            dial_started.insert(abort_handle.id(), Instant::now());
                            device_session_replies.insert(abort_handle.id(), (device_id, vec![reply]));
                            refresh_session_slots_for_rooms(&sessions, &in_flight, &session_slots, &BTreeSet::from([key.0]));
                            #[cfg(any(test, feature = "scale-lab"))]
                            super::metrics::record_session_event(
                                super::metrics::SessionEvent::Dialed,
                            );
                        }
                    }
                    // Test-only (ADR 0055 plan slice S27): see
                    // `ScopedRoomSessionRuntime::outbound_session_count`'s
                    // own doc.
                    #[cfg(test)]
                    Some(RuntimeCommand::OutboundSessionCount { room_id, reply }) => {
                        let count = sessions
                            .iter()
                            .filter(|((session_room_id, peer, _), entry)| {
                                *session_room_id == room_id
                                    && !peer.is_sibling()
                                    && entry.outbound
                                    && !entry.handle.is_finished()
                            })
                            .count();
                        let _ = reply.send(count);
                    }
                    // Test-only (ADR 0055 plan slice S37d): see
                    // `ScopedRoomSessionRuntime::sibling_peers`'s own doc.
                    Some(RuntimeCommand::SiblingPeers { room_id, reply }) => {
                        let siblings = sessions
                            .iter()
                            .filter(|((session_room_id, _, _), entry)| {
                                room_id.is_none_or(|room| *session_room_id == room) && !entry.handle.is_finished()
                            })
                            .filter_map(|((_, peer, _), _)| match peer {
                                SessionPeer::Sibling(device_id) => Some(*device_id),
                                SessionPeer::Member(_) => None,
                            })
                            .collect();
                        let _ = reply.send(siblings);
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
                        if retirements.full() {
                            link.close(u32::from(RoomScopedCloseCode::BUSY.code()), b"session close capacity");
                            continue;
                        }
                        let standing = match inbound_endpoints.account_of(
                            &app,
                            local_account_id,
                            &directory,
                            link.remote().endpoint_id(),
                        ) {
                            Some(account) if account == local_account_id => InboundStanding::Own,
                            Some(_) => InboundStanding::Member,
                            None => InboundStanding::Unknown,
                        };
                        let Some(pending) = inbound_pool.admit(link, standing) else {
                            continue;
                        };
                        inbound_accepts.spawn(run_inbound_accept(
                            Arc::clone(&app),
                            Arc::clone(&device),
                            local_account_id,
                            pending,
                            Arc::clone(&session_slots),
                            (fanout.inbound_limit_per_room, fanout.outbound_target_per_room),
                            Arc::clone(&directory),
                            serving.clone(),
                        ));
                    }
                    None => listener_closed = true,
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
            () = retry_due(rotate_at) => {
                rotation_due = true;
                reconcile_needed = true;
                rotations_quiet = rotations_quiet
                    .saturating_add(1)
                    .min(SESSION_ROTATION_DOUBLINGS);
                rotate_at = Some(Instant::now() + rotation_delay(rotations_quiet));
            }
        }
    }

    accept_rx.close();
    while let Ok(link) = accept_rx.try_recv() {
        link.close(
            u32::from(RoomScopedCloseCode::DONE.code()),
            b"runtime stopped",
        );
    }
    introductions.close(local_account_id);
    tracing::info!(
        account = ?local_account_id,
        sessions = sessions.len(),
        reason = "runtime_stopped",
        "scoped session runtime: ending every session; the runtime stops"
    );
    let mut shutdowns: JoinSet<()> = JoinSet::new();
    for (_, entry) in sessions {
        shutdowns.spawn(async move {
            let _ = entry.handle.stop().await;
        });
    }
    while shutdowns.join_next().await.is_some() {}
    while retirements.len() > 0 {
        retirements.completed().await;
    }
    outbound_attempts.shutdown().await;
    inbound_accepts.shutdown().await;
    permit_request_tasks.shutdown().await;
    sweeps.shutdown().await;
    decrypt_workers.shutdown().await;
    let _ = accept_loop_task.await;
    // Plan slice S44e: every session ended; each Space's presence and
    // typing task ends with its books until the next start.
    super::space_presence::network_stopped(&app);
    // ADR 0055 plan slice S37f: no runtime fetches anything any more.
    app.scoped_room_runtime
        .set_bootstrap_states(BTreeMap::new());
}

fn room_directory_entries(
    directory: &SpaceDirectoryReduction,
    room: RoomId,
) -> &[hub_core::view::SpaceDirectoryView] {
    let entries = directory.entries();
    let first = entries.partition_point(|entry| entry.room_id < room);
    let last = entries.partition_point(|entry| entry.room_id <= room);
    &entries[first..last]
}
fn room_needs_sync(
    directory: &SpaceDirectoryReduction,
    room: RoomId,
    state: Option<&GovernanceState>,
) -> bool {
    room_directory_entries(directory, room)
        .iter()
        .any(|entry| !state.is_some_and(|state| state.is_admitted(entry.membership_operation_id)))
}
/// Rank 35: whether a Space a words-only restore learned
/// (`crate::account_restore::spaces`) still waits for its history here: a candidate
/// incarnation `state` has not admitted.
fn candidate_needs_sync(app: &HubApp, room: RoomId, state: Option<&GovernanceState>) -> bool {
    crate::account_restore::spaces::candidates_for(app, room)
        .iter()
        .any(|(incarnation, _)| !state.is_some_and(|state| state.is_admitted(*incarnation)))
}
fn room_hidden(
    directory: &SpaceDirectoryReduction,
    state: &GovernanceState,
    local: AccountId,
) -> bool {
    state
        .membership(local)
        .is_some_and(|incarnation| directory.has_left(state.room_id(), incarnation))
        && !room_needs_sync(directory, state.room_id(), Some(state))
}
fn room_work_is_initial(book: &RoomWork) -> bool {
    !book.initialized()
}
fn room_session_bounds(room: RoomId) -> (SessionSlot, SessionSlot) {
    (
        (
            room,
            SessionPeer::Member(AccountId::from_bytes([0; 32])),
            DeviceId::from_bytes([0; 32]),
        ),
        (
            room,
            SessionPeer::Sibling(DeviceId::from_bytes([255; 32])),
            DeviceId::from_bytes([255; 32]),
        ),
    )
}
fn take_selected_sessions(
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
    rooms: &BTreeSet<RoomId>,
) -> BTreeMap<SessionSlot, SessionEntry> {
    let mut selected = BTreeMap::new();
    for room in rooms {
        let (first, last) = room_session_bounds(*room);
        let keys: Vec<_> = sessions
            .range(first..=last)
            .map(|(slot, _)| *slot)
            .collect();
        for slot in keys {
            if let Some(entry) = sessions.remove(&slot) {
                selected.insert(slot, entry);
            }
        }
    }
    selected
}
fn update_outbound_counts(
    sessions: &BTreeMap<SessionSlot, SessionEntry>,
    rooms: &BTreeSet<RoomId>,
    counts: &mut BTreeMap<RoomId, usize>,
) {
    for room in rooms {
        let (first, last) = room_session_bounds(*room);
        let count = sessions
            .range(first..=last)
            .filter(|(slot, entry)| {
                entry.outbound && !slot.1.is_sibling() && !entry.handle.is_finished()
            })
            .count();
        if count == 0 {
            counts.remove(room);
        } else {
            counts.insert(*room, count);
        }
    }
}
fn refresh_session_slots_for_rooms(
    sessions: &BTreeMap<SessionSlot, SessionEntry>,
    in_flight: &HashMap<tokio::task::Id, SessionKey>,
    slots: &Mutex<RoomSessionSlots>,
    rooms: &BTreeSet<RoomId>,
) {
    let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
    for room in rooms {
        let (first, last) = room_session_bounds(*room);
        let mut tracked: BTreeMap<SessionPeer, Places> = BTreeMap::new();
        for (slot, entry) in sessions
            .range(first..=last)
            .filter(|(_, entry)| !entry.handle.is_finished())
        {
            let held = tracked.entry(slot.1).or_default();
            held.add(Some(slot.2));
            held.dialed += usize::from(entry.outbound);
            held.serving
                .insert(slot.2, entry.handle.serving_window().clone());
            held.established.insert(slot.2, entry.established);
        }
        for key in in_flight.values().filter(|key| key.0 == *room) {
            let held = tracked.entry(key.1).or_default();
            held.add(key.1.sibling_device());
            held.dialed += 1;
        }
        if tracked.is_empty() {
            slots.tracked.remove(room);
        } else {
            slots.tracked.insert(*room, tracked);
        }
    }
}
async fn retry_due(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}
fn random_account_key() -> AccountId {
    let mut bytes = [0; 32];
    let mut entropy = OsEntropy;
    let _ = entropy.fill(&mut bytes);
    AccountId::from_bytes(bytes)
}
#[derive(Default)]
struct CoverCache {
    entries: BTreeMap<RoomId, (Arc<GovernanceState>, Arc<PrivateChannelCover>)>,
    channel_cursors: BTreeMap<RoomId, usize>,
}
impl CoverCache {
    fn get(
        &mut self,
        app: &HubApp,
        room: RoomId,
        local: AccountId,
        state: &Arc<GovernanceState>,
    ) -> Result<Arc<PrivateChannelCover>, ScopedRoomError> {
        if let Some((revision, cover)) = self.entries.get(&room)
            && Arc::ptr_eq(revision, state)
        {
            return Ok(Arc::clone(cover));
        }
        let cover = Arc::new(PrivateChannelCover::load(app, room, local, state)?);
        if self.entries.len() >= reconcile_book::ROOM_BOOK_CAP
            && let Some((room, _)) = self.entries.pop_first()
        {
            self.channel_cursors.remove(&room);
        }
        self.entries
            .insert(room, (Arc::clone(state), Arc::clone(&cover)));
        Ok(cover)
    }
    fn clear(&mut self) {
        self.entries.clear();
        self.channel_cursors.clear();
    }
    fn sample_readers(&mut self, room: RoomId, cover: &PrivateChannelCover) -> Vec<AccountId> {
        let cursor = self.channel_cursors.entry(room).or_default();
        let peers = cover.sample_readers(random_account_key(), CANDIDATE_EXAMINED_BUDGET, *cursor);
        *cursor = cursor.wrapping_add(CANDIDATE_EXAMINED_BUDGET);
        peers
    }
}
impl PrivateChannelCover {
    fn sample_readers(
        &self,
        start: AccountId,
        budget: usize,
        channel_start: usize,
    ) -> Vec<AccountId> {
        use std::ops::Bound::{Excluded, Included, Unbounded};
        if self.channels.is_empty() {
            return Vec::new();
        }
        let quota = (budget / self.channels.len()).max(1);
        let mut examined = 0;
        let mut sampled = BTreeSet::new();
        for readers in self
            .channels
            .iter()
            .cycle()
            .skip(channel_start % self.channels.len())
            .take(self.channels.len().min(budget))
        {
            for peer in readers
                .range((Included(start), Unbounded))
                .chain(readers.range((Unbounded, Excluded(start))))
                .take(quota)
            {
                if examined == budget {
                    return sampled.into_iter().collect();
                }
                examined += 1;
                sampled.insert(*peer);
            }
        }
        sampled.into_iter().collect()
    }
}

/// ADR 0055 plan slice S37c: keeps the local account's Space directory as
/// `device` (`ScopedRoomUseCases::reconcile_space_directory`), the members
/// each Space's `recent` sessions were with preferred for its hints. A
/// failure is logged, and the next membership change tries again. 0.0.1 test
/// #185: first signs every leave of `rooms` that waited for the Space's state
/// (`ScopedRoomUseCases::complete_pending_leaves`), so the directory reads it.
fn reconcile_directory(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    local_account_id: AccountId,
    recent: &BTreeMap<SessionKey, Instant>,
    authored: &mut BTreeSet<DirectoryRecordKey>,
    rooms: Option<&BTreeSet<RoomId>>,
) {
    // Multi-account Seeder: leaves and directory records are authored; a serving-only app
    // keeps neither.
    if app.serving_only() {
        return;
    }
    let Some(now_ms) = current_time_ms() else {
        return;
    };
    app.scoped_rooms()
        .complete_pending_leaves(device, now_ms, rooms);
    let recent_peers = |room_id: RoomId| {
        let first = (room_id, SessionPeer::Member(AccountId::from_bytes([0; 32])));
        let last = (
            room_id,
            SessionPeer::Sibling(DeviceId::from_bytes([255; 32])),
        );
        let mut peers: Vec<(Instant, AccountId)> = recent
            .range(first..=last)
            .filter_map(|((_, peer), at)| Some((*at, peer.member()?)))
            .collect();
        peers.sort_by_key(|(at, _)| Reverse(*at));
        peers.into_iter().map(|(_, peer)| peer).collect()
    };
    let result = match rooms {
        Some(rooms) => app.scoped_rooms().reconcile_space_directory_for_rooms(
            device,
            now_ms,
            recent_peers,
            authored,
            rooms.iter().copied(),
        ),
        None => {
            app.scoped_rooms()
                .reconcile_space_directory(device, now_ms, recent_peers, authored)
        }
    };
    match result {
        Ok(0) => {}
        Ok(recorded) => tracing::debug!(
            account = ?local_account_id,
            recorded,
            "scoped session runtime: recorded Space memberships in the account's directory"
        ),
        Err(error) => tracing::warn!(
            account = ?local_account_id,
            ?error,
            "scoped session runtime: keeping the Space directory failed"
        ),
    }
}

/// ADR 0055 plan slice S37c: reads the local account's Space directory into
/// `directory`, the run loop's copy its inbound accepts share. SW-23: one
/// that cannot be read keeps the last directory read until the next read
/// succeeds -- a failed read once dropped it, and with it every Space this
/// device knew from the directory alone, which then nothing fetched; none
/// read yet fetches nothing by it, and every pass reads again until one
/// succeeds. Meanwhile the accept path and targeted dials read one of their
/// own ([`directory_now`]), so a hidden Space is never served unhidden.
fn refresh_directory(app: &Arc<HubApp>, local_account_id: AccountId, directory: &SharedDirectory) {
    #[cfg(test)]
    if app
        .scoped_room_runtime
        .runtime_directory_unread
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        return;
    }
    match app.scoped_rooms().space_directory() {
        Ok(read) => *directory.lock().unwrap_or_else(PoisonError::into_inner) = Some(read),
        Err(error) => tracing::debug!(
            account = ?local_account_id,
            ?error,
            "scoped session runtime: reading the Space directory failed; the last one read \
             stands"
        ),
    }
}

/// Marks every Space whose entries in the runtime's `directory` differ from
/// those of `booked`, the directory the room book last took its Spaces from,
/// books `directory`'s, and tells whether any Space was marked. The room
/// book's first fill takes every Space the directory lists, so nothing is
/// marked before it. A record account sync commits is seen by whichever read
/// comes first: the one the account's projection change asks for, or a
/// pass's read for its dirty Spaces before that change arrives. Either marks
/// its Space, so a Space this device knows from the directory alone enters
/// the room book and is fetched; the swarm's returning sibling once missed a
/// Space joined while it was away until its runtime restarted.
fn mark_directory_changes(
    directory: &SharedDirectory,
    booked: &mut Option<Arc<SpaceDirectoryReduction>>,
    room_work: &mut RoomWork,
) -> bool {
    if !room_work.initialized() {
        return false;
    }
    let current = directory
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let unchanged = match (booked.as_ref(), current.as_ref()) {
        (Some(before), Some(after)) => Arc::ptr_eq(before, after),
        (None, None) => true,
        _ => false,
    };
    if unchanged {
        return false;
    }
    let mut previous: BTreeMap<RoomId, Vec<_>> = BTreeMap::new();
    let mut next: BTreeMap<RoomId, Vec<_>> = BTreeMap::new();
    for entry in booked
        .as_deref()
        .into_iter()
        .flat_map(|value| value.entries())
    {
        previous.entry(entry.room_id).or_default().push(entry);
    }
    for entry in current
        .as_deref()
        .into_iter()
        .flat_map(|value| value.entries())
    {
        next.entry(entry.room_id).or_default().push(entry);
    }
    let mut marked = false;
    for room in previous.keys().chain(next.keys()) {
        if previous.get(room) != next.get(room) {
            room_work.mark(*room);
            marked = true;
        }
    }
    *booked = current;
    marked
}

/// ADR 0055 plan slice S37e: announces a change of the local account's
/// authority -- a sibling paired, recovered or revoked -- to the sweep
/// watchers, which then check the account's own devices in every channel,
/// and returns whether it changed. `last` is the stamp the previous pass
/// read; the first pass only reads one, since every watcher checks the
/// account's devices as it starts.
fn note_local_authority_change(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    last: &mut Option<RoomAccountAuthorityStamp>,
) -> bool {
    let Ok(stamp) = app.store().local_account_authority_stamp(local_account_id) else {
        return false;
    };
    let changed = last.as_ref().is_some_and(|last| *last != stamp);
    *last = Some(stamp);
    if changed {
        app.scoped_room_runtime
            .authority_changes()
            .publish(local_account_id);
    }
    changed
}

/// ADR 0055 plan slice S37c: ends every session of a Space `directory`
/// hides (`space_directory::space_hidden`): a leave or removal another
/// device of the local account recorded. No retry follows: the reconcile
/// pass dials nobody for a hidden Space. Decision (2026-10-25): this
/// device leaves its voice channel there too, so its voice links answer for
/// the Space as for one it never held.
async fn stop_hidden_space_sessions(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    directory: Option<&SpaceDirectoryReduction>,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
) {
    let Some(directory) = directory else {
        return;
    };
    let use_cases = app.scoped_rooms();
    if let Some((room_id, _)) = use_cases.local_voice_channel()
        && space_hidden_here(app, local_account_id, room_id, directory)
        && let Err(error) = use_cases.leave_voice()
    {
        tracing::debug!(
            account = ?local_account_id,
            room = ?room_id,
            ?error,
            "scoped session runtime: leaving voice in a hidden Space failed"
        );
    }
    // A mini app's live session there ends too (note 33, S7r4).
    if let Some(room_id) = use_cases.app_realtime_room()
        && space_hidden_here(app, local_account_id, room_id, directory)
        && let Err(error) = use_cases.leave_app_realtime()
    {
        tracing::debug!(
            account = ?local_account_id,
            room = ?room_id,
            ?error,
            "scoped session runtime: leaving a mini app live session in a hidden Space failed"
        );
    }
    // And a Yapp's live session in a text channel there.
    for room_id in app.scoped_room_runtime.app_live().joined_rooms() {
        if space_hidden_here(app, local_account_id, room_id, directory) {
            use_cases.leave_app_live_in(room_id);
        }
    }
    let rooms: BTreeSet<RoomId> = sessions.keys().map(|slot| slot.0).collect();
    let hidden: BTreeSet<RoomId> = rooms
        .into_iter()
        .filter(|room_id| space_hidden_here(app, local_account_id, *room_id, directory))
        .collect();
    let ended: Vec<SessionSlot> = sessions
        .keys()
        .filter(|slot| hidden.contains(&slot.0))
        .copied()
        .collect();
    for key in ended {
        if let Some(entry) = sessions.remove(&key) {
            tracing::info!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                reason = "space_hidden",
                "scoped session runtime: the account's directory hides the Space; ending its \
                 session"
            );
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(super::metrics::SessionEvent::StoppedPolicy);
            #[cfg(feature = "scale-lab")]
            lab_note_session_end(
                local_account_id,
                key.1,
                key.0,
                crate::lab_support::LabRotationSide::Local,
                crate::lab_support::LabRotationReason::Other,
            );
            entry.handle.retire(false, None);
        }
    }
}

/// P-PRESENCE-SCALE section 5: ends, in every Space past its outbound target
/// ([`super::viewing::ScopedViewing::outbound_target`]) -- one that left the
/// screen -- the outbound member sessions beyond it, the newest first, so
/// the longest-lived links stay. Sibling and inbound sessions never count.
async fn stop_off_screen_excess_sessions(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    full_target: usize,
    priorities: &PriorityRuntime,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
    covers: &mut CoverCache,
    serving: &ServingSessions,
) {
    let viewing = app.scoped_room_runtime.viewing();
    let rooms: BTreeSet<RoomId> = sessions.keys().map(|slot| slot.0).collect();
    for room_id in rooms {
        let target = priorities
            .allocation(app, room_id)
            .map(|allocation| {
                allocation
                    .outbound_target
                    .max(usize::from(allocation.visit_only))
            })
            .unwrap_or_else(|| viewing.outbound_target(room_id, full_target));
        let mut outbound: Vec<(Instant, SessionSlot)> = sessions
            .iter()
            .filter(|(slot, entry)| {
                slot.0 == room_id
                    && entry.outbound
                    && !(entry.visit && priorities.is_maintenance_session(slot_key(slot)))
                    && !slot.1.is_sibling()
                    && !entry.handle.is_finished()
            })
            .map(|(slot, entry)| (entry.established, *slot))
            .collect();
        if outbound.len() <= target {
            continue;
        }
        outbound.sort_by_key(|(established, _)| Reverse(*established));
        let state = match governance::state(app, room_id) {
            Ok(state) => state,
            Err(_) => continue,
        };
        let cover = match covers.get(app, room_id, local_account_id, &state) {
            Ok(cover) => cover,
            Err(_) => continue,
        };
        let mut counts: BTreeMap<AccountId, usize> = BTreeMap::new();
        let (first, last) = room_session_bounds(room_id);
        for (slot, entry) in sessions.range(first..=last) {
            if entry.handle.is_finished()
                || entry.visit && priorities.is_maintenance_session(slot_key(slot))
            {
                continue;
            }
            if let Some(peer) = slot.1.member() {
                *counts.entry(peer).or_default() += 1;
            }
        }
        let mut connected: BTreeSet<_> = counts.keys().copied().collect();
        let mut excess = outbound.len() - target;
        for (_, slot) in outbound {
            if excess == 0 {
                break;
            }
            if session_busy(serving, slot, sessions.get(&slot), Instant::now()) {
                continue;
            }
            let Some(peer) = slot.1.member() else {
                continue;
            };
            if counts.get(&peer).copied().unwrap_or(0) <= 1 && cover.needs(&connected, peer) {
                continue;
            }
            excess -= 1;
            if let Some(count) = counts.get_mut(&peer) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    connected.remove(&peer);
                }
            }
            if let Some(entry) = sessions.remove(&slot) {
                tracing::info!(
                    account = ?local_account_id,
                    room = ?room_id,
                    peer = ?slot.1,
                    reason = "off_screen",
                    "scoped session runtime: the Space left the screen; ending an outbound \
                     session past its target"
                );
                #[cfg(any(test, feature = "scale-lab"))]
                super::metrics::record_session_event(super::metrics::SessionEvent::StoppedPolicy);
                #[cfg(feature = "scale-lab")]
                lab_note_session_end(
                    local_account_id,
                    slot.1,
                    room_id,
                    crate::lab_support::LabRotationSide::Local,
                    crate::lab_support::LabRotationReason::Idle,
                );
                entry.handle.retire(false, None);
            }
        }
    }
}

/// [`space_hidden_here`] by [`directory_now`]: a Space it hides is dialed
/// for nothing, whatever asks (decision 2026-10-25).
fn hidden_here(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    directory: &SharedDirectory,
    room_id: RoomId,
) -> bool {
    directory_now(app, directory)
        .as_deref()
        .is_some_and(|directory| space_hidden_here(app, local_account_id, room_id, directory))
}

/// The runtime's last Space directory read, else one read now: until the
/// runtime's own read succeeds -- its first can fail -- the accept path and a
/// targeted dial still hide what the directory hides (decision
/// 2026-10-25). `None` only while no read succeeds.
fn directory_now(
    app: &Arc<HubApp>,
    directory: &SharedDirectory,
) -> Option<Arc<SpaceDirectoryReduction>> {
    let current = directory
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    current.or_else(|| app.scoped_rooms().space_directory().ok())
}

/// ADR 0055 plan slice S37c: whether `directory`, the local account's Space
/// directory, hides `room_id` by this device's state
/// (`space_directory::space_hidden`); a Space state this device cannot read
/// hides nothing.
fn space_hidden_here(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    room_id: RoomId,
    directory: &SpaceDirectoryReduction,
) -> bool {
    governance::state(app, room_id)
        .is_ok_and(|state| room_hidden(directory, &state, local_account_id))
}

/// ADR 0055 plan slices S37d and S37e: ends every session whose peer device
/// its account's authority, as this device now holds it, shows inactive --
/// revoked. A session with a sibling is checked when the local account's
/// authority changed (`local_changed`); one with a member, when that
/// member's authority is among `changed`, every member's for `None`. What
/// the session's writer still held for the revoked device is cut, its close
/// next (test round 1, N2). No retry follows: a revoked device's handshake is
/// refused anyway, and its account's active devices are dialed as ever.
async fn stop_inactive_device_sessions(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    local_changed: bool,
    changed: Option<&BTreeSet<AccountId>>,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
) {
    let use_cases = app.scoped_rooms();
    let mut inactive = Vec::new();
    for ((room_id, peer, device_id), entry) in sessions.iter() {
        let account_id = match peer {
            SessionPeer::Sibling(_) if local_changed => local_account_id,
            SessionPeer::Sibling(_) => continue,
            SessionPeer::Member(account_id) => {
                if changed.is_some_and(|changed| !changed.contains(account_id)) {
                    continue;
                }
                *account_id
            }
        };
        let generation = entry.handle.peer_device_generation();
        match use_cases.device_active(*room_id, account_id, *device_id, generation) {
            Ok(Some(false)) => inactive.push((*room_id, *peer, *device_id)),
            Ok(_) => {}
            Err(error) => tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer,
                ?error,
                "scoped session runtime: reading a peer's devices failed; keeping its session"
            ),
        }
    }
    for key in inactive {
        if let Some(entry) = sessions.remove(&key) {
            tracing::info!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                reason = "device_inactive",
                "scoped session runtime: the peer's device is no longer active; ending its session"
            );
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(super::metrics::SessionEvent::StoppedPolicy);
            #[cfg(feature = "scale-lab")]
            lab_note_session_end(
                local_account_id,
                key.1,
                key.0,
                crate::lab_support::LabRotationSide::Local,
                crate::lab_support::LabRotationReason::Other,
            );
            entry.handle.retire(true, None);
        }
    }
}

/// ADR 0055 plan slice S37d: ends every session with a sibling device that
/// has run [`SIBLING_SYNC_GRACE`] in a Space that still needs sync here
/// (`space_directory::space_needs_sync`): neither side held what the
/// directory lists -- two new devices while the only holder is offline, say
/// -- so it is no progress, and the pair's retry clock goes on, so the next
/// pass tries another sibling, then the directory's hinted members.
async fn stop_unproductive_sibling_sessions(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    directory: Option<&SpaceDirectoryReduction>,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
    retries: &mut impl RetryStore,
    now: Instant,
) {
    let Some(directory) = directory else {
        return;
    };
    let mut unproductive = Vec::new();
    for (key, entry) in sessions.iter() {
        if !key.1.is_sibling()
            || now.saturating_duration_since(entry.established) < SIBLING_SYNC_GRACE
        {
            continue;
        }
        let room_id = key.0;
        let state = governance::state(app, room_id).ok();
        if room_needs_sync(directory, room_id, state.as_deref()) {
            unproductive.push(*key);
        }
    }
    for key in unproductive {
        if let Some(entry) = sessions.remove(&key) {
            tracing::info!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                reason = "sibling_unproductive",
                "scoped session runtime: a session with a sibling brought nothing the Space \
                 needs; ending it"
            );
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(super::metrics::SessionEvent::StoppedPolicy);
            #[cfg(feature = "scale-lab")]
            lab_note_session_end(
                local_account_id,
                key.1,
                key.0,
                crate::lab_support::LabRotationSide::Local,
                crate::lab_support::LabRotationReason::Other,
            );
            entry.handle.retire(false, None);
            schedule_retry(retries, slot_key(&key), now, None);
        }
    }
}

/// ADR 0055 plan slice S37f: how each Space of `bootstrapping`, one that
/// needs sync, is getting on after this pass, reported for the Space list's
/// placeholders: connecting while a session in it is live, or while a dial
/// to it is in flight or waits out a retry after fewer than
/// [`BOOTSTRAP_UNREACHABLE_FAILURES`] failed dials (`failures`) since one
/// last connected; with no peer reachable past that, or when nothing was
/// ever dialed for it. `reported` holds what the last pass reported; only
/// a change asks the Space list to refresh.
#[expect(
    clippy::too_many_arguments,
    reason = "The status projection compares bootstrap selection, failures and actual sessions with its prior reports."
)]
fn report_bootstraps(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    bootstrapping: &BTreeSet<RoomId>,
    failures: &BTreeMap<RoomId, u32>,
    sessions: &BTreeMap<SessionSlot, SessionEntry>,
    in_flight: &HashMap<tokio::task::Id, SessionKey>,
    reported: &mut BTreeMap<RoomId, ScopedSyncingState>,
    selected: &BTreeSet<RoomId>,
) {
    let mut changed = Vec::new();
    for room_id in selected {
        let next = if bootstrapping.contains(room_id) {
            let (first, last) = room_session_bounds(*room_id);
            let live = sessions
                .range(first..=last)
                .any(|(_, entry)| !entry.handle.is_finished());
            let dialing = in_flight.values().any(|key| key.0 == *room_id);
            let failed = failures.get(room_id).copied().unwrap_or(0);
            Some(if live {
                ScopedSyncingState::Connecting
            } else if failed >= BOOTSTRAP_UNREACHABLE_FAILURES {
                ScopedSyncingState::NoPeerReachable
            } else if dialing || failed > 0 {
                ScopedSyncingState::Connecting
            } else {
                ScopedSyncingState::NoPeerReachable
            })
        } else {
            None
        };
        if reported.get(room_id).copied() != next {
            changed.push(*room_id);
            match next {
                Some(state) => {
                    reported.insert(*room_id, state);
                }
                None => {
                    reported.remove(room_id);
                }
            }
        }
    }
    if changed.is_empty() {
        return;
    }
    app.scoped_room_runtime
        .set_bootstrap_states(reported.clone());
    for rooms in changed.chunks(crate::MAX_STATE_INVALIDATION_SCOPES - 1) {
        let scopes = std::iter::once(StateInvalidationScope::SpaceList).chain(
            rooms
                .iter()
                .map(|room_id| StateInvalidationScope::SpaceDashboard { room_id: *room_id }),
        );
        let _ = app.publish_state_invalidation(local_account_id, scopes);
    }
}

/// Installs `handle` as the session for `key`, resolving a same-tick
/// conflict with an already-active session of the *other* direction (both
/// ends of a pair dialed each other at roughly the same moment; see the
/// module doc's "Reconnect discipline") by keeping whichever direction the
/// *smaller* of the two ids initiated ([`dials_first`]) -- account ids for a
/// member, device ids for a sibling, whose account is the local account on
/// both ends:
/// this side's own outbound dial was initiated by this side, the inbound
/// one by the peer, so the two ends always compare the very same two ids --
/// just from each side's own "local vs peer" view -- and always agree on
/// the one link that survives. A rule based on local role alone (initiator
/// vs responder) can never do this: it is the mirror image on each side, so
/// both sides would each keep a *different* one of the two redundant links,
/// and stopping the other cascades a clean `DONE` close across to the
/// peer's own kept link, tearing both down and restarting the race forever.
/// A same-direction arrival (a fresh reconnect superseding a session that
/// already ended) always just replaces the old one -- there is no conflict
/// to resolve.
///
/// A redemption's own successful session ([`ScopedRoomSessionRuntime::redeem_invite`],
/// ADR 0055 plan slice S15) is installed here the exact same way, always
/// with `outbound = true`: from the peer's own side, a session that landed
/// through the invitee having just redeemed a ticket is indistinguishable
/// from any other outbound dial, so nothing about this tie-break needs to
/// special-case it. Every device of a peer holds a session of its own (ADR
/// 0055 plan slice S37d, [`SessionSlot`]): a session with one device of an
/// account, or with one sibling, never displaces another device's.
///
/// A temporary visit this side opened follows the handle that replaces it:
/// when the peer's own dial wins the double dial after this side's visit
/// already installed, the surviving session carries the visit, as
/// [`adopt_canonical_visit`] does for a winner that arrives first. Dropping
/// the mark instead left the round's accounting without a live visit, so the
/// round failed and its room retried, although the pair was connected.
#[expect(
    clippy::too_many_arguments,
    reason = "Session installation binds the local account/device to its key and existing retirement and recent-session books."
)]
async fn install_session(
    retirements: &Arc<SessionRetirements>,
    recent_limit: usize,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
    recent: &mut BTreeMap<SessionKey, Instant>,
    local_account_id: AccountId,
    local_device_id: DeviceId,
    key: SessionKey,
    handle: ScopedSyncHandle,
    outbound: bool,
) {
    let slot = (key.0, key.1, handle.peer_device_id());
    if let Some(existing) = sessions.get(&slot)
        && !existing.handle.is_finished()
        && existing.outbound != outbound
    {
        // A session a join exchange just ran over wins the tie while the joiner's history
        // crosses it, on both ends alike: ending it would leave the joiner with nothing.
        let fresh_join = existing.joined && existing.established.elapsed() < JOIN_SESSION_GRACE;
        let keep_new = match (fresh_join, handle.joined()) {
            (true, false) => false,
            (false, true) => true,
            _ => outbound == dials_first(local_account_id, local_device_id, key.1),
        };
        tracing::info!(
            account = ?local_account_id,
            room = ?key.0,
            peer = ?key.1,
            existing_outbound = existing.outbound,
            new_outbound = outbound,
            keep_new,
            reason = "double_dial",
            "scoped session runtime: resolving a same-pair double dial; ending the other link"
        );
        #[cfg(any(test, feature = "scale-lab"))]
        super::metrics::record_session_event(super::metrics::SessionEvent::StoppedDoubleDial);
        #[cfg(feature = "scale-lab")]
        lab_note_session_end(
            local_account_id,
            key.1,
            key.0,
            crate::lab_support::LabRotationSide::Local,
            crate::lab_support::LabRotationReason::Other,
        );
        if !keep_new {
            retirements.retire(handle, false, None);
            return;
        }
    }
    let visit = sessions
        .get(&slot)
        .is_some_and(|previous| previous.visit && !previous.handle.is_finished());
    let joined = handle.joined();
    let entry = SessionEntry {
        handle: RuntimeSession::new(handle, retirements),
        outbound,
        established: Instant::now(),
        visit,
        joined,
    };
    if let Some(previous) = sessions.insert(slot, entry) {
        if !previous.handle.is_finished() {
            tracing::info!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                outbound,
                reason = "superseded",
                "scoped session runtime: a new session with the same device replaces a live one"
            );
            #[cfg(feature = "scale-lab")]
            lab_note_session_end(
                local_account_id,
                key.1,
                key.0,
                crate::lab_support::LabRotationSide::Local,
                crate::lab_support::LabRotationReason::Other,
            );
        }
        previous.handle.retire(false, None);
    }
    // Joiner visibility (2026-10-13): the start of each session, beside its
    // end above and in `reap_finished_sessions`, so a log tells which session
    // brought what a device lacked.
    tracing::info!(
        account = ?local_account_id,
        room = ?key.0,
        peer = ?key.1,
        device = ?slot.2,
        outbound,
        "scoped session runtime: a session started"
    );
    // ADR 0055 plan slice S27: record this pair as the most recently
    // sessioned -- [`reconcile_targets`]'s own candidate order reads this --
    // after the successful `insert` above, in either direction: a
    // `redeem_invite`/`redeem_join_link` success installs exactly the same
    // way an ordinary outbound or inbound session does (see this function's
    // own doc), and every one of those should count equally. The caller
    // refreshes the inbound cap's own count ([`refresh_session_slots_for_rooms`]).
    recent.insert(key, Instant::now());
    prune_recent_room(recent, key.0, recent_limit, sessions);
}

fn prune_recent_room(
    recent: &mut BTreeMap<SessionKey, Instant>,
    room: RoomId,
    limit: usize,
    sessions: &BTreeMap<SessionSlot, SessionEntry>,
) {
    let live: BTreeSet<_> = sessions
        .iter()
        .filter(|(slot, entry)| slot.0 == room && !entry.handle.is_finished())
        .map(|(slot, _)| slot_key(slot))
        .collect();
    let mut idle: Vec<_> = recent
        .iter()
        .filter(|(key, _)| key.0 == room && !live.contains(key))
        .map(|(key, at)| (*at, *key))
        .collect();
    idle.sort_unstable();
    let excess = idle.len().saturating_sub(limit);
    for (_, key) in idle.into_iter().take(excess) {
        recent.remove(&key);
    }
}

/// Whether this device's dial wins its pair with `peer` (see the module doc's
/// "Reconnect discipline"): the lower id's -- account ids for a member,
/// device ids for a sibling, whose account is the local account on both
/// ends -- so both ends of a pair always agree on it.
fn dials_first(local_account_id: AccountId, local_device_id: DeviceId, peer: SessionPeer) -> bool {
    match peer {
        SessionPeer::Sibling(peer_device_id) => local_device_id < peer_device_id,
        SessionPeer::Member(peer_account_id) => local_account_id < peer_account_id,
    }
}

/// The scale lab: one session close, as the liveness-tail rotation counter
/// reads it (`crate::lab_support`): which side ended it, why, and whether the
/// room had admitted anything here in the last 10 s -- the round-2 deferral
/// window -- which the record fills itself.
#[cfg(feature = "scale-lab")]
fn lab_note_session_end(
    local_account_id: AccountId,
    peer: SessionPeer,
    room_id: RoomId,
    side: crate::lab_support::LabRotationSide,
    reason: crate::lab_support::LabRotationReason,
) {
    crate::lab_support::record_rotation(
        local_account_id,
        peer.member(),
        room_id,
        side,
        reason,
        Instant::now().into_std(),
    );
}

/// Removes every tracked session whose handle already reports finished,
/// logging how it ended at info level and scheduling a retry for each.
/// Awaiting `stop()` here never actually waits on live work: the handle
/// already finished on its own, so this only drains its already-computed
/// result (see [`super::ScopedSyncHandle::stop`]'s own doc for why
/// cancelling an already-finished task is a harmless no-op). How it ended
/// ([`SessionEnd`]) sets the retry's floor, and every end but a transport
/// failure takes the pair out of `recent`: a refusal or a close is not a
/// session this device completed. A session that ran [`HEALTHY_SESSION`]
/// starts its pair's backoff afresh; one that ended sooner goes on with it.
/// After a drop the side whose dial does not win the pair ([`dials_first`])
/// waits at least [`REDIAL_YIELD`] (see the module doc's "Reconnect
/// discipline").
#[expect(
    clippy::too_many_arguments,
    reason = "Reaping updates priorities, retries, recent peers and completion tracking under the same local identity."
)]
async fn reap_finished_sessions(
    recent_limit: usize,
    priorities: &mut PriorityRuntime,
    local_account_id: AccountId,
    local_device_id: DeviceId,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
    retries: &mut impl RetryStore,
    recent: &mut BTreeMap<SessionKey, Instant>,
    completed: &mut BTreeSet<tokio::task::Id>,
) {
    let ended: Vec<SessionSlot> = sessions
        .iter()
        .filter(|(_, entry)| {
            entry.handle.is_finished() || completed.contains(&entry.handle.task_id())
        })
        .map(|(slot, _)| *slot)
        .collect();
    let rooms: BTreeSet<_> = ended.iter().map(|slot| slot.0).collect();
    for slot in ended {
        let key = slot_key(&slot);
        if let Some(entry) = sessions.remove(&slot) {
            completed.remove(&entry.handle.task_id());
            let completion = entry.handle.opening_completion_guard();
            let result = entry.handle.stop().await;
            let survivor = sessions
                .iter()
                .any(|(slot, entry)| slot_key(slot) == key && !entry.handle.is_finished());
            if entry.visit && !survivor {
                priorities.note_visit_end(
                    key,
                    result.is_ok() && completion.exchanged(),
                    Instant::now(),
                );
            }
            let end = SessionEnd::of(&result);
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(end.event());
            // The scale lab's rotation counter: the session ended from the
            // peer's direction, its clean close its own rotation from here.
            #[cfg(feature = "scale-lab")]
            lab_note_session_end(
                local_account_id,
                key.1,
                key.0,
                crate::lab_support::LabRotationSide::Peer,
                match end {
                    SessionEnd::PeerDone => crate::lab_support::LabRotationReason::EndedByPeer,
                    SessionEnd::Busy(_)
                    | SessionEnd::Dormant
                    | SessionEnd::Unauthorized
                    | SessionEnd::Protocol
                    | SessionEnd::Transport => crate::lab_support::LabRotationReason::Other,
                },
            );
            if survivor {
                tracing::info!(
                    account = ?local_account_id,
                    room = ?key.0,
                    peer = ?key.1,
                    outbound = entry.outbound,
                    lasted = ?entry.established.elapsed(),
                    reason = ?end,
                    "scoped session runtime: session ended; another device of the peer stays linked"
                );
                continue;
            }
            let mut floor = end.floor(key.1.is_sibling());
            if !dials_first(local_account_id, local_device_id, key.1)
                && !matches!(end, SessionEnd::Busy(delay) if delay <= SHORT_BUSY)
            {
                floor = Some(floor.map_or(REDIAL_YIELD, |floor| floor.max(REDIAL_YIELD)));
            }
            if end != SessionEnd::Transport {
                recent.remove(&key);
            }
            let healthy = entry.established.elapsed() >= HEALTHY_SESSION;
            let now = Instant::now();
            retry_after_end(retries, key, end, healthy, floor, now);
            let retry = retries.get(&key).copied();
            // The wait the pair's backoff chose, a BUSY run's growth included.
            let next_dial_in =
                retry.map(|retry| retry.next_attempt_at.saturating_duration_since(now));
            tracing::info!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                outbound = entry.outbound,
                lasted = ?entry.established.elapsed(),
                reason = ?end,
                ?result,
                ?floor,
                busy_run = retry.map_or(0, |retry| retry.long_busy.streak),
                ?next_dial_in,
                "scoped session runtime: session ended; scheduling a retry"
            );
            #[cfg(test)]
            if let Some(retry) = retry {
                LONG_BUSY_RUNS
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((local_account_id, key.0, end, retry.long_busy.streak));
            }
        }
    }
    for room in rooms {
        prune_recent_room(recent, room, recent_limit, sessions);
    }
}

/// Stops every tracked session whose peer this device's own state says a
/// kick, ban or leave removed from the session's Space (ADR 0055 plan slice
/// S31b) -- an account that joined there
/// (`hub_room::GovernanceState::has_joined`) and is no current member -- so a
/// denied member stops receiving anything on the admission event for
/// this device admitting its denial; [`reconcile_targets`] never dials it
/// again. The stop is the session's own `DONE` close, written after the
/// frame being written and the denials that removed the peer
/// (`super::join::removal_frames`), so its device learns of its own removal
/// over this very session: whatever else its writer still held for the peer
/// is cut (test round 1, N2, [`super::ScopedSyncHandle::stop_revoked`]).
/// The pair gets no retry. Only a removal this device has admitted counts:
/// a peer it has not seen join yet -- the issuer a freshly redeemed invite is still
/// catching up from -- keeps its session. So does every session of a Space
/// this device's own account left or was removed from: its peers end those
/// once they admit the denial, which that very session may be what carries
/// to them. A session with a sibling is the local account's own, and never
/// ends here.
async fn stop_removed_member_sessions(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
) {
    let rooms: BTreeSet<RoomId> = sessions.keys().map(|slot| slot.0).collect();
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
    for (key, last) in removed {
        if let Some(entry) = sessions.remove(&key) {
            tracing::info!(
                account = ?local_account_id,
                room = ?key.0,
                peer = ?key.1,
                reason = "peer_removed",
                "scoped session runtime: the peer is no longer a member; ending its session"
            );
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(super::metrics::SessionEvent::StoppedPolicy);
            #[cfg(feature = "scale-lab")]
            lab_note_session_end(
                local_account_id,
                key.1,
                key.0,
                crate::lab_support::LabRotationSide::Local,
                crate::lab_support::LabRotationReason::Other,
            );
            entry.handle.retire_removed(last);
        }
    }
}

/// Plan slice S40: stops every tracked session with a device of an account
/// of `blocked`, the local account's blocks (`super::blocks`) -- a clean
/// `DONE` close, with no retry, and the pair leaves `recent`: no pass dials
/// it while the block stands, and its device's own dials are refused.
async fn stop_blocked_member_sessions(
    local_account_id: AccountId,
    blocked: &crate::scoped_room::blocks::BlockedAccounts,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
    recent: &mut BTreeMap<SessionKey, Instant>,
) {
    if blocked.is_empty() {
        return;
    }
    let ended: Vec<SessionSlot> = sessions
        .keys()
        .filter(|slot| slot.1.member().is_some_and(|peer| blocked.contains(&peer)))
        .copied()
        .collect();
    for slot in ended {
        if let Some(entry) = sessions.remove(&slot) {
            tracing::info!(
                account = ?local_account_id,
                room = ?slot.0,
                peer = ?slot.1,
                reason = "peer_blocked",
                "scoped session runtime: the local account blocked the peer; ending its session"
            );
            #[cfg(any(test, feature = "scale-lab"))]
            super::metrics::record_session_event(super::metrics::SessionEvent::StoppedPolicy);
            #[cfg(feature = "scale-lab")]
            lab_note_session_end(
                local_account_id,
                slot.1,
                slot.0,
                crate::lab_support::LabRotationSide::Local,
                crate::lab_support::LabRotationReason::Other,
            );
            entry.handle.retire(false, None);
        }
        recent.remove(&slot_key(&slot));
    }
}

/// Every member session in `room_id` whose peer joined that Space and is no
/// current member of it, per this device's own state: see
/// [`stop_removed_member_sessions`], read off the room's governance.
fn removed_member_sessions(
    app: &Arc<HubApp>,
    room_id: RoomId,
    sessions: &BTreeMap<SessionSlot, SessionEntry>,
) -> Result<Vec<(SessionSlot, Vec<RoomScopedFrame>)>, ScopedRoomError> {
    let state = governance::state(app, room_id)?;
    let mut removed = Vec::new();
    for slot in sessions.keys().filter(|slot| slot.0 == room_id) {
        let Some(peer) = slot
            .1
            .member()
            .filter(|peer| !state.is_member(*peer) && state.has_joined(*peer))
        else {
            continue;
        };
        let last = super::join::removal_frames(app, &state, room_id, peer).unwrap_or_else(|error| {
            tracing::debug!(
                room = ?room_id,
                ?peer,
                ?error,
                "scoped session runtime: reading a removed peer's denials failed; ending its                  session without them"
            );
            Vec::new()
        });
        removed.push((*slot, last));
    }
    Ok(removed)
}
#[allow(clippy::too_many_arguments)]
fn reconcile_targets_with_budget(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    local_device: (DeviceId, u32),
    blocked: &crate::scoped_room::blocks::BlockedAccounts,
    directory: Option<&SpaceDirectoryReduction>,
    sessions: &BTreeSet<SessionKey>,
    outbound_sessions: &BTreeSet<SessionKey>,
    in_flight: &BTreeSet<SessionKey>,
    retries: &impl RetryStore,
    recent: &BTreeMap<SessionKey, Instant>,
    outbound_target_per_room: usize,
    priorities: Option<&PriorityRuntime>,
    now: Instant,
    selected: &BTreeSet<RoomId>,
    outbound_counts: &BTreeMap<RoomId, usize>,
    covers: &mut CoverCache,
    #[cfg(test)] candidate_start: Option<AccountId>,
) -> PassPlan {
    let mut plan = PassPlan::default();

    let room_ids = selected.iter().copied();
    let idle = |key: &SessionKey| {
        !sessions.contains(key)
            && !in_flight.contains(key)
            && retries.get(key).is_none_or(|retry| retry.ready(now))
    };

    for room_id in room_ids {
        let state = match governance::state(app, room_id) {
            Ok(state) => state,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading space state failed; skipping this room"
                );
                if directory.is_some_and(|directory| room_needs_sync(directory, room_id, None))
                    || candidate_needs_sync(app, room_id, None)
                {
                    let siblings = sibling_ring(app, room_id, local_device);
                    plan.targets.extend(sibling_dial(
                        room_id,
                        &siblings,
                        sessions,
                        outbound_sessions,
                        in_flight,
                        retries,
                        &idle,
                    ));
                    bootstrap_hint_dials(
                        app,
                        room_id,
                        directory,
                        local_account_id,
                        blocked,
                        sessions,
                        in_flight,
                        &idle,
                        &mut plan,
                    );
                }
                continue;
            }
        };
        let needs_sync = directory
            .is_some_and(|directory| room_needs_sync(directory, room_id, Some(&state)))
            || candidate_needs_sync(app, room_id, Some(&state));
        let hidden =
            directory.is_some_and(|directory| room_hidden(directory, &state, local_account_id));
        if hidden
            || (state.has_joined(local_account_id)
                && !state.is_member(local_account_id)
                && !needs_sync)
        {
            plan.hidden.insert(room_id);
            continue;
        }
        let member = state.is_member(local_account_id);
        if member || needs_sync {
            let siblings = sibling_ring(app, room_id, local_device);
            plan.targets.extend(sibling_dial(
                room_id,
                &siblings,
                sessions,
                outbound_sessions,
                in_flight,
                retries,
                &idle,
            ));
        }
        if needs_sync {
            bootstrap_hint_dials(
                app,
                room_id,
                directory,
                local_account_id,
                blocked,
                sessions,
                in_flight,
                &idle,
                &mut plan,
            );
        }
        if !member {
            continue;
        }
        let mut candidates = Vec::new();
        let mut candidate_set = BTreeSet::new();
        // Current members only (ADR 0055 plan slice S31b): an account a
        // kick, ban or leave removed is never dialed again, and neither is
        // a blocked one (plan slice S40).
        let start = random_account_key();
        #[cfg(test)]
        let start = candidate_start.unwrap_or(start);
        for (peer_account_id, _) in state.members_from_wrapping(start, CANDIDATE_EXAMINED_BUDGET) {
            if peer_account_id == local_account_id || blocked.contains(&peer_account_id) {
                continue;
            }
            let key = (room_id, SessionPeer::Member(peer_account_id));
            if idle(&key) && !plan.targets.contains(&key) && candidate_set.insert(key) {
                candidates.push(key);
            }
        }
        // ADR 0055 plan slice M11f: the private-channel cover dials first,
        // past the outbound target if it must.
        let cover = match covers.get(app, room_id, local_account_id, &state) {
            Ok(cover) => cover,
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?error,
                    "scoped session runtime: reading the room's private channels failed; \
                     covering none this pass"
                );
                Arc::new(PrivateChannelCover::default())
            }
        };
        for peer in covers.sample_readers(room_id, &cover) {
            let key = (room_id, SessionPeer::Member(peer));
            if peer != local_account_id
                && !blocked.contains(&peer)
                && idle(&key)
                && candidate_set.insert(key)
            {
                candidates.push(key);
            }
        }
        for peer in app
            .scoped_room_runtime
            .viewing()
            .candidate_viewers(room_id, CANDIDATE_EXAMINED_BUDGET)
        {
            let key = (room_id, SessionPeer::Member(peer));
            if peer != local_account_id
                && state.is_member(peer)
                && !blocked.contains(&peer)
                && idle(&key)
                && candidate_set.insert(key)
            {
                candidates.push(key);
            }
        }
        // Yapps realtime: the accounts learned live in an instance this
        // device joined here.
        for peer in app
            .scoped_room_runtime
            .app_live()
            .candidate_peers(room_id, CANDIDATE_EXAMINED_BUDGET)
        {
            let key = (room_id, SessionPeer::Member(peer));
            if peer != local_account_id
                && state.is_member(peer)
                && !blocked.contains(&peer)
                && idle(&key)
                && candidate_set.insert(key)
            {
                candidates.push(key);
            }
        }
        let connected: BTreeSet<AccountId> = sessions
            .iter()
            .chain(in_flight)
            .filter(|key| key.0 == room_id)
            .filter_map(|key| key.1.member())
            .collect();
        let peers: Vec<AccountId> = candidates.iter().filter_map(|key| key.1.member()).collect();
        let recent_at =
            |peer: AccountId| recent.get(&(room_id, SessionPeer::Member(peer))).copied();
        let mut cover_dials = cover.dials(&connected, &peers, recent_at);
        plan.protected.extend(
            cover_dials
                .iter()
                .map(|peer| (room_id, SessionPeer::Member(*peer))),
        );
        // P-PRESENCE-SCALE D2: then the viewer cover of the channel on
        // screen, past the target too.
        let covered: BTreeSet<AccountId> = connected.iter().chain(&cover_dials).copied().collect();
        cover_dials.extend(
            app.scoped_room_runtime
                .viewing()
                .cover_dials(room_id, &covered, &peers),
        );
        // Yapps realtime: then the live cover of each instance joined here.
        let covered: BTreeSet<AccountId> = connected.iter().chain(&cover_dials).copied().collect();
        cover_dials.extend(
            app.scoped_room_runtime
                .app_live()
                .cover_dials(room_id, &covered, &peers),
        );
        plan.preferred.extend(
            cover_dials
                .iter()
                .map(|peer| (room_id, SessionPeer::Member(*peer))),
        );
        candidates.retain(|key| {
            key.1
                .member()
                .is_none_or(|peer| !cover_dials.contains(&peer))
        });
        plan.targets.extend(
            cover_dials
                .iter()
                .map(|peer| (room_id, SessionPeer::Member(*peer))),
        );
        let is_member_in_room = |key: &&SessionKey| key.0 == room_id && !key.1.is_sibling();
        let held_for_room = outbound_counts.get(&room_id).copied().unwrap_or(0)
            + in_flight.iter().filter(is_member_in_room).count()
            + cover_dials.len();
        let target = if app.serving_only() {
            seeder_outbound_target(app.scoped_rooms().is_mirrored(room_id))
        } else {
            priorities
                .and_then(|priorities| priorities.allocation(app, room_id))
                .map(|allocation| {
                    allocation
                        .outbound_target
                        .max(usize::from(allocation.visit_only))
                })
                .unwrap_or_else(|| {
                    app.scoped_room_runtime
                        .viewing()
                        .outbound_target(room_id, outbound_target_per_room)
                })
        };
        let remaining = target.saturating_sub(held_for_room);
        if remaining == 0 {
            continue;
        }
        let (mut recent_first, mut rest): (Vec<_>, Vec<_>) = candidates
            .into_iter()
            .partition(|key| recent.contains_key(key));
        recent_first.sort_by_key(|key| Reverse(recent.get(key).copied()));
        shuffle_randomly(&mut rest);
        let hints = presence_now_ms().map_or_else(BTreeMap::new, |now_ms| {
            let accounts: Vec<_> = rest.iter().filter_map(|key| key.1.member()).collect();
            app.scoped_room_runtime
                .space_presence()
                .dial_hints(room_id, &accounts, now_ms)
        });
        rest.sort_by_key(|key| dial_rank(key.1.member().and_then(|account| hints.get(&account))));
        recent_first.extend(rest);
        // Only these candidates and the covered peers are ever asked about.
        let asked: BTreeSet<AccountId> = recent_first
            .iter()
            .filter_map(|key| key.1.member())
            .chain(covered.iter().copied())
            .collect();
        let mirrors = app.scoped_rooms().mirrored_among(room_id, &asked);
        if !mirrors.is_empty() {
            // Never replace an available non-mirror safety link with a hint.
            // Small B2 allocations/visits stay non-mirror; this does not enlarge
            // their budget or claim an impossible universal two-link floor.
            let non_mirror_held = covered
                .iter()
                .filter(|account| !mirrors.contains(*account))
                .count();
            let needed = 2usize.saturating_sub(non_mirror_held).min(remaining);
            let (mut plain, mut mirrored): (Vec<_>, Vec<_>) =
                recent_first.into_iter().partition(|key| {
                    key.1
                        .member()
                        .is_none_or(|account| !mirrors.contains(&account))
                });
            let reserved = needed.min(plain.len());
            let mut ranked: Vec<_> = plain.drain(..reserved).collect();
            ranked.append(&mut mirrored);
            ranked.append(&mut plain);
            recent_first = ranked;
        }
        plan.targets
            .extend(recent_first.into_iter().take(remaining));
    }
    plan
}

/// ADR 0055 plan slice S37d: the local account's other active devices, by
/// device id, starting after `local_device` and wrapping around -- the
/// order every device of the account dials its siblings in, so each dials
/// the next one along and together they form a ring rather than pairs.
/// Read once per pass into `ring`; none when the authority cannot be read.
fn sibling_ring(
    app: &Arc<HubApp>,
    room_id: RoomId,
    local_device: (DeviceId, u32),
) -> Vec<DeviceId> {
    let siblings = match app
        .scoped_rooms()
        .sibling_devices(room_id, local_device.0, local_device.1)
    {
        Ok(siblings) => siblings,
        Err(error) => {
            tracing::debug!(?room_id, ?error, "sibling authority is not ready");
            return Vec::new();
        }
    };
    let (before, after): (Vec<DeviceId>, Vec<DeviceId>) = siblings
        .into_iter()
        .map(|(id, _)| id)
        .partition(|id| *id < local_device.0);
    after.into_iter().chain(before).collect()
}

/// ADR 0055 plan slice S37d: the sibling dial `room_id` needs this pass, if
/// any: none while an outbound session with a sibling is live or being
/// dialed there, else the one of `siblings` whose dials failed the least,
/// the first in ring order of several, with no session, no dial and no retry
/// to wait out: an offline one's short first waits end while the next one's
/// dial still runs, and it must not take the turn of an online one not yet
/// tried. Sessions a sibling dialed in
/// are all accepted and none displaces another ([`SessionPeer`]), so every
/// device keeps one outbound sibling session per Space and the account's
/// devices stay connected however many there are. A device already joined
/// to a sibling by a session one dialed in skips every sibling a dial ever
/// failed to (`retries`): an offline one is not redialed every few seconds
/// while the account's devices stay connected without it, and it dials in
/// itself once it is back.
fn sibling_dial(
    room_id: RoomId,
    siblings: &[DeviceId],
    sessions: &BTreeSet<SessionKey>,
    outbound_sessions: &BTreeSet<SessionKey>,
    in_flight: &BTreeSet<SessionKey>,
    retries: &impl RetryStore,
    idle: &impl Fn(&SessionKey) -> bool,
) -> Option<SessionKey> {
    let in_room = |(key_room_id, peer): &SessionKey| *key_room_id == room_id && peer.is_sibling();
    if outbound_sessions.iter().chain(in_flight).any(in_room) {
        return None;
    }
    let joined = sessions.iter().any(in_room);
    siblings
        .iter()
        .map(|device_id| (room_id, SessionPeer::Sibling(*device_id)))
        .filter(|key| idle(key) && !(joined && retries.get(key).is_some()))
        .min_by_key(|key| retries.get(key).map_or(0, |retry| retry.attempts))
}

/// Dials, at the endpoint it joined through, the issuer of each Space this device joined
/// lately and holds nothing of yet ([`registry::ScopedRoomRuntime::joining_issuers`]): a
/// newcomer whose join session ended before its history came never waits on a member to dial
/// it. Once no session of the Space is live or being dialed, with the pair's usual backoff;
/// the history's first record, or the entry's age, ends it.
fn joining_dials(
    app: &Arc<HubApp>,
    sessions: &BTreeSet<SessionKey>,
    in_flight: &BTreeSet<SessionKey>,
    retries: &impl RetryStore,
    now: Instant,
    plan: &mut PassPlan,
) {
    for (room_id, issuer, endpoint) in app.scoped_room_runtime.joining_issuers() {
        // A join is through another account's device, never a sibling: the key is a member's.
        debug_assert!(
            app.scoped_rooms()
                .local_account_id()
                .is_ok_and(|local| local != issuer),
            "a Space is joined through another account's device"
        );
        let holds_nothing = governance::state(app, room_id)
            .is_ok_and(|state| state.genesis_operation_id().is_none());
        let key = (room_id, SessionPeer::Member(issuer));
        let busy = sessions
            .iter()
            .chain(in_flight)
            .chain(&plan.targets)
            .any(|(busy_room_id, _)| *busy_room_id == room_id);
        if !holds_nothing || busy || retries.get(&key).is_some_and(|retry| !retry.ready(now)) {
            continue;
        }
        plan.hints.insert(key, endpoint);
        plan.targets.push(key);
    }
}

/// ADR 0055 plan slice S37d: marks `room_id`, a Space that needs sync, as
/// bootstrapping in `plan`, and dials the members its directory records
/// hint at, at the endpoints they name, once no sibling is left to try --
/// each waits out a retry, or the account has none -- and no session of the
/// Space is live or being dialed. A hinted member of `blocked` is never
/// dialed (plan slice S40). 0.0.1 test #63: a Space whose records hint at
/// nobody -- one the account created before any member joined, say -- dials
/// up to [`MAX_FRIEND_BOOTSTRAP_DIALS`] of the account's accepted friends
/// instead, each pass the next idle ones, so a restored device whose own
/// devices are gone still finds a member: a member answers it as one, anyone
/// else as for a Space it does not know.
#[allow(clippy::too_many_arguments)]
fn bootstrap_hint_dials(
    app: &Arc<HubApp>,
    room_id: RoomId,
    directory: Option<&SpaceDirectoryReduction>,
    local_account_id: AccountId,
    blocked: &crate::scoped_room::blocks::BlockedAccounts,
    sessions: &BTreeSet<SessionKey>,
    in_flight: &BTreeSet<SessionKey>,
    idle: &impl Fn(&SessionKey) -> bool,
    plan: &mut PassPlan,
) {
    plan.bootstrapping.insert(room_id);
    let busy = sessions
        .iter()
        .chain(in_flight)
        .chain(&plan.targets)
        .any(|(busy_room_id, peer)| *busy_room_id == room_id && peer.is_sibling())
        || sessions
            .iter()
            .any(|(session_room_id, _)| *session_room_id == room_id);
    if busy {
        return;
    }
    let dialable = |account_id: AccountId, targets: &[SessionKey]| {
        let key = (room_id, SessionPeer::Member(account_id));
        (account_id != local_account_id
            && !blocked.contains(&account_id)
            && idle(&key)
            && !targets.contains(&key))
        .then_some(key)
    };
    let mut hinted = false;
    // Rank 35: a Space a words-only restore learned is fetched from the members its sources
    // hint at, as one the directory lists.
    let candidates = crate::account_restore::spaces::candidates_for(app, room_id);
    let listed = directory
        .map(|directory| room_directory_entries(directory, room_id))
        .unwrap_or_default()
        .iter()
        .flat_map(|entry| entry.bootstrap.as_slice().iter().copied());
    let recovered = candidates
        .iter()
        .flat_map(|(_, hints)| hints.iter().copied());
    for (account_id, endpoint_id) in listed.chain(recovered) {
        hinted |= account_id != local_account_id;
        if let Some(key) = dialable(account_id, &plan.targets) {
            plan.hints.insert(key, endpoint_id);
            plan.targets.push(key);
        }
    }
    if hinted {
        return;
    }
    let friends = crate::account_restore::friends::accepted_contacts(app, local_account_id)
        .unwrap_or_default();
    let mut dialed = 0;
    for friend in friends {
        if dialed == MAX_FRIEND_BOOTSTRAP_DIALS {
            break;
        }
        if let Some(key) = dialable(friend, &plan.targets) {
            plan.targets.push(key);
            dialed += 1;
        }
    }
}

/// A simultaneous authenticated inbound opening can win the double-dial.
/// The temporary visit follows that real canonical handle, retaining the
/// current opening-completion guard rather than crediting the failed dial.
/// Only that handle: a dial that installed (`reached`) adopts the session
/// with the device it reached -- its own, or the inbound one that won in
/// its place; a lost dial names no device, so it adopts only an inbound
/// session the peer opened since it started. Another device's persistent
/// session, or this device's own targeted dial, never becomes the visit.
fn adopt_canonical_visit(
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
    key: SessionKey,
    reached: Option<DeviceId>,
    dial_started: Option<Instant>,
) -> bool {
    let (first, last) = room_session_bounds(key.0);
    let Some((_, entry)) = sessions.range_mut(first..=last).find(|(slot, entry)| {
        slot_key(slot) == key
            && !entry.handle.is_finished()
            && match reached {
                Some(device) => slot.2 == device,
                None => !entry.outbound && dial_started.is_some_and(|at| entry.established >= at),
            }
    }) else {
        return false;
    };
    entry.visit = true;
    true
}

/// ADR 0055 plan slice S34f: the members `introductions` would dial but for a dial to them
/// already in flight (`dialing`) -- the ones whose introduction stands on that dial.
fn introductions_found_dialing(
    introductions: &[Introduction],
    local_account_id: AccountId,
    blocked: &crate::scoped_room::blocks::BlockedAccounts,
    sessions: &BTreeSet<SessionKey>,
    dialing: &BTreeSet<SessionKey>,
) -> BTreeSet<SessionKey> {
    introductions
        .iter()
        .flat_map(|Introduction { room_id, accounts }| {
            accounts
                .iter()
                .filter(move |account| **account != local_account_id && !blocked.contains(account))
                .map(move |account| (*room_id, SessionPeer::Member(*account)))
                .filter(move |key| !sessions.contains(key))
                .take(MAX_INTRODUCTIONS_PER_OPERATION)
                .filter(move |key| dialing.contains(key))
        })
        .collect()
}

/// ADR 0055 plan slice S34f: the dials `introductions` asks for, in order
/// (see [`ScopedIntroductions`]): of each introduction's accounts, the first
/// [`MAX_INTRODUCTIONS_PER_OPERATION`] that are neither the local account
/// nor of `blocked` (plan slice S40) and that this device holds no session
/// with (`sessions`) and is not dialing already (`in_flight`, or an earlier
/// introduction of this pass). A room's session cap applies to them
/// afterwards, as to every dial of the pass; retry cooldowns and the
/// outbound target do not.
fn introduction_dials(
    introductions: Vec<Introduction>,
    local_account_id: AccountId,
    blocked: &crate::scoped_room::blocks::BlockedAccounts,
    sessions: &BTreeSet<SessionKey>,
    in_flight: &BTreeSet<SessionKey>,
) -> Vec<SessionKey> {
    let mut dials: Vec<SessionKey> = Vec::new();
    for Introduction { room_id, accounts } in introductions {
        let mut introduced = 0;
        for peer_account_id in accounts {
            if introduced == MAX_INTRODUCTIONS_PER_OPERATION {
                break;
            }
            let key = (room_id, SessionPeer::Member(peer_account_id));
            if peer_account_id == local_account_id
                || blocked.contains(&peer_account_id)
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
/// the returned ones as in flight. Sessions with siblings are no member
/// sessions (ADR 0055 plan slice S37d): never rotated, never counted. No
/// account of `blocked` is drawn (plan slice S40). SYNC-ROBUST: a room this
/// device lags on (`super::gossip::ScopedGossipRoom::is_leaf`) rotates
/// nothing, and `run` rotates only with a dial token in hand.
#[allow(clippy::too_many_arguments)]
async fn rotate_sessions(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    blocked: &crate::scoped_room::blocks::BlockedAccounts,
    sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
    recent: &mut BTreeMap<SessionKey, Instant>,
    in_flight: &BTreeSet<SessionKey>,
    retries: &impl RetryStore,
    outbound_target: usize,
    now: Instant,
    covers: &mut CoverCache,
    rotation_room: Option<RoomId>,
    serving: &ServingSessions,
) -> Vec<SessionKey> {
    let mut dials = Vec::new();
    for room_id in rotation_room.into_iter() {
        let room_sessions: Vec<RoomSession> = sessions
            .iter()
            .filter(|((session_room_id, _, _), entry)| {
                *session_room_id == room_id && !entry.handle.is_finished()
            })
            .filter_map(|((_, peer, _), entry)| {
                Some(RoomSession {
                    peer: peer.member()?,
                    outbound: entry.outbound,
                    established: entry.established,
                })
            })
            .collect();
        let outbound_held = room_sessions
            .iter()
            .filter(|session| session.outbound)
            .count()
            + in_flight
                .iter()
                .filter(|key| key.0 == room_id && !key.1.is_sibling())
                .count();
        if !rotation_allowed(peers_of(&room_sessions), outbound_held, outbound_target) {
            continue;
        }
        // SYNC-ROBUST: overload changes rates, never topology -- a device
        // lagging on the room's admissions rotates nothing there.
        let lagging = app
            .scoped_room_runtime
            .gossip_room(app, room_id)
            .is_ok_and(|room| room.is_leaf());
        if lagging {
            continue;
        }
        let state = match governance::state(app, room_id) {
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
            .members_from_wrapping(random_account_key(), CANDIDATE_EXAMINED_BUDGET)
            .map(|(peer_account_id, _)| peer_account_id)
            .filter(|peer_account_id| {
                let key = (room_id, SessionPeer::Member(*peer_account_id));
                *peer_account_id != local_account_id
                    && !blocked.contains(peer_account_id)
                    && live_session(&*sessions, key).is_none()
                    && !in_flight.contains(&key)
                    && retries.get(&key).is_none_or(|retry| retry.ready(now))
            })
            .collect();
        shuffle_randomly(&mut newcomers);
        let Some(&newcomer) = newcomers.first() else {
            continue;
        };
        let cover = match covers.get(app, room_id, local_account_id, &state) {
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
        let key = (room_id, SessionPeer::Member(victim));
        let (first, last) = room_session_bounds(room_id);
        let busy = serving.needed(key, now)
            || sessions.range(first..=last).any(|(slot, entry)| {
                slot_key(slot) == key && session_busy(serving, *slot, Some(entry), now)
            });
        if busy {
            continue;
        }
        let closed: Vec<SessionSlot> = sessions
            .iter()
            .filter(|(slot, entry)| slot_key(slot) == key && entry.outbound)
            .map(|(slot, _)| *slot)
            .collect();
        for slot in closed {
            if let Some(entry) = sessions.remove(&slot) {
                tracing::info!(
                    account = ?local_account_id,
                    room = ?room_id,
                    peer = ?victim,
                    ?newcomer,
                    reason = "rotation",
                    "scoped session runtime: rotating the oldest outbound session to a random \
                     member"
                );
                #[cfg(any(test, feature = "scale-lab"))]
                super::metrics::record_session_event(super::metrics::SessionEvent::StoppedRotation);
                #[cfg(feature = "scale-lab")]
                lab_note_session_end(
                    local_account_id,
                    SessionPeer::Member(victim),
                    room_id,
                    crate::lab_support::LabRotationSide::Local,
                    crate::lab_support::LabRotationReason::RotateSessions,
                );
                entry.handle.retire(false, None);
            }
        }
        recent.remove(&key);
        dials.push((room_id, SessionPeer::Member(newcomer)));
    }
    dials
}

/// ADR 0055 plan slice M11h: whether a room holding live sessions with
/// `sessions` accounts (plan slice S37d: an account's devices count once),
/// `outbound_held` of them dialed by this device or being dialed,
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
    if !rotation_allowed(peers_of(sessions), outbound_held, outbound_target) {
        return None;
    }
    let connected: BTreeSet<AccountId> = sessions.iter().map(|session| session.peer).collect();
    sessions
        .iter()
        .filter(|session| session.outbound && !cover.needs(&connected, session.peer))
        .min_by_key(|session| (session.established, session.peer))
        .map(|session| session.peer)
}

/// ADR 0055 plan slice S37d: how many accounts `sessions`, one room's member
/// sessions, are with -- an account's devices counting once.
fn peers_of(sessions: &[RoomSession]) -> usize {
    sessions
        .iter()
        .map(|session| session.peer)
        .collect::<BTreeSet<_>>()
        .len()
}

/// ADR 0055 plan slice M11h: the wait until this device's next session
/// rotation: [`SESSION_ROTATION_PERIOD`], doubled for each of `quiet`
/// rotations since the routes last changed, at most
/// [`SESSION_ROTATION_DOUBLINGS`] times (B8), plus a uniformly random share of
/// [`SESSION_ROTATION_JITTER`], drawn from OS entropy; none of it should
/// that fail, as [`schedule_retry`]'s own jitter falls back.
pub(super) fn rotation_delay(quiet: u32) -> Duration {
    let period = SESSION_ROTATION_PERIOD * (1 << quiet.min(SESSION_ROTATION_DOUBLINGS));
    let mut entropy = OsEntropy;
    let mut bytes = [0_u8; 8];
    if entropy.fill(&mut bytes).is_err() {
        return period;
    }
    let share = u64::from_le_bytes(bytes) as f64 / u64::MAX as f64;
    period + SESSION_ROTATION_JITTER.mul_f64(share)
}

/// B8/F7: notes real traffic -- an admitted operation or a new session --
/// in some Space: the quiet rotations since the routes last changed start
/// over, and a rotation already scheduled far out is brought to one short
/// period from now rather than left there.
pub(super) fn note_rotation_traffic(quiet: &mut u32, rotate_at: &mut Option<Instant>) {
    if *quiet == 0 {
        return;
    }
    *quiet = 0;
    let short = Instant::now() + rotation_delay(0);
    *rotate_at = rotate_at.map(|due| due.min(short));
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
/// Where a dial candidate ranks by what presence knows of it: online first,
/// then the most recently seen, then the rest.
fn dial_rank(hint: Option<&(bool, Option<u64>)>) -> (u8, Reverse<u64>) {
    match hint {
        Some((true, _)) => (0, Reverse(0)),
        Some((false, Some(seen))) => (1, Reverse(*seen)),
        _ => (2, Reverse(0)),
    }
}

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

/// Schedules `key`'s retry after a session that ended `end` with `floor` (see
/// [`reap_finished_sessions`]): a healthy session starts the backoff afresh, and a long BUSY
/// end raises the floor by its run ([`long_busy_floor`]). A short BUSY keeps its own floor.
fn retry_after_end(
    retries: &mut impl RetryStore,
    key: SessionKey,
    end: SessionEnd,
    healthy: bool,
    floor: Option<Duration>,
    now: Instant,
) {
    let previous = retries
        .get(&key)
        .map_or_else(LongBusy::default, |retry| retry.long_busy);
    let short = end == SessionEnd::Busy(SHORT_BUSY);
    let run = if healthy {
        LongBusy::default()
    } else {
        LongBusy {
            short: if short {
                previous.short.saturating_add(1)
            } else {
                0
            },
            ..previous.after(end)
        }
    };
    let floor = match end {
        SessionEnd::Busy(delay) if delay >= LONG_BUSY => {
            let grown = long_busy_floor(run.streak);
            Some(floor.map_or(grown, |floor| floor.max(grown)))
        }
        _ => floor,
    };
    if healthy {
        retries.remove(&key);
    }
    // A governance catch-up's BUSY names when to come back: the pair redials then, with a
    // little jitter, and its general backoff neither grows nor counts the attempt. Only the
    // long BUSY run above lengthens repeated long ones, and a short run past its first few
    // backs off as usual. The two values are the catch-up's own (`super::join`'s
    // `JOIN_NOT_READY_RETRY_AFTER_MS` and `JOIN_WORK_BUSY_RETRY_AFTER_MS`): a BUSY of any other
    // length is no catch-up's.
    if let SessionEnd::Busy(hint) = end
        && ((hint == SHORT_BUSY && run.short <= SHORT_BUSY_AT_HINT) || hint == LONG_BUSY)
    {
        let attempts = retries.get(&key).map_or(0, |retry| retry.attempts);
        let base = floor.unwrap_or(hint);
        retries.insert(
            key,
            RetryState {
                attempts,
                next_attempt_at: now + base + full_jitter(base / CATCH_UP_BUSY_JITTER_DIVISOR),
                long_busy: run,
            },
        );
        return;
    }
    schedule_retry(retries, key, now, floor);
    if let Some(mut state) = retries.get(&key).copied() {
        state.long_busy = run;
        retries.insert(key, state);
    }
}

/// Records `key`'s next attempt time (see the module doc's "Reconnect
/// discipline"): full jitter over a ceiling of [`REDIAL_BACKOFF_BASE`]
/// doubled for every retry the pair already took, at most
/// [`REDIAL_BACKOFF_CAP`], drawn from OS entropy -- every test here asserts
/// a bound on the delay, never an exact value. `floor` -- what the pair's
/// last session's end asks for ([`SessionEnd::floor`]), or [`REDIAL_YIELD`]
/// -- is a floor on the delay: the next attempt waits for whichever of it
/// and the drawn delay is longer.
fn schedule_retry(
    retries: &mut impl RetryStore,
    key: SessionKey,
    now: Instant,
    floor: Option<Duration>,
) {
    let attempts = retries.get(&key).map_or(0, |retry| retry.attempts);
    let doubling = 1_u32.checked_shl(attempts).unwrap_or(u32::MAX);
    let ceiling = REDIAL_BACKOFF_BASE
        .saturating_mul(doubling)
        .min(REDIAL_BACKOFF_CAP);
    let delay = full_jitter(ceiling);
    let delay = floor.map_or(delay, |floor| delay.max(floor));
    let long_busy = retries
        .get(&key)
        .map_or_else(LongBusy::default, |retry| retry.long_busy);
    retries.insert(
        key,
        RetryState {
            attempts: attempts.saturating_add(1),
            next_attempt_at: now + delay,
            long_busy,
        },
    );
}

/// A uniformly random delay from zero to `ceiling`, drawn from OS entropy:
/// full jitter, so pairs that dropped together do not redial in lockstep.
/// `ceiling` itself should drawing fail (practically unreachable -- see
/// [`OsEntropy`]'s own doc), the conservative way to fall back.
fn full_jitter(ceiling: Duration) -> Duration {
    let ceiling_ms = u64::try_from(ceiling.as_millis()).unwrap_or(u64::MAX);
    let mut entropy = OsEntropy;
    let mut bytes = [0_u8; 8];
    if entropy.fill(&mut bytes).is_err() {
        return ceiling;
    }
    Duration::from_millis(u64::from_le_bytes(bytes) % ceiling_ms.saturating_add(1))
}

/// Why an ordinary outbound attempt established nothing: every endpoint of
/// the peer refused the session protocol with a confirmed refusal (D7), dials
/// of the soonest blocked for the duration it carries, or anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OutboundAttemptFailure {
    PeerLacksProtocol(Duration),
    /// Audit NET-02 follow-up: the handshake was refused `BUSY` -- the
    /// peer had no room to receive this device's authority, or this device
    /// none for the peer's -- asking for this long before the next dial.
    Busy(Duration),
    Other,
}

/// [`run_outbound_attempt_toward`] toward each device of the peer, or
/// `hint` alone: what the route tests drive directly.
#[cfg(test)]
pub(super) async fn run_outbound_attempt(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    key: SessionKey,
    hint: Option<IrohEndpointId>,
) -> Result<ScopedSyncHandle, OutboundAttemptFailure> {
    let toward = hint.map_or(DialToward::AnyDevice, DialToward::Hint);
    run_outbound_attempt_toward(app, dialer, device, local_account_id, key, toward).await
}

/// Which of a peer's devices one outbound attempt dials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialToward {
    /// Each of its active devices in turn, a member's in random order.
    AnyDevice,
    /// The bare endpoint a reconcile plan names.
    Hint(IrohEndpointId),
    /// SW-4b: this one active device of a member, by its signed routes; a
    /// sibling peer names its device already.
    Device(DeviceId),
}

/// The log line one failed sibling dial leaves: INFO when it is the first
/// failure of the pair's backoff window, DEBUG for every retry after it.
/// `attempts` is the pair's retry count before this failure, so the count
/// the line names is one past it.
fn log_sibling_dial_failure(
    local_account_id: AccountId,
    key: SessionKey,
    attempts: u32,
    floor: Option<Duration>,
) {
    if !key.1.is_sibling() {
        return;
    }
    if attempts == 0 {
        tracing::info!(
            account = ?local_account_id,
            room = ?key.0,
            peer = ?key.1,
            ?floor,
            "scoped session runtime: a sibling is unreachable; backing off"
        );
    } else {
        tracing::debug!(
            account = ?local_account_id,
            room = ?key.0,
            peer = ?key.1,
            attempt = attempts.saturating_add(1),
            ?floor,
            "scoped session runtime: a sibling retry failed"
        );
    }
}

/// The one INFO line a sibling pair leaves when a dial answers after its
/// backoff window's failures.
fn log_sibling_reconnected(local_account_id: AccountId, key: SessionKey, attempts: u32) {
    if key.1.is_sibling() && attempts > 0 {
        tracing::info!(
            account = ?local_account_id,
            room = ?key.0,
            peer = ?key.1,
            attempts,
            "scoped session runtime: a sibling is reachable again"
        );
    }
}

/// The one INFO line a sibling pair leaves when its parked backoff window is
/// reset without a connection: a route change, a push wake or a local post.
fn log_sibling_window_reset(key: SessionKey, attempts: u32) {
    if key.1.is_sibling() {
        tracing::info!(
            room = ?key.0,
            peer = ?key.1,
            attempts,
            "scoped session runtime: a sibling backoff window was reset"
        );
    }
}

/// Multi-account Seeder (decision 2026-11-20): how many outbound sessions a serving-only
/// app keeps in a Space: the off-screen target in a Space its owner mirrors, none elsewhere,
/// where it only answers whoever dials it.
pub(super) const fn seeder_outbound_target(mirrored: bool) -> usize {
    if mirrored {
        super::viewing::OFF_SCREEN_OUTBOUND_TARGET
    } else {
        0
    }
}

/// [`run_outbound_attempt_inner`] within the seeder budget's session permits: a seeder with
/// none left dials nothing now, and the permit stays with the session it establishes.
async fn run_outbound_attempt_toward(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    key: SessionKey,
    toward: DialToward,
) -> Result<ScopedSyncHandle, OutboundAttemptFailure> {
    let Ok(permit) = app.scoped_room_runtime.seeder_session_permit() else {
        return Err(OutboundAttemptFailure::Other);
    };
    let mut handle =
        run_outbound_attempt_inner(app, dialer, device, local_account_id, key, toward).await?;
    handle.hold_seeder_permit(permit);
    Ok(handle)
}

/// One outbound attempt: resolve the peer's endpoints, dial and handshake
/// (bounded by [`SCOPED_SESSION_ESTABLISH_DEADLINE`]), then hand the
/// established session to [`spawn_scoped_sync`]. Fails with
/// [`OutboundAttemptFailure::Other`] for every failure mode alike (no
/// endpoint known yet, dial failure, handshake failure, the deadline): every
/// one of them is equally "try again later", per the module doc's own
/// reasoning -- all but the one below.
///
/// ADR 0055 plan slice S37d: a member's active devices are tried in a fresh
/// random order, each until one answers, so every device of the account is
/// reached in time, not only its first -- each but the last within
/// [`ENDPOINT_DIAL_CAP`], so one that never answers leaves the deadline to the
/// rest; a sibling is dialed at its own
/// device's endpoint; [`DialToward::Hint`] is the endpoint a directory record names for a
/// Space being fetched, dialed as it is -- the handshake still has to
/// authenticate the peer the attempt names.
///
/// P-FORWARD-COMPAT D7: an attempt where every endpoint of the peer refused
/// the session protocol with a confirmed refusal fails as
/// [`OutboundAttemptFailure::PeerLacksProtocol`], the one failure the
/// scheduler does not retry on its backoff; every other, an unconfirmed
/// refusal included, is [`OutboundAttemptFailure::Other`].
///
/// SW-4b: `toward` names which of the peer's devices it dials
/// ([`DialToward`]).
async fn run_outbound_attempt_inner(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    key: SessionKey,
    toward: DialToward,
) -> Result<ScopedSyncHandle, OutboundAttemptFailure> {
    let (room_id, peer) = key;
    let use_cases = app.scoped_rooms();
    let resolved = match (toward, peer) {
        (DialToward::Hint(hint), _) => Ok(vec![hint]),
        (DialToward::Device(target), SessionPeer::Member(account_id)) => use_cases
            .peer_active_devices(room_id, account_id)
            .map(|devices| {
                devices
                    .into_iter()
                    .filter(|(device_id, _)| *device_id == target)
                    .map(|(_, endpoint_id)| endpoint_id)
                    .collect()
            }),
        (_, SessionPeer::Sibling(sibling)) => use_cases
            .sibling_devices(room_id, device.device_id(), device.generation())
            .map(|siblings| {
                siblings
                    .into_iter()
                    .filter(|(device_id, _)| *device_id == sibling)
                    .map(|(_, endpoint_id)| endpoint_id)
                    .collect()
            }),
        (DialToward::AnyDevice, SessionPeer::Member(account_id)) => use_cases
            .peer_active_endpoint_ids(room_id, account_id)
            .map(|mut endpoints| {
                shuffle_randomly(&mut endpoints);
                endpoints
            }),
    };
    let endpoint_ids = match resolved {
        Ok(endpoint_ids) => endpoint_ids,
        Err(error) => {
            tracing::warn!(
                account = ?local_account_id,
                room = ?room_id,
                ?peer,
                ?error,
                "scoped session runtime: reading a peer's endpoints failed"
            );
            return Err(OutboundAttemptFailure::Other);
        }
    };
    if endpoint_ids.is_empty() {
        tracing::debug!(
            account = ?local_account_id,
            room = ?room_id,
            ?peer,
            "scoped session runtime: no endpoint known for the peer yet"
        );
        return Err(OutboundAttemptFailure::Other);
    }

    // Audit NET-02: what the handshakes' authority exchanges earn stretches
    // both the per-endpoint cap and the whole attempt's deadline.
    let allowance = AuthorityAllowance::default();
    let dial_each = async {
        let last = endpoint_ids.len().saturating_sub(1);
        // Every endpoint dialed refused the session protocol with a confirmed
        // refusal: the shortest block left; `None` once one failed otherwise.
        let mut blocked: Option<Option<Duration>> = None;
        // The longest `BUSY` refusal any endpoint answered, should no other
        // establish a session.
        let mut busy: Option<Duration> = None;
        for (index, endpoint_id) in endpoint_ids.into_iter().enumerate() {
            let remote = match (toward, peer) {
                (
                    DialToward::AnyDevice | DialToward::Device(_),
                    SessionPeer::Member(peer_account_id),
                ) => ordinary_member_destination(
                    &app,
                    local_account_id,
                    room_id,
                    peer_account_id,
                    endpoint_id,
                ),
                // Rank 35: a Space a words-only restore learned names where its hinted
                // members were; the bare endpoint id otherwise.
                (DialToward::Hint(_), _) => {
                    recovered_hint_destination(&app, dialer.as_ref(), endpoint_id)
                        .map_err(OrdinaryMemberDestinationError::from)
                }
                _ => endpoint_addr_from_device_route(endpoint_id, None)
                    .map_err(OrdinaryMemberDestinationError::from),
            };
            let remote = match remote {
                Ok(remote) => remote,
                Err(error) => {
                    tracing::debug!(
                        account = ?local_account_id,
                        room = ?room_id,
                        ?peer,
                        ?error,
                        "scoped session runtime: a peer's endpoint route is unusable"
                    );
                    blocked = Some(None);
                    continue;
                }
            };
            let dial = dial_and_handshake(
                &app,
                &dialer,
                &device,
                local_account_id,
                key,
                remote,
                &allowance,
            );
            // An endpoint that never answers must not use up the deadline the
            // peer's other devices need: each but the last gets
            // `ENDPOINT_DIAL_CAP`, the last whatever the deadline leaves.
            let established = if index < last {
                allowance
                    .bound(ENDPOINT_DIAL_CAP, dial)
                    .await
                    .unwrap_or(Err(OutboundAttemptFailure::Other))
            } else {
                dial.await
            };
            match established {
                Ok(established) => return Ok(established),
                Err(failure) => {
                    let so_far = blocked.unwrap_or(Some(Duration::MAX));
                    blocked = Some(match failure {
                        OutboundAttemptFailure::PeerLacksProtocol(block) => {
                            so_far.map(|so_far| so_far.min(block))
                        }
                        OutboundAttemptFailure::Busy(retry_after) => {
                            busy = Some(busy.map_or(retry_after, |busy| busy.max(retry_after)));
                            None
                        }
                        OutboundAttemptFailure::Other => None,
                    });
                }
            }
        }
        Err(match (blocked.flatten(), busy) {
            (Some(block), _) => OutboundAttemptFailure::PeerLacksProtocol(block),
            (None, Some(retry_after)) => OutboundAttemptFailure::Busy(retry_after),
            (None, None) => OutboundAttemptFailure::Other,
        })
    };
    let outcome = allowance
        .bound(SCOPED_SESSION_ESTABLISH_DEADLINE, dial_each)
        .await;
    match outcome {
        Some(Ok((link, session))) => Ok(spawn_scoped_sync(app, link, session, device)),
        Some(Err(failure)) => {
            if peer.is_sibling() {
                tracing::debug!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?peer,
                    ?failure,
                    "scoped session runtime: dial or handshake did not establish a session"
                );
            } else {
                tracing::info!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?peer,
                    ?failure,
                    "scoped session runtime: dial or handshake did not establish a session"
                );
            }
            Err(failure)
        }
        None => {
            if peer.is_sibling() {
                tracing::debug!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?peer,
                    "scoped session runtime: dial and handshake exceeded the establishment deadline"
                );
            } else {
                tracing::info!(
                    account = ?local_account_id,
                    room = ?room_id,
                    ?peer,
                    "scoped session runtime: dial and handshake exceeded the establishment deadline"
                );
            }
            Err(OutboundAttemptFailure::Other)
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum OrdinaryMemberDestinationError {
    #[error(transparent)]
    Scoped(#[from] ScopedRoomError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    PeerDestination(#[from] hub_store::PeerDestinationStoreError),
    #[error(transparent)]
    Endpoint(#[from] EndpointHintError),
    #[error("the scoped peer endpoint is no longer active")]
    EndpointNotActive,
    #[error("the current time is unavailable")]
    ClockUnavailable,
}

/// Recover fresh signed hints independently of Iroh's transient address cache.
/// A Space member without a current card keeps endpoint-only discovery; once a
/// matching card exists, any authority rejection, or conflicting signed routes,
/// prevent that dial. A route that merely expired -- routes reach contacts only
/// on demand, so a contact's stored one is often stale -- leaves the endpoint
/// the Space's governance still names active, dialed by its id alone, as a
/// member without a card is (the DM delivery path's rule, P1.7).
fn ordinary_member_destination(
    app: &Arc<HubApp>,
    local_account_id: AccountId,
    room_id: RoomId,
    peer_account_id: AccountId,
    endpoint_id: IrohEndpointId,
) -> Result<IrohEndpointAddr, OrdinaryMemberDestinationError> {
    // Recheck the scoped authority immediately before resolving the mutable
    // hints: the endpoint list may have been read before a peer revocation.
    if !app
        .scoped_rooms()
        .peer_active_endpoint_ids(room_id, peer_account_id)?
        .contains(&endpoint_id)
    {
        return Err(OrdinaryMemberDestinationError::EndpointNotActive);
    }
    let Some(current) = app.store().hub_cards().current(peer_account_id)? else {
        return Ok(endpoint_addr_from_device_route(endpoint_id, None)?);
    };
    let Some(card) = current
        .cards()
        .iter()
        .find(|card| card.unsigned.iroh_endpoint_id == endpoint_id)
    else {
        return Ok(endpoint_addr_from_device_route(endpoint_id, None)?);
    };
    let prepared = app.store().peer_destinations().prepare_current(
        local_account_id,
        peer_account_id,
        Some(card),
    )?;
    if prepared.stable_endpoint() != endpoint_id {
        return Err(OrdinaryMemberDestinationError::EndpointNotActive);
    }
    let selected = match app.store().device_routes().resolve_peer_failover_for_dial(
        &prepared,
        current_time_ms().ok_or(OrdinaryMemberDestinationError::ClockUnavailable)?,
    ) {
        Ok(selected) => selected,
        Err(hub_store::PeerDestinationStoreError::DeviceRoute(
            hub_store::DeviceRouteStoreError::RouteExpired { .. },
        )) => return Ok(endpoint_addr_from_device_route(endpoint_id, None)?),
        Err(error) => return Err(error.into()),
    };
    // Authority may have changed while the current card and route were read.
    // Check the resolver's actual endpoint before handing any hints to Iroh.
    if !app
        .scoped_rooms()
        .peer_active_endpoint_ids(room_id, peer_account_id)?
        .contains(&selected.endpoint())
    {
        return Err(OrdinaryMemberDestinationError::EndpointNotActive);
    }
    Ok(endpoint_addr_from_device_route(
        selected.endpoint(),
        selected.route(),
    )?)
}

/// Rank 35: where a hint dial goes. A hint a words-only restore learned
/// (`crate::account_restore::spaces`) names where its device was; what it names passes the
/// filter any stranger-named address does (`crate::account_restore::spaces::dialable`):
/// public addresses only, trusted relays only, relays only in privacy mode. The bare endpoint
/// id otherwise.
fn recovered_hint_destination(
    app: &HubApp,
    dialer: &dyn ScopedDialer,
    endpoint_id: IrohEndpointId,
) -> Result<IrohEndpointAddr, EndpointHintError> {
    let bare = endpoint_addr_from_device_route(endpoint_id, None)?;
    let Some(recovered) = app.account_restore.spaces.address(endpoint_id) else {
        return Ok(bare);
    };
    let privacy = crate::account_restore::spaces::privacy(app);
    let kept = crate::account_restore::spaces::dialable(recovered, privacy, |relay| {
        dialer.may_dial_unasked(&bare.clone().with_relay_url(relay.clone()))
    });
    Ok(if kept.is_empty() { bare } else { kept })
}

/// Dials `remote` and runs the S11a handshake for `key`'s room. Defensive:
/// only ever trusts a handshake that authenticated the exact peer `key`
/// names -- the account, and for a sibling its very device.
/// `scoped_session_initiate` already verifies the peer's proof against its
/// own accepted authority; this just refuses to file the result under the
/// wrong key if it somehow didn't.
async fn dial_and_handshake(
    app: &Arc<HubApp>,
    dialer: &Arc<dyn ScopedDialer>,
    device: &DeviceKeyBundle,
    local_account_id: AccountId,
    key: SessionKey,
    remote: IrohEndpointAddr,
    allowance: &AuthorityAllowance,
) -> Result<(Arc<dyn ScopedLink>, EstablishedScopedSession), OutboundAttemptFailure> {
    let link = match dialer.dial(remote, ALPN_ROOM_SCOPED_SESSION).await {
        Ok(link) => link,
        Err(ScopedLinkError::PeerLacksProtocol(refusal)) => {
            return Err(refusal.retry_after().map_or(
                OutboundAttemptFailure::Other,
                OutboundAttemptFailure::PeerLacksProtocol,
            ));
        }
        Err(error) => {
            // SW-14: a sibling dial is what brings a device a Space it knows
            // only from its directory. Its per-attempt detail is DEBUG: the
            // retry loop keeps the one INFO line of the pair's backoff window.
            if key.1.is_sibling() {
                tracing::debug!(
                    account = ?local_account_id,
                    room = ?key.0,
                    peer = ?key.1,
                    ?error,
                    "scoped session runtime: dialing a sibling failed"
                );
            }
            return Err(OutboundAttemptFailure::Other);
        }
    };
    let now_ms = current_time_ms().ok_or(OutboundAttemptFailure::Other)?;
    let session =
        scoped_session_initiate_within(app, Arc::clone(&link), key.0, device, now_ms, allowance)
            .await
            .map_err(|error| {
                if key.1.is_sibling() {
                    tracing::debug!(
                        account = ?local_account_id,
                        room = ?key.0,
                        peer = ?key.1,
                        ?error,
                        "scoped session runtime: a sibling session handshake failed"
                    );
                }
                error
                    .busy_retry_after()
                    .map_or(OutboundAttemptFailure::Other, OutboundAttemptFailure::Busy)
            })?;
    let answered = SessionPeer::of(
        session.peer_account_id,
        session.peer_device_id,
        local_account_id,
    );
    if answered != key.1 {
        return Err(OutboundAttemptFailure::Other);
    }
    Ok((link, session))
}

/// Runs [`run_outbound_attempt_toward`] and folds its result -- a peer whose every
/// endpoint lacks the session protocol (D7) told apart -- into the
/// [`OutboundAttemptOutcome`] both it and
/// [`redemption_attempt_outcome`] feed into the shared `outbound_attempts`
/// [`JoinSet`] -- see that type's own doc.
async fn ordinary_attempt_outcome(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    key: SessionKey,
    toward: DialToward,
    #[cfg(test)] pause: Option<OutboundInstallPause>,
) -> OutboundAttemptOutcome {
    let attempt =
        run_outbound_attempt_toward(app, dialer, device, local_account_id, key, toward).await;
    #[cfg(test)]
    if let Some(pause) = pause.filter(|_| attempt.is_ok()) {
        pause.created.notify_one();
        pause.release.notified().await;
    }
    match attempt {
        Ok(handle) => OutboundAttemptOutcome::Ordinary(Some(handle)),
        Err(OutboundAttemptFailure::PeerLacksProtocol(block)) => {
            OutboundAttemptOutcome::OrdinaryPeerLacksProtocol(block)
        }
        Err(OutboundAttemptFailure::Busy(retry_after)) => {
            OutboundAttemptOutcome::OrdinaryBusy(retry_after)
        }
        Err(OutboundAttemptFailure::Other) => OutboundAttemptOutcome::Ordinary(None),
    }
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
    transfer: AuthorityAllowance,
) -> OutboundAttemptOutcome {
    OutboundAttemptOutcome::Redemption(
        join_retry::retry_invite(|| {
            run_redemption_attempt(
                Arc::clone(&app),
                Arc::clone(&dialer),
                Arc::clone(&device),
                ticket.clone(),
                transfer.join_attempt(),
            )
        })
        .await,
    )
}

/// The ticket's own issuer account id: whoever authored the
/// `TARGET_INVITE_CREATED` operation it carries. Read entirely off the
/// ticket's own already-signed content, with no store lookup -- exactly
/// what lets the `RuntimeCommand::RedeemInvite` arm in `run` key its
/// attempt into the loop's ordinary `(RoomId, SessionPeer)` bookkeeping
/// before any dial has even started.
fn invite_issuer_account_id(ticket: &ScopedInviteTicket) -> AccountId {
    ticket.invite_operation.unsigned.id_body.author_account_id
}

/// One caller-driven [`ScopedRoomSessionRuntime::redeem_invite`] attempt --
/// see the module doc's "Invite redemption" for the overall shape, and
/// [`run_outbound_attempt_toward`], which this mirrors closely: resolve an
/// endpoint and bound the dial and handshake by [`SCOPED_SESSION_ESTABLISH_DEADLINE`].
/// Give the authenticated exchange an extra frame interval so a slow dial cannot
/// consume the issuer's time to seal and echo an accepted membership.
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
    allowance: AuthorityAllowance,
) -> Result<ScopedSyncHandle, ScopedInviteRedemptionError> {
    let issuer_account_id = invite_issuer_account_id(&ticket);
    let remote = ticket
        .issuer_endpoint_hint
        .as_ref()
        .ok_or(ScopedInviteRedemptionError::NoEndpointHint)?
        .endpoint_addr()?;
    tracing::debug!(
        target: super::diag::JOIN,
        room = %crate::latency_trace::Short(ticket.room_id.as_bytes()),
        issuer = %crate::latency_trace::Short(issuer_account_id.as_bytes()),
        endpoint = %crate::latency_trace::Short(remote.id.as_bytes()),
        "invite redemption: dialing the issuer's hint"
    );
    // Audit NET-02: the handshake's authority exchange stretches the deadline.
    allowance
        .bound(
            SCOPED_SESSION_ESTABLISH_DEADLINE,
            redeem_over_dial(
                &app,
                &dialer,
                device,
                issuer_account_id,
                ticket,
                remote,
                &allowance,
            ),
        )
        .await
        .ok_or(ScopedInviteRedemptionError::TimedOut)?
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
    allowance: &AuthorityAllowance,
) -> Result<ScopedSyncHandle, ScopedInviteRedemptionError> {
    let link = dial_hint_then_id(dialer, remote).await?;
    let now_ms = current_time_ms().ok_or(ScopedInviteRedemptionError::ClockUnavailable)?;
    let session = scoped_session_initiate_within(
        app,
        Arc::clone(&link),
        ticket.room_id,
        &device,
        now_ms,
        allowance,
    )
    .await?;
    // Defensive, exactly like `dial_and_handshake`'s own identical check:
    // only ever trust a handshake that authenticated as the exact account
    // this ticket names as its issuer, never merely whoever answered at the
    // hinted address -- an out-of-band hint is, unlike `peer_active_endpoint_ids`'
    // own already-accepted authority, entirely unverified before this dial.
    if session.peer_account_id != issuer_account_id {
        tracing::debug!(
            target: super::diag::JOIN,
            room = %crate::latency_trace::Short(ticket.room_id.as_bytes()),
            issuer = %crate::latency_trace::Short(issuer_account_id.as_bytes()),
            answered = %crate::latency_trace::Short(session.peer_account_id.as_bytes()),
            "invite redemption: another account answered the issuer's hint"
        );
        return Err(ScopedInviteRedemptionError::IssuerMismatch);
    }
    tracing::debug!(
        target: super::diag::JOIN,
        room = %crate::latency_trace::Short(ticket.room_id.as_bytes()),
        issuer = %crate::latency_trace::Short(issuer_account_id.as_bytes()),
        "invite redemption: the issuer answered; join exchange starts"
    );
    allowance.grant_join_exchange();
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

/// One caller-driven [`ScopedRoomSessionRuntime::redeem_join_link`] attempt
/// (ADR 0055 plan slice S25b2, decision 23) -- mirrors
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
///
/// 6e E2: a link device that answers `WorkRequired` is asked again, in a
/// new session. Solving counts against the caller's overall deadline.
/// At most [`JOIN_LINK_WORK_TRIES`] challenges are handled in all.
async fn run_join_link_redemption_attempt(
    app: Arc<HubApp>,
    dialer: Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    request: LinkRedemption,
) -> Result<JoinLinkRedemptionOutcome, ScopedJoinLinkRedemptionError> {
    let LinkRedemption {
        join_link,
        display_name,
        note,
        pending_since_ms,
        transfer,
    } = request;
    let remote = join_link.issuer_endpoint_hint().endpoint_addr()?;
    let mut work = None;
    for _ in 0..JOIN_LINK_WORK_TRIES {
        let attempt = join_retry::retry(|| async {
            let ask = ScopedLinkAsk {
                link_operation_id: join_link.link_operation_id(),
                link_key: join_link.link_key().clone(),
                display_name: display_name.clone(),
                note: note.clone(),
                work,
                pending_since_ms,
            };
            // Audit NET-02: the handshake's authority exchange stretches the
            // deadline of the session it runs in.
            let allowance = transfer.join_attempt();
            allowance
                .bound(
                    SCOPED_SESSION_ESTABLISH_DEADLINE,
                    redeem_join_link_over_dial(
                        &app,
                        &dialer,
                        Arc::clone(&device),
                        join_link.room_id(),
                        ask,
                        remote.clone(),
                        &allowance,
                    ),
                )
                .await
                .ok_or(ScopedJoinLinkRedemptionError::TimedOut)?
        })
        .await;
        let asked = match attempt {
            Err(ScopedJoinLinkRedemptionError::JoinRefused(ScopedJoinError::WorkRequired(
                asked,
            ))) => asked,
            other => return other,
        };
        let requester = app
            .scoped_rooms()
            .local_account_id()
            .map_err(|_| ScopedJoinLinkRedemptionError::ActionAdmissionUnavailable)?;
        work = Some(
            solve_join_work(
                join_link.room_id(),
                join_link.link_operation_id(),
                requester,
                asked,
            )
            .await?,
        );
    }
    Err(ScopedJoinLinkRedemptionError::JoinWork(
        JoinWorkError::Unavailable,
    ))
}

/// The dial, handshake and join-link-exchange sequence
/// [`run_join_link_redemption_attempt`] bounds -- split out for the same
/// reason [`redeem_over_dial`] is its own function. `device` is owned,
/// since [`establish_and_redeem_join_link`] must move it into its own
/// spawned session task on success.
/// Dials the device an invite or a join link names at the address it carries, and when
/// that fails, by its bare endpoint id (Wave R1): the relay a link names may be gone, and
/// address lookup (our pkarr servers, then the DHT) finds the device's current home
/// relay. A device that answered and refused the protocol is not dialed again.
async fn dial_hint_then_id(
    dialer: &Arc<dyn ScopedDialer>,
    remote: IrohEndpointAddr,
) -> Result<Arc<dyn ScopedLink>, ScopedLinkError> {
    let bare = IrohEndpointAddr::new(remote.id);
    let hinted = if bare == remote {
        dialer.dial(remote.clone(), ALPN_ROOM_SCOPED_SESSION).await
    } else {
        tokio::time::timeout(
            SCOPED_SESSION_ESTABLISH_DEADLINE / 2,
            dialer.dial(remote.clone(), ALPN_ROOM_SCOPED_SESSION),
        )
        .await
        .unwrap_or(Err(ScopedLinkError::Unreachable))
    };
    match hinted {
        Ok(link) => Ok(link),
        Err(error) if bare != remote && join_retry::unreachable(&error) => {
            dialer.dial(bare, ALPN_ROOM_SCOPED_SESSION).await
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod dial_tests;

async fn redeem_join_link_over_dial(
    app: &Arc<HubApp>,
    dialer: &Arc<dyn ScopedDialer>,
    device: Arc<DeviceKeyBundle>,
    room_id: RoomId,
    ask: ScopedLinkAsk,
    remote: IrohEndpointAddr,
    allowance: &AuthorityAllowance,
) -> Result<JoinLinkRedemptionOutcome, ScopedJoinLinkRedemptionError> {
    let link = dial_hint_then_id(dialer, remote).await?;
    let now_ms = current_time_ms().ok_or(ScopedJoinLinkRedemptionError::ClockUnavailable)?;
    let session =
        scoped_session_initiate_within(app, Arc::clone(&link), room_id, &device, now_ms, allowance)
            .await?;
    let peer_account_id = session.peer_account_id;
    // Plan slice S40: no join exchange with a device of a blocked account.
    if blocks::is_blocked(app, peer_account_id) {
        link.close(u32::from(RoomScopedCloseCode::UNAUTHORIZED.code()), b"");
        return Err(ScopedJoinLinkRedemptionError::IssuerBlocked);
    }
    allowance.grant_join_exchange();
    let outcome =
        establish_and_redeem_join_link(Arc::clone(app), link, session, device, ask, now_ms).await?;
    Ok(JoinLinkRedemptionOutcome {
        room_id,
        peer_account_id,
        handle: match outcome {
            ScopedJoinLinkRequesterOutcome::Joined(handle) => Some(handle),
            ScopedJoinLinkRequesterOutcome::Pending => None,
        },
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_inbound_accept(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    mut pending: PendingInboundAccept,
    session_slots: Arc<Mutex<RoomSessionSlots>>,
    inbound_limit_per_room: (usize, usize),
    directory: SharedDirectory,
    serving: ServingSessions,
) -> Option<InboundEstablished> {
    let link = pending.link();
    let first_stream_deadline = pending.first_stream_deadline();
    // Audit NET-02: the handshake's authority exchange stretches the deadline.
    let allowance = AuthorityAllowance::default();
    let completed = allowance
        .bound(
            SCOPED_SESSION_ESTABLISH_DEADLINE,
            run_inbound_accept_inner(
                app,
                device,
                local_account_id,
                link,
                session_slots,
                inbound_limit_per_room,
                directory,
                &serving,
                first_stream_deadline,
                &allowance,
                &mut pending,
            ),
        )
        .await;
    if let Some(result) = &completed {
        if result.is_some() {
            pending.established();
        } else {
            pending.finish();
        }
    }
    completed.flatten()
}

/// A join that failed on this side's own passing state (others joining at the same moment change
/// the room's authority) closes as BUSY, so the joiner tries again instead of reading a refusal.
fn served_join_error(pending: &mut PendingInboundAccept, error: &super::join::ScopedJoinError) {
    if super::join::transient_join_error(error) {
        pending.served(RoomScopedCloseCode::BUSY, b"join not ready");
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_inbound_accept_inner(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    local_account_id: AccountId,
    link: Arc<dyn ScopedLink>,
    session_slots: Arc<Mutex<RoomSessionSlots>>,
    (inbound_limit_per_room, inbound_reserve): (usize, usize),
    directory: SharedDirectory,
    serving: &ServingSessions,
    first_stream_deadline: Duration,
    allowance: &AuthorityAllowance,
    pending: &mut PendingInboundAccept,
) -> Option<InboundEstablished> {
    let now_ms = current_time_ms()?;
    // The directory the handshake hides Spaces by, and the refusal below.
    let current_directory = directory_now(&app, &directory);
    let session = match super::session::scoped_session_accept_within(
        &app,
        Arc::clone(&link),
        &device,
        now_ms,
        first_stream_deadline,
        allowance,
        current_directory.as_deref(),
    )
    .await
    {
        Ok(session) => session,
        Err(error) => {
            tracing::info!(
                account = ?local_account_id,
                ?error,
                "scoped session runtime: an inbound handshake was refused"
            );
            return None;
        }
    };
    if session.visibility == ScopedSessionVisibility::Requester
        && let Ok(remote) = iroh::EndpointId::from_bytes(link.remote().endpoint_id().as_bytes())
    {
        hub_net::tag_unverified_endpoint_purpose(
            remote,
            hub_net::ConnectionPurpose::join_request(),
        );
    }
    // Once authenticated, cancellation is a terminal service close, never a startup marker.
    if session.visibility == ScopedSessionVisibility::Removed {
        pending.served(RoomScopedCloseCode::UNAUTHORIZED, b"removed from room");
    } else {
        pending.served(RoomScopedCloseCode::PROTOCOL, b"session ended");
    }
    let room_id = session.room_id;
    let peer_account_id = session.peer_account_id;
    // ADR 0055 plan slice S37f: a removed account's device gets its removal
    // notice and nothing else; it takes no slot, the notice being bounded
    // on its own.
    if session.visibility == ScopedSessionVisibility::Removed {
        if let Err(error) = serve_removal_notice(app, link, session).await {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                ?error,
                "scoped session runtime: serving a removal notice failed"
            );
        }
        return None;
    }
    // ADR 0055 plan slice S37c: a Space the account's directory hides takes
    // no session from a device of the account itself, as this device dials
    // nobody for it. Any other account's handshake classed it `Hidden`
    // (decision 2026-10-25): its catch-up below answers it as a Space
    // this device never held, with no refusal of its own.
    let hidden = peer_account_id == local_account_id
        && current_directory
            .as_deref()
            .is_some_and(|directory| space_hidden_here(&app, local_account_id, room_id, directory));
    if hidden {
        pending.served(RoomScopedCloseCode::UNAUTHORIZED, b"space hidden");
        tracing::info!(
            account = ?local_account_id,
            room = ?room_id,
            peer = ?peer_account_id,
            reason = "space_hidden",
            "scoped session runtime: the account's directory hides the Space; refusing an \
             inbound session"
        );
        let _ = sync::refuse_inbound_unauthorized(&link).await;
        return None;
    }
    // ADR 0055 plan slices S27 and S27c, decision 24: an ordinary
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
        let peer = SessionPeer::of(peer_account_id, session.peer_device_id, local_account_id);
        match InboundSlot::admit(
            &session_slots,
            (room_id, peer),
            session.peer_device_id,
            inbound_limit_per_room,
            inbound_reserve,
            |slot| serving.needed_device(slot, Instant::now()),
        ) {
            Ok(admitted) => Some(admitted),
            Err(refusal) => {
                tracing::info!(
                    account = ?local_account_id,
                    room = ?room_id,
                    peer = ?peer_account_id,
                    device = ?session.peer_device_id,
                    reason = "busy",
                    cause = refusal.cause(),
                    "scoped session runtime: {}; refusing an inbound member",
                    refusal.describe()
                );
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
    let (slot, evict) = slot.map_or((None, None), |(slot, evict)| (Some(slot), evict));
    tracing::debug!(
        target: super::diag::JOIN,
        room = %crate::latency_trace::Short(room_id.as_bytes()),
        peer = %crate::latency_trace::Short(peer_account_id.as_bytes()),
        visibility = ?session.visibility,
        "inbound session: the dialer is classified"
    );
    // This issuer cannot sign an acceptance or key seal. Waiting for a
    // free slot on the same endpoint cannot make it an author.
    if app.serving_only()
        && matches!(
            session.visibility,
            ScopedSessionVisibility::Invitee | ScopedSessionVisibility::Requester
        )
    {
        tracing::info!(
            account = ?local_account_id,
            room = ?room_id,
            peer = ?peer_account_id,
            reason = "serving_only",
            "scoped session runtime: this account is not in use here; refusing a join"
        );
        pending.served(
            RoomScopedCloseCode::UNAUTHORIZED,
            b"issuer cannot authorize joins",
        );
        if let Err(error) = sync::refuse_inbound_unauthorized(&link).await {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                ?error,
                "scoped session runtime: refusing a serving-only join failed"
            );
        }
        return None;
    }
    if matches!(
        session.visibility,
        ScopedSessionVisibility::Invitee | ScopedSessionVisibility::Requester
    ) {
        allowance.grant_join_exchange();
    }
    // ADR 0055 plan slice S25b2, decision 23: a `Requester` peer runs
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
                evict,
            }),
            Ok(ScopedJoinLinkAnswer::Ended { .. }) => {
                pending.served(RoomScopedCloseCode::DONE, b"join finished");
                None
            }
            Err(error) => {
                tracing::warn!(
                    account = ?local_account_id,
                    room = ?room_id,
                    peer = ?peer_account_id,
                    ?error,
                    "scoped session runtime: answering a join-link request failed"
                );
                served_join_error(pending, &error);
                None
            }
        };
    }
    // Multi-account Seeder: every seeder's sessions share the budget's permits; past them an
    // inbound member is answered BUSY and tries another member.
    let Ok(permit) = app.scoped_room_runtime.seeder_session_permit() else {
        tracing::info!(
            account = ?local_account_id,
            room = ?room_id,
            peer = ?peer_account_id,
            reason = "seeder_budget",
            "scoped session runtime: every seeder session permit is taken; refusing an inbound member"
        );
        if let Err(error) = sync::refuse_inbound_member_busy(&link).await {
            tracing::debug!(
                account = ?local_account_id,
                room = ?room_id,
                ?error,
                "scoped session runtime: refusing a member past the seeder budget with BUSY failed"
            );
        }
        return None;
    };
    let mut handle = match super::join::establish_and_join_scoped_session_outcome(
        app, link, session, device, None, now_ms,
    )
    .await
    {
        Ok(ScopedJoinLinkAnswer::Joined(handle)) => handle,
        Ok(ScopedJoinLinkAnswer::Ended { .. }) => {
            pending.served(RoomScopedCloseCode::DONE, b"join finished");
            return None;
        }
        Err(error) => {
            tracing::warn!(
                account = ?local_account_id,
                room = ?room_id,
                peer = ?peer_account_id,
                ?error,
                "scoped session runtime: establishing an accepted session failed"
            );
            served_join_error(pending, &error);
            return None;
        }
    };
    handle.hold_seeder_permit(permit);
    Some(InboundEstablished {
        room_id,
        peer_account_id,
        handle,
        slot,
        evict,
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
            let mut pending = super::session::PendingScopedLink::new(Arc::clone(&link));
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                sent = tx.send(link) => {
                    if sent.is_err() {
                        return;
                    }
                    pending.established();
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
    hub_core::time::unix_now_ms()
        .ok()
        .filter(|now_ms| *now_ms != 0)
}

#[cfg(test)]
mod bounded_introduction_tests {
    use super::*;

    #[test]
    fn carried_introductions_exclude_ineligible_members_and_keep_the_operation_bound() {
        let room = RoomId::from_bytes([1; 32]);
        let account = |index: u8| AccountId::from_bytes([index; 32]);
        let key = |index| (room, SessionPeer::Member(account(index)));
        let introductions = vec![Introduction {
            room_id: room,
            accounts: (0..32).map(account).collect(),
        }];
        let blocked = blocks::BlockedAccounts::Known(BTreeSet::from([account(1)]));
        let sessions = BTreeSet::from([key(2)]);
        let dialing = (0..32).map(key).collect();

        let awaiting =
            introductions_found_dialing(&introductions, account(0), &blocked, &sessions, &dialing);

        assert_eq!(awaiting.len(), MAX_INTRODUCTIONS_PER_OPERATION);
        assert!(!awaiting.contains(&key(0)));
        assert!(!awaiting.contains(&key(1)));
        assert!(!awaiting.contains(&key(2)));
        assert!(!awaiting.contains(&key(31)));
    }
}

#[cfg(test)]
mod bounded_cover_tests {
    use super::*;
    fn peer(index: u16) -> AccountId {
        let mut bytes = [0; 32];
        bytes[..2].copy_from_slice(&index.to_be_bytes());
        AccountId::from_bytes(bytes)
    }
    #[test]
    fn directed_private_cover_finds_a_reader_outside_the_member_sample() {
        let rare = peer(5000);
        let cover = PrivateChannelCover::new(vec![BTreeSet::from([rare])], BTreeSet::new());
        let mut candidates: Vec<_> = (0..128).map(peer).collect();
        assert!(!candidates.contains(&rare));
        candidates.extend(cover.sample_readers(peer(3000), 128, 0));
        assert_eq!(
            cover.dials(&BTreeSet::new(), &candidates, |_| None),
            vec![rare]
        );
    }
    #[test]
    fn private_cover_sampling_rotates_past_the_first_128_channels() {
        let cover = PrivateChannelCover::new(
            (0..300)
                .map(|index| BTreeSet::from([peer(index)]))
                .collect(),
            BTreeSet::new(),
        );
        let mut seen = BTreeSet::new();
        for cursor in [0, 128, 256] {
            let sampled = cover.sample_readers(peer(0), 128, cursor);
            assert!(sampled.len() <= 128);
            seen.extend(sampled);
        }
        assert_eq!(seen.len(), 300);
    }
}

#[cfg(test)]
mod canonical_visit_tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_visit_adopts_only_its_own_dial_or_its_double_dial_winner() {
        crate::scoped_room::session_runtime_tests::with_private_reader_sessions(
            |_app, room, handles| async move {
                let peer = SessionPeer::Member(AccountId::from_bytes([0x5a; 32]));
                let key = (room, peer);
                let device = |value| DeviceId::from_bytes([value; 32]);
                let started = Instant::now();
                let retirements = Arc::new(SessionRetirements::default());
                let mut sessions = BTreeMap::new();
                // Real live handles stand in for three of the peer's devices:
                // an inbound session older than the dial, an outbound
                // device-targeted dial opened meanwhile, and the peer's own
                // inbound dial that won the double dial meanwhile.
                for ((_, handle), (value, outbound, established)) in handles.into_iter().zip([
                    (1, false, started - Duration::from_secs(5)),
                    (2, true, started + Duration::from_secs(1)),
                    (3, false, started + Duration::from_secs(2)),
                ]) {
                    sessions.insert(
                        (room, peer, device(value)),
                        SessionEntry {
                            handle: RuntimeSession::new(handle, &retirements),
                            outbound,
                            established,
                            visit: false,
                            joined: false,
                        },
                    );
                }
                let visits = |sessions: &BTreeMap<SessionSlot, SessionEntry>| {
                    let adopted: Vec<_> = sessions
                        .iter()
                        .filter(|(_, entry)| entry.visit)
                        .map(|(slot, _)| slot.2)
                        .collect();
                    adopted
                };
                // A lost dial names no device: only an inbound session the
                // peer opened while it ran is its double-dial winner.
                assert!(adopt_canonical_visit(
                    &mut sessions,
                    key,
                    None,
                    Some(started)
                ));
                assert_eq!(visits(&sessions), vec![device(3)]);
                sessions.get_mut(&(room, peer, device(3))).unwrap().visit = false;
                // An installed dial adopts exactly the device it reached.
                assert!(adopt_canonical_visit(
                    &mut sessions,
                    key,
                    Some(device(2)),
                    Some(started)
                ));
                assert_eq!(visits(&sessions), vec![device(2)]);
                sessions.get_mut(&(room, peer, device(2))).unwrap().visit = false;
                // Without a session opened meanwhile, a lost dial adopts none.
                let winner = sessions.remove(&(room, peer, device(3))).unwrap();
                winner.handle.stop().await.unwrap();
                assert!(!adopt_canonical_visit(
                    &mut sessions,
                    key,
                    None,
                    Some(started)
                ));
                assert!(visits(&sessions).is_empty());
                for (_, entry) in sessions {
                    entry.handle.stop().await.unwrap();
                }
            },
        )
        .await;
    }

    /// Installs `replacement`, the winning direction of the pair's double
    /// dial, over a live `existing` session of the losing direction marked
    /// `visit`; returns the surviving handle and whether it is the visit.
    async fn replace(
        sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
        (local, room, peer): (AccountId, RoomId, AccountId),
        existing: ScopedSyncHandle,
        replacement: ScopedSyncHandle,
        visit: bool,
    ) -> (ScopedSyncHandle, bool) {
        // Members break the tie by account id; the device is unused.
        let local_device = DeviceId::from_bytes([0xd0; 32]);
        let key = (room, SessionPeer::Member(peer));
        let slot = (room, key.1, replacement.peer_device_id());
        let retirements = Arc::new(SessionRetirements::default());
        let winner = dials_first(local, local_device, key.1);
        sessions.insert(
            slot,
            SessionEntry {
                handle: RuntimeSession::new(existing, &retirements),
                outbound: !winner,
                established: Instant::now(),
                visit,
                joined: false,
            },
        );
        install_session(
            &retirements,
            4,
            sessions,
            &mut BTreeMap::new(),
            local,
            local_device,
            key,
            replacement,
            winner,
        )
        .await;
        let entry = sessions.remove(&slot).unwrap();
        assert_eq!(
            entry.outbound, winner,
            "the winning dial replaced the loser"
        );
        while retirements.len() > 0 {
            retirements.completed().await;
        }
        (entry.handle.inner, entry.visit)
    }

    /// A session a join exchange just ran over keeps the pair through a double dial whose rule
    /// would end it, until its grace ends; then the ordinary rule decides again.
    #[tokio::test(start_paused = true)]
    async fn a_fresh_join_session_survives_a_double_dial_until_its_grace_ends() {
        crate::scoped_room::session_runtime_tests::with_private_reader_sessions(
            |app, room, handles| async move {
                let local = app.scoped_rooms().local_account_id().unwrap();
                let local_device = DeviceId::from_bytes([0xd0; 32]);
                let mut handles = handles.into_iter();
                let (peer, join) = handles.next().unwrap();
                let (_, dial) = handles.next().unwrap();
                let (_, late) = handles.next().unwrap();
                let key = (room, SessionPeer::Member(peer));
                let slot = (room, key.1, join.peer_device_id());
                let retirements = Arc::new(SessionRetirements::default());
                // The join session runs in the direction the tie-break would end.
                let winner = dials_first(local, local_device, key.1);
                let mut sessions = BTreeMap::new();
                sessions.insert(
                    slot,
                    SessionEntry {
                        handle: RuntimeSession::new(join.mark_joined(), &retirements),
                        outbound: !winner,
                        established: Instant::now(),
                        visit: false,
                        joined: true,
                    },
                );
                let install = |sessions: &mut BTreeMap<SessionSlot, SessionEntry>, handle| {
                    let retirements = Arc::clone(&retirements);
                    let sessions = std::mem::take(sessions);
                    async move {
                        let mut sessions = sessions;
                        install_session(
                            &retirements,
                            4,
                            &mut sessions,
                            &mut BTreeMap::new(),
                            local,
                            local_device,
                            (room, SessionPeer::Member(peer)),
                            handle,
                            winner,
                        )
                        .await;
                        sessions
                    }
                };
                // The other direction's dial lands at once: the join session stays.
                sessions = install(&mut sessions, dial.with_device(slot.2)).await;
                assert_eq!(sessions[&slot].outbound, !winner, "the join session stays");
                assert!(sessions[&slot].joined);
                // Past its grace the ordinary rule decides again.
                tokio::time::advance(JOIN_SESSION_GRACE).await;
                sessions = install(&mut sessions, late.with_device(slot.2)).await;
                assert_eq!(sessions[&slot].outbound, winner, "the tie-break wins again");
                while retirements.len() > 0 {
                    retirements.completed().await;
                }
                for (_, entry) in sessions {
                    entry.handle.stop().await.unwrap();
                }
            },
        )
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_visit_follows_the_double_dial_winner_that_replaces_it() {
        crate::scoped_room::session_runtime_tests::with_private_reader_sessions(
            |app, room, handles| async move {
                let local = app.scoped_rooms().local_account_id().unwrap();
                let mut handles = handles.into_iter();
                let (first_peer, first) = handles.next().unwrap();
                let (_, spare) = handles.next().unwrap();
                let (third_peer, third) = handles.next().unwrap();
                let mut sessions = BTreeMap::new();
                // A replaced persistent session leaves its winner persistent.
                let (kept, visit) = replace(
                    &mut sessions,
                    (local, room, first_peer),
                    spare,
                    first,
                    false,
                )
                .await;
                assert!(!visit);
                // A replaced live visit continues on the winner: the round
                // accounts for the pair it is still connected to.
                let (kept, visit) =
                    replace(&mut sessions, (local, room, third_peer), kept, third, true).await;
                assert!(visit, "the visit follows the surviving handle");
                kept.stop().await.unwrap();
            },
        )
        .await;
    }
}
