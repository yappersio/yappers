//! ADR 0055 plan slice S11b2: the invitee join exchange over an already
//! S11a-handshaken scoped session, and the issuer side that admits it. No
//! new wire carrier is added here: `JoinRequest`/`JoinAccepted`
//! (`hub-core`'s `room_scoped_session`) already exist from S8, and this
//! module is the first to actually drive them.
//!
//! ## Who runs which side
//!
//! [`EstablishedScopedSession::visibility`] already carries exactly the
//! information needed (see `session.rs`'s own module doc): for a
//! [`RoomScopedSessionRole::RESPONDER`], it names the *peer's*
//! classification (the acceptor is always a current member -- otherwise
//! the handshake itself already refused the peer `UNAUTHORIZED` -- so a
//! peer classified [`ScopedSessionVisibility::Invitee`] means this side
//! must act as the *issuer*); for a
//! [`RoomScopedSessionRole::INITIATOR`], it is this side's own best-effort
//! self-classification, and [`ScopedSessionVisibility::Invitee`] there
//! means this side must act as the *invitee* -- as does an initiator
//! holding an invite ticket, whatever it classified itself (ADR 0055 plan
//! slice S31b): a device whose account was kicked or banned never learns of
//! it from a member, since a member serves a removed account nothing, so
//! its own state still reads it a member, and only the ticket says it is
//! joining again. A session where neither side is joining skips this module
//! entirely and goes straight to the ordinary sync loop -- exactly
//! [`super::sync::spawn_scoped_sync`]'s existing behaviour, unchanged.
//!
//! ## The join sequence
//!
//! Over the exact second bidirectional stream
//! [`super::sync::establish_sync_stream`] already opens (never a third
//! stream -- see that function's own doc for why this matters for "the
//! same session, no reconnect"):
//!
//! 1. **Invitee -> issuer:** [`RoomScopedFrameKind::JoinRequest`], the
//!    signed join request built from the invite ticket
//!    ([`super::ScopedRoomUseCases::request_join`]) plus the exact invite
//!    operation id it targets.
//! 2. **Issuer, locally:** resolves that invite operation against its own
//!    locally admitted Space state (never the wire ticket) and checks the
//!    request's claimed identity against both the invite's target *and*
//!    this session's own cryptographically authenticated peer account --
//!    the "never trust the wire ticket" rule the plan calls for. Any
//!    mismatch, or an unknown/cancelled/already-accepted/expired invite,
//!    closes `UNAUTHORIZED` (see "Failure handling" below).
//! 3. **Invitee -> issuer:** [`RoomScopedFrameKind::JoinAccepted`], the
//!    invitee's own self-authored `TARGET_INVITE_ACCEPTED` operation
//!    ([`super::ScopedRoomUseCases::sign_target_invite_acceptance`]) --
//!    owner decision 16: the invited account authors its own acceptance,
//!    never the issuer. Built without any local admission (a first-time
//!    joiner has no local Space state to authorize against); this
//!    device's own copy is admitted later, the same way any other
//!    catch-up history is, once the ordinary sync loop below delivers it
//!    back.
//! 4. **Issuer, locally:** checks the acceptance's author against this
//!    session's authenticated peer (an operation genuinely signed by a
//!    *different* account must never be admitted just because a connected
//!    peer relayed it), then runs it through the full inbound admission
//!    pipeline ([`super::ScopedRoomUseCases::admit_batch`]) exactly as any
//!    other inbound operation, and requires the room's governance to find it
//!    effective (ADR 0055 plan slice S31b: a join through an invite that
//!    predates a denial of the joiner, or a ban it does not follow an unban
//!    of, is stored as evidence without effect, and refused). On success,
//!    seals the keys of every open channel this device reads that the new
//!    member's history entitles it to, to its own devices
//!    (`super::ScopedRoomUseCases::seal_open_channels`) -- see "Issuer-side
//!    sealing rule" below.
//! 5. **Issuer -> invitee:** [`RoomScopedFrameKind::JoinAccepted`] again,
//!    echoing the now-admitted operation back as the success
//!    acknowledgement -- no new frame kind is needed for this: the same
//!    carrier already means "here is an acceptance", and an invitee
//!    matching the echoed operation id back against its own is a
//!    sufficient, self-contained proof that the issuer accepted exactly
//!    the operation it sent, not something else. Both sides then fall
//!    through to [`super::sync::spawn_from_established_stream`] -- the
//!    ordinary S11b1 sync loop, over this exact same stream, which is what
//!    actually carries the Space, channel, grant and message history back
//!    to the new member's own local store (its own copy of every operation
//!    above, plus every message's already-durable channel object).
//!
//! ## Channel epoch key grants reach the new member too (owner decisions 20, 26)
//!
//! Step 4's epoch key grants are committed to the issuer's own store as
//! ordinary writer-lane `KEYS_SEALED` operations in the issuer's own lane of
//! each channel (ADR 0055 plan slice S46a) -- there is nothing
//! join-exchange-specific left to do about them here. Once both sides fall
//! through to the ordinary sync loop
//! ([`super::sync::spawn_from_established_stream`]), the new member already
//! reads as a current Space/channel member from the issuer's own local
//! state, so [`super::sync::visible_scopes_for_peer`] names the channel's
//! lanes and [`super::sync::serve_want_ops`] (or, for a message sent after
//! the join finishes, the room's gossip driver in [`super::gossip`]) serves
//! the sealed operation exactly like every other channel operation -- no
//! separate per-device grant attachment step exists any more. Nothing about
//! that path is specific to a freshly joined member: it is the exact
//! mechanism any already-member peer's own catch-up or live push already
//! goes through.
//!
//! This step's own echo is always fully drained (invitee) or delivered
//! (issuer) before either side hands the stream to that ordinary loop:
//! [`run_invitee_join`] does not return until its `read_frame` for this
//! exact echo completes, and [`run_issuer_join`] does not return until its
//! `write_frame` for it does, and [`establish_and_join_scoped_session`]
//! only calls `spawn_from_established_stream` *after* whichever of the two
//! ran has already returned `Ok`. The ordinary loop's own frame reader
//! ([`super::sync`]'s `spawn_frame_reader`) is not even created until that
//! point, so it can never race this exchange for the same bytes, and
//! [`super::sync`]'s own `handle_inbound_frame` never has a legitimate
//! `JoinAccepted`/`JoinRequest` left to see.
//!
//! ## Issuer-side sealing rule (ADR 0055 plan slice S34d)
//!
//! The issuer grants the new member no channel. An open channel's grant to
//! everyone already gives every member access, the new one included, so the
//! issuer only seals each open channel's keys to the new member's devices,
//! which needs access to the channel and no permission bit: an issuer whose
//! roles give it `invite` without `manage_channels` completes the join.
//! Which keys is the join's history entitlement (ADR 0055 plan slice S35):
//! under the Space's history policy in the acceptance's causal past --
//! `ALL_RETAINED` unless a `manage_space` holder set `FROM_GRANT` -- the new
//! member reads every retained epoch and is sealed each one the issuer can
//! open, else only the current one. A private channel gives the new member
//! nothing -- it learns of one only once a `manage_channels` holder grants it
//! access there -- and an epoch the issuer cannot open itself is sealed to
//! the new member by a `manage_channels` holder's next send
//! (`super::epoch_rotation`'s reseal).
//!
//! ## Failure handling (decided, this slice)
//!
//! An issuer that locally detects the peer is not authorized to join --
//! an unknown, cancelled, already-accepted or expired invite reference; a
//! joiner under an effective ban (ADR 0055 plan slice S31b); a join request
//! or acceptance whose claimed identity does not match this session's own
//! authenticated peer; an acceptance `admit_batch` itself does not admit;
//! or one it admits without effect -- closes the session with
//! `UNAUTHORIZED` ([`ScopedJoinError::Unauthorized`]) and never proceeds to
//! the ordinary sync loop. The invitee observes this as
//! [`ScopedJoinError::ClosedByPeer`] carrying that same code. The issuer
//! never calls `admit_batch` at all when step 2's cheap pre-check already
//! fails; an acceptance it admits without effect stays stored as evidence,
//! founding no membership.
//!
//! An invitee that sends any frame other than `JoinRequest` first, or any
//! frame other than `JoinAccepted` right after, is a structural
//! [`ScopedJoinError::Protocol`] violation (closed `PROTOCOL`): before
//! becoming a member, an invitee's only legitimate traffic on this stream
//! is its own two join frames, in that exact order -- unless the peer's
//! account joined the Space once and is no member any more: a device that
//! missed its account's removal still dials as a member, and is served the
//! removal notice instead (below).
//!
//! ## Already a member (plan slice S37f, ADR 0055 owner decision 68)
//!
//! A device of an account that still belongs to the Space -- recovered from
//! its seed, or holding no state of the Space -- may redeem a link or an
//! invite ticket of it. The responder holds the account for a member, runs
//! the ordinary sync loop, and answers the join frame there with
//! `JoinAlreadyMember` (`super::sync`'s `answer_join_from_member`), then its
//! heads again. The joiner drops whatever the responder's loop sent before
//! that answer and goes on into the ordinary sync loop too: redeeming the
//! link or ticket succeeds, and the device syncs the Space.
//!
//! ## The removal notice (plan slice S37f)
//!
//! A peer whose account joined the Space once and whom a kick, ban or leave
//! this device admitted removed ([`ScopedSessionVisibility::Removed`], or an
//! invitee or requester that dials as a member) is served, once its device
//! authenticated, the denials that ended its account's membership and the
//! part of their Space-scope ancestors its opening heads show it lacks,
//! oldest first, and for a bounded while what it asks of those -- their
//! operations and their authors' authorities -- then closed `UNAUTHORIZED`
//! ([`serve_removal_notice`], [`serve_notice`]). A device offline during its
//! account's removal so learns of it from any member, and its account's
//! Space directory records the removal. Nothing past the denials' own causal
//! past is served: the removed account saw all of it as a member. The work
//! is bounded: one notice per account and room a minute, four at once,
//! thirty seconds each, 256 frames read; the removed device backs off long
//! after the close (`super::session_runtime`).

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::{DeviceActivatedPayload, DeviceAuthorizedPayload, GovernanceEnvelope},
    ids::{AccountId, DeviceId, IrohEndpointId, RoomId, RoomOperationId, RoomScopeId},
    limits::{ALLOWED_CLOCK_SKEW_MS, ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS},
    message::MessageType,
    room_join_link::{
        RoomJoinLinkPossession, RoomJoinLinkProof, RoomJoinLinkRequestStatement, RoomJoinLinkWork,
        RoomJoinLinkWorkAsk, SignedRoomJoinLinkRequest,
    },
    room_scope::derive_room_scope_id,
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        JoinLinkRequestExt, RoomScopedCloseCode, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedJoinLinkDisplayName, RoomScopedJoinLinkNote, RoomScopedJoinLinkRefusal,
        RoomScopedJoinLinkResult, RoomScopedSessionRole,
        derive_room_scoped_session_transcript_digest,
    },
    room_target_join::SignedRoomTargetJoinRequest,
    wire::{GovernanceActionKind, RoomScopedSessionTranscriptDigest, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, RoomJoinLinkKey, sign_join_link_request, verify_join_link_possession,
    verify_join_link_request,
};
use hub_net::{GenericFrameIoError, ScopedLink, ScopedRecvStream, ScopedSendStream};
use hub_room::{GovernanceState, ScopedRejectReason};
use hub_store::Store;

use crate::HubApp;

use super::{
    EstablishedScopedSession, ScopedInviteTicket, ScopedJoinRequestError,
    ScopedJoinRequestRecorded, ScopedRoomError, ScopedSessionVisibility, ScopedSyncHandle,
    admission, authoring, governance,
    join_guard::{JoinGuard, WorkCheck},
    session, sync,
};

/// 6e E2: how long a link device asks a requester over its verification
/// rate to wait before it asks again; also the non-member catch-up fallback.
pub(super) const JOIN_WORK_BUSY_RETRY_AFTER_MS: u32 = 5_000;
/// A short retry after temporary readiness failure or newly learned membership.
pub(super) const JOIN_NOT_READY_RETRY_AFTER_MS: u32 = 500;
/// How long a link device waits for the requester to close after it ended
/// a join-link session (see `linger`).
const JOIN_LINK_LINGER: std::time::Duration = std::time::Duration::from_secs(5);

/// Bound on reading each join-phase frame. Matches the handshake's own
/// [`super::SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT`]: the join exchange is
/// handshake-adjacent (small, fixed-shape frames, no bulk transfer) and
/// deserves the same generous-but-bounded treatment.
pub const SCOPED_JOIN_FRAME_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Bound on writing each join-phase frame.
pub const SCOPED_JOIN_FRAME_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Plan slice S37f: how many frames a joiner drops before its answer, which
/// only a responder that holds the joiner for a member sends ahead of it --
/// its sync loop's opening heads and live frames, one heads frame per scope
/// page, every writer lane of a large Space included. The establishment
/// deadline bounds the wait too.
const SCOPED_JOIN_MAX_SKIPPED_FRAMES: usize = 65_536;
/// Plan slice S37f: the most denials of one account a removal notice serves,
/// newest first.
const SCOPED_REMOVAL_NOTICE_DENIALS: usize = 4;
/// Plan slice S37f: the most Space-scope operations a removal notice pushes
/// unasked -- the part of the denials' causal past the peer lacks, oldest
/// first; one far further behind learns the rest from its next notice.
const SCOPED_REMOVAL_NOTICE_PUSH: usize = 16 * ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS;
/// Plan slice S37f: how long a removal notice waits for the peer's next
/// frame before it closes.
const SCOPED_REMOVAL_NOTICE_IDLE: std::time::Duration = std::time::Duration::from_secs(5);
/// Plan slice S37f: the longest a removal notice serves one peer, writes
/// included.
const SCOPED_REMOVAL_NOTICE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);
/// Plan slice S37f: the most frames of the peer's a removal notice reads,
/// whatever they are.
const SCOPED_REMOVAL_NOTICE_FRAMES: usize = 256;
/// Plan slice S37f: the least time between two removal notices to one
/// account in one room; a device of it dialing sooner is closed at once.
const SCOPED_REMOVAL_NOTICE_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(60);
/// Plan slice S37f: the most removal notices this app serves at once.
const SCOPED_REMOVAL_NOTICE_CONCURRENCY: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum ScopedJoinError {
    #[error(transparent)]
    App(#[from] ScopedRoomError),
    #[error(transparent)]
    Sync(#[from] sync::ScopedSyncError),
    #[error(transparent)]
    Frame(#[from] GenericFrameIoError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// The peer closed the join phase with a typed `RoomScopedFrame::Close`.
    #[error("scoped join peer closed with code {code} (retry_after_ms {retry_after_ms:?})")]
    ClosedByPeer {
        code: u16,
        retry_after_ms: Option<u32>,
    },
    /// This side locally detected the peer is not authorized to join: an
    /// unknown, cancelled, already-accepted or expired invite reference, a
    /// join request or acceptance whose claimed identity does not match
    /// this session's own authenticated peer, or an acceptance
    /// `admit_batch` itself did not admit. See the module doc's "Failure
    /// handling".
    #[error("peer is not authorized to join this scoped room")]
    Unauthorized,
    /// A structural join-phase violation: an unexpected frame kind where a
    /// specific one was required, including any frame at all before the
    /// invitee's own two join frames complete.
    #[error("scoped join protocol violation: {0}")]
    Protocol(&'static str),
    /// ADR 0055 plan slice S25b2: a fault from the local join-policy/request-
    /// book use cases (`join_request::ScopedRoomUseCases::record_join_request`/
    /// `approve_join_request`) other than the specific outcomes
    /// [`run_link_issuer_join`] maps to a typed `JoinLinkResponse::Refused`.
    #[error(transparent)]
    JoinRequest(#[from] ScopedJoinRequestError),
    /// A join-link requester's self-asserted display name exceeded its wire
    /// bound.
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    /// The link device answered `JoinLinkResponse::Refused` (ADR 0055 plan
    /// slice S25b2, owner decision 23).
    #[error("the link device refused the join request: {0:?}")]
    LinkRefused(RoomScopedJoinLinkRefusal),
    /// 6e E1: the proof of a join link's key could not be signed.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// 6e E2: the link device asks the join for proof of work first.
    #[error("the link device asks {} bits of work first", .0.bits)]
    WorkRequired(RoomJoinLinkWorkAsk),
    /// 6e E2: this device could not make or check a join's work.
    #[error("the join work is unavailable")]
    WorkUnavailable,
}

impl From<hub_core::room_scoped_session::JoinLinkTextError> for ScopedJoinError {
    fn from(error: hub_core::room_scoped_session::JoinLinkTextError) -> Self {
        match error {
            hub_core::room_scoped_session::JoinLinkTextError::Limit(error) => Self::Limit(error),
            hub_core::room_scoped_session::JoinLinkTextError::Malformed => {
                Self::Crypto(hub_crypto::CryptoError::InvalidProtocolBody)
            }
        }
    }
}

/// Runs the S11b2 join exchange (if `session`'s visibility or a ticket calls
/// for one) over the exact stream [`sync::establish_sync_stream`]
/// establishes, then falls through to the ordinary S11b1 sync loop on the
/// same stream -- see the module doc. `invite_ticket` is required when this
/// side is a self-classified invitee (`local_role == INITIATOR` and
/// `visibility == Invitee`), makes an initiator run the invitee side
/// whatever it classified itself (see the module doc's "Who runs which
/// side"), and is ignored by a responder.
/// `device` -- ADR 0055 plan slice S23c2a -- is taken by owned `Arc` rather
/// than by reference: this function's own last step,
/// [`sync::spawn_from_established_stream`], spawns this session's dedicated
/// task and must hand it a value that outlives this call, which a borrowed
/// `&DeviceKeyBundle` cannot do (`DeviceKeyBundle` has no `Clone`, so an
/// `Arc` is the only way to share it). Every caller here already holds one:
/// `session_runtime.rs`'s own runtime keeps the device it was spawned with
/// for exactly its own long-running tasks' sake.
pub async fn establish_and_join_scoped_session(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
    device: Arc<DeviceKeyBundle>,
    invite_ticket: Option<&ScopedInviteTicket>,
    now_ms: u64,
) -> Result<ScopedSyncHandle, ScopedJoinError> {
    establish_and_join_scoped_session_outcome(app, link, session, device, invite_ticket, now_ms)
        .await?
        .into_handle()
}

pub(super) async fn establish_and_join_scoped_session_outcome(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
    device: Arc<DeviceKeyBundle>,
    invite_ticket: Option<&ScopedInviteTicket>,
    now_ms: u64,
) -> Result<ScopedJoinLinkAnswer, ScopedJoinError> {
    let room_id = session.room_id;
    let peer_account_id = session.peer_account_id;
    let local_role = session.local_role;
    let visibility = session.visibility;

    let peer_device = (session.peer_device_id, session.peer_device_generation);
    let (mut send, mut recv) = sync::establish_sync_stream(&link, &session).await?;

    // Plan slice S37f: a removed peer gets its removal notice and nothing
    // else (see the module doc).
    if local_role == RoomScopedSessionRole::RESPONDER
        && visibility == ScopedSessionVisibility::Removed
    {
        run_removal_notice(&app, &mut send, &mut recv, room_id, peer_account_id, None).await?;
        return Err(ScopedJoinError::Unauthorized);
    }
    // G3-04: a peer admitted to the governance catch-up alone opens as a member, or is
    // refused; it never reaches a join exchange or the sync loop. A `Hidden` one runs it blind
    // (owner decision 2026-10-25): as for a Space this device holds nothing of.
    if local_role == RoomScopedSessionRole::RESPONDER
        && matches!(
            visibility,
            ScopedSessionVisibility::CatchUp | ScopedSessionVisibility::Hidden
        )
    {
        let blind = visibility == ScopedSessionVisibility::Hidden;
        let opening = read_frame(&mut recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
        if let RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } = opening.kind
        {
            return Err(ScopedJoinError::ClosedByPeer {
                code: code.reader_code().code(),
                retry_after_ms,
            });
        }
        if !super::join_catch_up::member_opening(&opening) {
            let error = ScopedJoinError::Unauthorized;
            refuse_join_error(&mut send, &mut recv, &error).await;
            link.close(
                u32::from(RoomScopedCloseCode::UNAUTHORIZED.code()),
                b"join refused",
            );
            return Err(error);
        }
        // A Space this device holds nothing of yet but is in -- just joined, or listed by the
        // account's directory on a restored or new device -- takes its history from the issuer
        // or a hinted member with no proof to give first. Anyone else, or once the history
        // came, proves first.
        let awaited = if blind {
            None
        } else {
            awaited_history(&app, room_id, peer_account_id)?
        };
        let retry_after_ms = recover_member_opening(
            &app,
            &mut send,
            &mut recv,
            room_id,
            peer_account_id,
            link.remote().endpoint_id(),
            opening,
            awaited.as_deref(),
            blind,
        )
        .await?;
        return Ok(ScopedJoinLinkAnswer::Ended {
            retry_after_ms: Some(retry_after_ms),
        });
    }
    let is_invitee = visibility == ScopedSessionVisibility::Invitee;
    let mut joined = false;
    if local_role == RoomScopedSessionRole::RESPONDER && is_invitee {
        if let LinkIssuerOutcome::Ended { retry_after_ms } = run_issuer_join(
            &app,
            &mut send,
            &mut recv,
            room_id,
            peer_account_id,
            link.remote().endpoint_id(),
            &device,
            now_ms,
        )
        .await?
        {
            return Ok(ScopedJoinLinkAnswer::Ended { retry_after_ms });
        }
        joined = true;
    } else if local_role == RoomScopedSessionRole::INITIATOR
        && (is_invitee || invite_ticket.is_some())
    {
        let ticket = invite_ticket.ok_or(ScopedJoinError::Protocol(
            "an invitee-visibility session requires an invite ticket to join",
        ))?;
        // A member already, the peer answered; no join ran over this session.
        joined = run_invitee_join(&app, &mut send, &mut recv, ticket, &device, now_ms).await?;
        if joined {
            app.scoped_room_runtime.note_joining(
                room_id,
                peer_account_id,
                link.remote().endpoint_id(),
            );
            app.scoped_room_runtime.history_backfill().join_ran(
                &app,
                room_id,
                peer_account_id,
                peer_device.0,
                peer_device.1,
                tokio::time::Instant::now(),
            );
        }
    }
    // Otherwise neither side is joining: no join exchange to run, exactly
    // `spawn_scoped_sync`'s own existing behaviour.

    let handle = sync::spawn_from_established_stream(
        app,
        link,
        room_id,
        peer_account_id,
        peer_device,
        send,
        recv,
        device,
    );
    Ok(ScopedJoinLinkAnswer::Joined(if joined {
        handle.mark_joined()
    } else {
        handle
    }))
}

/// Plan slice S37f: the removal notice for a peer the handshake classified
/// [`ScopedSessionVisibility::Removed`], over the stream
/// [`sync::establish_sync_stream`] establishes -- see the module doc and
/// [`run_removal_notice`]. The session ends with it.
pub(super) async fn serve_removal_notice(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
) -> Result<(), ScopedJoinError> {
    let (mut send, mut recv) = sync::establish_sync_stream(&link, &session).await?;
    run_removal_notice(
        &app,
        &mut send,
        &mut recv,
        session.room_id,
        session.peer_account_id,
        None,
    )
    .await
}

/// Plan slice S37f: this app's removal notices -- when each removed account
/// was last served one in each room, and how many are being served now --
/// so a removed device redialing again and again, or many at once, costs
/// this device a bounded amount of work ([`SCOPED_REMOVAL_NOTICE_COOLDOWN`],
/// [`SCOPED_REMOVAL_NOTICE_CONCURRENCY`]). Held by the app's
/// `registry::ScopedRoomRuntime`.
#[derive(Default)]
pub(super) struct ScopedRemovalNotices {
    book: Mutex<RemovalNoticeBook>,
}

#[derive(Default)]
struct RemovalNoticeBook {
    /// When each `(room, account)` was last served a notice; entries past
    /// the cooldown are pruned as new ones are added.
    served: BTreeMap<(RoomId, AccountId), tokio::time::Instant>,
    /// Notices being served right now.
    serving: usize,
}

impl ScopedRemovalNotices {
    /// Starts a notice for `peer_account_id` in `room_id`, unless one was
    /// served there within [`SCOPED_REMOVAL_NOTICE_COOLDOWN`] or
    /// [`SCOPED_REMOVAL_NOTICE_CONCURRENCY`] are being served: the returned
    /// guard counts it until it drops.
    fn begin(&self, room_id: RoomId, peer_account_id: AccountId) -> Option<RemovalNoticeGuard<'_>> {
        let now = tokio::time::Instant::now();
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let recent = book
            .served
            .get(&(room_id, peer_account_id))
            .is_some_and(|at| now.saturating_duration_since(*at) < SCOPED_REMOVAL_NOTICE_COOLDOWN);
        if recent || book.serving >= SCOPED_REMOVAL_NOTICE_CONCURRENCY {
            return None;
        }
        book.served
            .retain(|_, at| now.saturating_duration_since(*at) < SCOPED_REMOVAL_NOTICE_COOLDOWN);
        book.served.insert((room_id, peer_account_id), now);
        book.serving += 1;
        Some(RemovalNoticeGuard { notices: self })
    }
}

/// One removal notice being served, counted until this drops.
struct RemovalNoticeGuard<'a> {
    notices: &'a ScopedRemovalNotices,
}

impl Drop for RemovalNoticeGuard<'_> {
    fn drop(&mut self) {
        let mut book = self
            .notices
            .book
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        book.serving = book.serving.saturating_sub(1);
    }
}

/// Serves `peer_account_id`, removed from `room_id` (see the module doc), its
/// removal notice over `send` and `recv`, then closes `UNAUTHORIZED`: at most
/// one per [`SCOPED_REMOVAL_NOTICE_COOLDOWN`] for the account there and
/// [`SCOPED_REMOVAL_NOTICE_CONCURRENCY`] at once -- past either the close
/// comes at once -- and the whole of it within
/// [`SCOPED_REMOVAL_NOTICE_DEADLINE`] ([`serve_notice`]). `opening`, when
/// some, is the frame the peer's session opened with, already read.
async fn run_removal_notice(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    room_id: RoomId,
    peer_account_id: AccountId,
    opening: Option<RoomScopedFrame>,
) -> Result<(), ScopedJoinError> {
    let notices = app.scoped_room_runtime.removal_notices();
    let outcome = if let Some(_serving) = notices.begin(room_id, peer_account_id) {
        let notice = serve_notice(app, send, recv, room_id, peer_account_id, opening);
        tokio::time::timeout(SCOPED_REMOVAL_NOTICE_DEADLINE, notice)
            .await
            .unwrap_or(Ok(NoticeEnd::Served))
    } else {
        Ok(NoticeEnd::Served)
    };
    finish_removal_notice(send, recv, outcome).await
}

/// This service owns every terminal notice frame, including its errors.
async fn finish_removal_notice(
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    outcome: Result<NoticeEnd, ScopedJoinError>,
) -> Result<(), ScopedJoinError> {
    match outcome {
        Ok(NoticeEnd::PeerClosed) => return Ok(()),
        Err(error) => {
            refuse_join_error(send, recv, &error).await;
            return Err(error);
        }
        Ok(NoticeEnd::Served) => {}
    }
    if write_close(
        send,
        RoomScopedCloseCode::UNAUTHORIZED,
        SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    )
    .await
    .is_ok()
    {
        linger(recv).await;
    }
    Ok(())
}

/// The notice already wrote its terminal frame. Never send its error through the
/// join-link caller's generic refusal writer a second time.
fn link_removal_outcome(outcome: Result<(), ScopedJoinError>) -> LinkIssuerOutcome {
    let mut retry_after_ms = None;
    if let Err(error) = outcome {
        tracing::debug!(?error, "scoped join removal notice ended");
        if close_code_for(&error) == Some(RoomScopedCloseCode::BUSY) {
            retry_after_ms = Some(JOIN_NOT_READY_RETRY_AFTER_MS);
        }
    }
    LinkIssuerOutcome::Ended { retry_after_ms }
}

/// How [`serve_notice`] ended.
enum NoticeEnd {
    /// It served what it had, or had nothing to serve.
    Served,
    /// The peer closed the session itself.
    PeerClosed,
}

/// The removal notice itself (see the module doc): up to
/// [`SCOPED_REMOVAL_NOTICE_DENIALS`] denials of the peer's account, the
/// newest first, that ended one of its membership incarnations, and their
/// causal past in the Space scope. The peer's session opens with its heads,
/// which name what of the Space scope it holds; only the part of that past
/// it lacks is pushed, oldest first, at most [`SCOPED_REMOVAL_NOTICE_PUSH`]
/// operations, so a device far behind admits the whole of it in order. Then
/// the peer's `WantOps` and `AuthorityRequest` frames are answered within
/// the denials' past -- its operations, and the authorities of the accounts
/// that authored them -- until it goes quiet for
/// [`SCOPED_REMOVAL_NOTICE_IDLE`] or has sent
/// [`SCOPED_REMOVAL_NOTICE_FRAMES`] frames, every one of them counted.
/// Nothing when the account is a member, or no denial here ended its
/// membership.
async fn serve_notice(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    room_id: RoomId,
    peer_account_id: AccountId,
    opening: Option<RoomScopedFrame>,
) -> Result<NoticeEnd, ScopedJoinError> {
    let state = governance::state(app, room_id)?;
    let denial_ids = removal_denials(&state, peer_account_id);
    if denial_ids.is_empty() {
        return Ok(NoticeEnd::Served);
    }
    let space = authoring::space_scope(room_id);
    let store = app.store();
    let space_id = derive_room_scope_id(&space).map_err(ScopedRoomError::from)?;
    let past = past_of(store, space_id, denial_ids.iter().copied())?;
    let authors: BTreeSet<AccountId> = past
        .values()
        .map(|operation| operation.unsigned.id_body.author_account_id)
        .collect();

    // What the peer holds of the Space scope, by the heads its session
    // opened with; frames it sent before them are answered below.
    let mut frames_read = 0_usize;
    let mut waiting: VecDeque<RoomScopedFrame> = opening.into_iter().collect();
    let mut held_heads: Option<Vec<RoomOperationId>> = None;
    let mut before_heads: VecDeque<RoomScopedFrame> = VecDeque::new();
    while held_heads.is_none() && frames_read < SCOPED_REMOVAL_NOTICE_FRAMES {
        let frame = match waiting.pop_front() {
            Some(frame) => frame,
            None => match read_frame(recv, SCOPED_REMOVAL_NOTICE_IDLE).await {
                Ok(frame) => frame,
                Err(_) => break,
            },
        };
        frames_read += 1;
        match frame.kind {
            RoomScopedFrameKind::Heads { scope, heads, .. } if scope == space => {
                held_heads = Some(heads.into_inner());
            }
            RoomScopedFrameKind::Close { .. } => return Ok(NoticeEnd::PeerClosed),
            // Only a request the notice answers is kept for later, each
            // small: an honest device sends its Space heads first, and
            // whatever else it sent before them is dropped.
            RoomScopedFrameKind::WantOps { .. } | RoomScopedFrameKind::AuthorityRequest { .. } => {
                before_heads.push_back(frame);
            }
            _ => {}
        }
    }
    let held = held_of(store, space_id, &past, held_heads.unwrap_or_default())?;
    let missing: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = past
        .iter()
        .filter(|(operation_id, _)| !held.contains(*operation_id))
        .map(|(operation_id, operation)| (*operation_id, operation.clone()))
        .collect();
    let mut push: Vec<SignedRoomScopedOperation> = Vec::new();
    for operation_id in sync::oldest_first(&missing, &denial_ids)
        .into_iter()
        .take(SCOPED_REMOVAL_NOTICE_PUSH)
    {
        if let Some(operation) = missing.get(&operation_id) {
            push.push(operation.clone());
        }
    }
    for frame in sync::ops_push_frames(store, push)? {
        write_frame(send, &frame, SCOPED_JOIN_FRAME_WRITE_TIMEOUT).await?;
    }

    while frames_read < SCOPED_REMOVAL_NOTICE_FRAMES || !before_heads.is_empty() {
        let frame = match before_heads.pop_front() {
            Some(frame) => frame,
            None => match read_frame(recv, SCOPED_REMOVAL_NOTICE_IDLE).await {
                Ok(frame) => {
                    frames_read += 1;
                    frame
                }
                Err(_) => break,
            },
        };
        let frames = match frame.kind {
            RoomScopedFrameKind::WantOps { operation_ids } => {
                let wanted = operation_ids
                    .as_slice()
                    .iter()
                    .filter_map(|operation_id| past.get(operation_id))
                    .cloned()
                    .collect();
                sync::ops_push_frames(store, wanted)?
            }
            RoomScopedFrameKind::AuthorityRequest { account_id, nonce } => {
                let authority = if authors.contains(&account_id) {
                    match app.scoped_rooms().resolve_authority(room_id, account_id) {
                        Ok(authority) => Some(authority),
                        Err(ScopedRoomError::AuthorityUnavailable { .. }) => None,
                        Err(other) => return Err(other.into()),
                    }
                } else {
                    None
                };
                match authority {
                    Some(authority) => {
                        sync::authority_response_frames(account_id, nonce, &authority)?
                    }
                    None => vec![RoomScopedFrame {
                        version: WireVersion::new(),
                        kind: RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce },
                    }],
                }
            }
            RoomScopedFrameKind::Close { .. } => return Ok(NoticeEnd::PeerClosed),
            _ => continue,
        };
        for frame in frames {
            write_frame(send, &frame, SCOPED_JOIN_FRAME_WRITE_TIMEOUT).await?;
        }
    }
    Ok(NoticeEnd::Served)
}

/// Up to [`SCOPED_REMOVAL_NOTICE_DENIALS`] denials of `account_id` that
/// ended one of its membership incarnations, the newest first; none while it
/// is a member.
fn removal_denials(state: &GovernanceState, account_id: AccountId) -> Vec<RoomOperationId> {
    if state.is_member(account_id) {
        return Vec::new();
    }
    let mut denials: Vec<(u64, RoomOperationId)> = state
        .denials_of(account_id)
        .filter(|(_, denial)| !denial.ended.is_empty())
        .map(|(operation_id, _)| (state.created_at(operation_id).unwrap_or(0), operation_id))
        .collect();
    denials.sort_by_key(|denial| std::cmp::Reverse(*denial));
    denials.truncate(SCOPED_REMOVAL_NOTICE_DENIALS);
    denials
        .into_iter()
        .map(|(_, operation_id)| operation_id)
        .collect()
}

/// The frames a removed account's live session ends with
/// (`super::writer`'s "Authority loss"): the denials that removed it from
/// `room_id` ([`removal_denials`]), oldest first. The session ran up to the
/// removal, so its device holds their causal past as a rule; what it lacks
/// the removal notice serves on its next dial.
pub(super) fn removal_frames(
    app: &HubApp,
    state: &GovernanceState,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<Vec<RoomScopedFrame>, ScopedJoinError> {
    let space_id =
        derive_room_scope_id(&authoring::space_scope(room_id)).map_err(ScopedRoomError::from)?;
    let store = app.store();
    let mut denials = Vec::new();
    for operation_id in removal_denials(state, account_id).into_iter().rev() {
        if let Some(operation) = store
            .room_scoped_durable_operation(space_id, operation_id)
            .map_err(ScopedRoomError::from)?
        {
            denials.push(operation);
        }
    }
    if denials.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sync::ops_push_frames(store, denials)?)
}

/// Every operation of the Space scope `space_id` reachable from `roots`
/// through same-scope parents, the roots included when stored: one durable
/// point read each (ADR 0055 plan slice S46m), never the scope's history.
fn past_of(
    store: &Store,
    space_id: RoomScopeId,
    roots: impl IntoIterator<Item = RoomOperationId>,
) -> Result<BTreeMap<RoomOperationId, SignedRoomScopedOperation>, ScopedRoomError> {
    let mut past = BTreeMap::new();
    let mut walk: Vec<RoomOperationId> = roots.into_iter().collect();
    while let Some(operation_id) = walk.pop() {
        if past.contains_key(&operation_id) {
            continue;
        }
        let Some(operation) = store.room_scoped_durable_operation(space_id, operation_id)? else {
            continue;
        };
        walk.extend(parents_of(&operation));
        past.insert(operation_id, operation);
    }
    Ok(past)
}

/// Of `past`, what a peer holding `heads` of the Space scope `space_id`
/// holds: every operation of it reachable from them through same-scope
/// parents. Operations outside `past` on the way are read from the store,
/// at most [`SCOPED_REMOVAL_NOTICE_PUSH`] of them; past that bound what they
/// lead to counts as lacking, which at worst pushes some of it again.
fn held_of(
    store: &Store,
    space_id: RoomScopeId,
    past: &BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    heads: Vec<RoomOperationId>,
) -> Result<BTreeSet<RoomOperationId>, ScopedRoomError> {
    let mut held = BTreeSet::new();
    let mut outside = BTreeSet::new();
    let mut walk = heads;
    while let Some(operation_id) = walk.pop() {
        let parents = match past.get(&operation_id) {
            Some(operation) => {
                if !held.insert(operation_id) {
                    continue;
                }
                parents_of(operation)
            }
            None => {
                if outside.len() >= SCOPED_REMOVAL_NOTICE_PUSH || !outside.insert(operation_id) {
                    continue;
                }
                match store.room_scoped_durable_operation(space_id, operation_id)? {
                    Some(operation) => parents_of(&operation),
                    None => continue,
                }
            }
        };
        walk.extend(parents);
    }
    Ok(held)
}

/// An operation's same-scope parents: its previous operation and its causal
/// parents.
fn parents_of(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let body = &operation.unsigned.id_body;
    let mut parents = body.causal_parents.as_slice().to_vec();
    parents.extend(body.previous_operation_id);
    parents
}

/// Whether `peer_account_id` joined `room_id` once and is no member of it
/// by this device's state (plan slice S37f): a device of it dialing as a
/// member is served its removal notice.
fn removed_from_space(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
) -> Result<bool, ScopedRoomError> {
    let state = governance::state(app, room_id)?;
    Ok(!state.is_member(peer_account_id) && state.has_joined(peer_account_id))
}

/// The issuer side of the join exchange: reads the first join-phase frame
/// (a ticket holder's `JoinRequest`, or -- ADR 0055 plan slice S25b2, owner
/// decision 23 -- a previously-approved requester's `JoinLinkRequest`,
/// reconnecting through the same link with no ticket of its own to build one
/// from) and hands off to [`finish_ticket_join`] for the shared tail once it
/// holds `(request, invite_operation_id)` either way.
#[allow(clippy::too_many_arguments)]
async fn run_issuer_join(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    room_id: RoomId,
    peer_account_id: AccountId,
    peer_endpoint: IrohEndpointId,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<LinkIssuerOutcome, ScopedJoinError> {
    let request_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
    let (request, invite_operation_id) = match request_frame.kind {
        RoomScopedFrameKind::JoinRequest(request, invite_operation_id) => {
            (request, invite_operation_id)
        }
        RoomScopedFrameKind::JoinLinkRequest { .. } => {
            // This function only ever runs for a peer the handshake already
            // classified `Invitee` (see `establish_and_join_scoped_session`),
            // which means it already found this peer's own active invite
            // moments ago -- hand it straight back so the peer can build a
            // `JoinRequest` from it, the same as any other ticket holder.
            let Some(invite_operation) =
                session::active_invite_operation(app, room_id, peer_account_id, now_ms)?
            else {
                // Defensive only: unreachable in practice per the note above.
                return Err(abort(send, ScopedJoinError::Unauthorized).await);
            };
            write_frame(
                send,
                &RoomScopedFrame {
                    version: WireVersion::new(),
                    kind: RoomScopedFrameKind::JoinLinkResponse {
                        result: RoomScopedJoinLinkResult::InviteIssued(invite_operation),
                    },
                },
                SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
            )
            .await?;
            let next_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
            match next_frame.kind {
                RoomScopedFrameKind::JoinRequest(request, invite_operation_id) => {
                    (request, invite_operation_id)
                }
                RoomScopedFrameKind::Close {
                    code,
                    retry_after_ms,
                } => {
                    return Err(ScopedJoinError::ClosedByPeer {
                        code: code.reader_code().code(),
                        retry_after_ms,
                    });
                }
                _ => {
                    return Err(abort(
                        send,
                        ScopedJoinError::Protocol(
                            "expected a join request right after the invite was issued",
                        ),
                    )
                    .await);
                }
            }
        }
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => {
            return Err(ScopedJoinError::ClosedByPeer {
                code: code.reader_code().code(),
                retry_after_ms,
            });
        }
        // Plan slice S37f: a device of a removed account that still reads
        // itself a member dials as one; it learns of its removal instead.
        _ if removed_from_space(app, room_id, peer_account_id)? => {
            let opening = Some(request_frame);
            run_removal_notice(app, send, recv, room_id, peer_account_id, opening).await?;
            return Err(ScopedJoinError::Unauthorized);
        }
        _ if super::join_catch_up::member_opening(&request_frame) => {
            let retry_after_ms = recover_member_opening(
                app,
                send,
                recv,
                room_id,
                peer_account_id,
                peer_endpoint,
                request_frame,
                // L8 (kept by decision): no proof first here, as the `join_catch_up_tests` require.
                Some(&[]),
                false,
            )
            .await?;
            return Ok(LinkIssuerOutcome::Ended {
                retry_after_ms: Some(retry_after_ms),
            });
        }
        _ => {
            return Err(abort(
                send,
                ScopedJoinError::Protocol(
                    "expected a join request as the first frame from a non-member peer",
                ),
            )
            .await);
        }
    };

    finish_ticket_join(
        app,
        send,
        recv,
        room_id,
        peer_account_id,
        device,
        request,
        invite_operation_id,
        now_ms,
    )
    .await?;
    Ok(LinkIssuerOutcome::Joined)
}

/// The join exchange's shared tail once `(request, invite_operation_id)` is
/// in hand, whichever frame produced it: validates the request, reads and
/// admits the invitee's `JoinAccepted`, seals every open channel's current
/// epoch to the new member, and echoes the acceptance back. Shared (ADR 0055
/// plan slice S25b2) by [`run_issuer_join`]'s own direct `JoinRequest` and reconnecting-invitee
/// paths and by [`run_link_issuer_join`]'s `ApproveNow` path, both of which
/// reach this exact point once an invite has been issued or already exists.
// Keep the authenticated peer, room, request and issuing device explicit at ticket admission.
#[allow(clippy::too_many_arguments)]
async fn finish_ticket_join(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    room_id: RoomId,
    peer_account_id: AccountId,
    device: &DeviceKeyBundle,
    request: SignedRoomTargetJoinRequest,
    invite_operation_id: RoomOperationId,
    now_ms: u64,
) -> Result<(), ScopedJoinError> {
    match finish_ticket_join_inner(
        app,
        send,
        recv,
        room_id,
        peer_account_id,
        device,
        request,
        invite_operation_id,
        now_ms,
    )
    .await
    {
        Ok(()) => Ok(()),
        Err(error) => Err(abort(send, error).await),
    }
}

#[allow(clippy::too_many_arguments)]
async fn finish_ticket_join_inner(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    room_id: RoomId,
    peer_account_id: AccountId,
    device: &DeviceKeyBundle,
    request: SignedRoomTargetJoinRequest,
    invite_operation_id: RoomOperationId,
    now_ms: u64,
) -> Result<(), ScopedJoinError> {
    validate_join_request(
        app,
        room_id,
        peer_account_id,
        &request,
        invite_operation_id,
        now_ms,
    )?;

    let accepted_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
    let operation = match accepted_frame.kind {
        RoomScopedFrameKind::JoinAccepted(operation) => operation,
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => {
            return Err(ScopedJoinError::ClosedByPeer {
                code: code.reader_code().code(),
                retry_after_ms,
            });
        }
        _ => {
            return Err(ScopedJoinError::Protocol(
                "expected the join acceptance right after the join request",
            ));
        }
    };
    let operation_id = operation.unsigned.operation_id;
    // Never trust the wire ticket/request: the acceptance must genuinely
    // be authored by the account this exact session authenticated as its
    // peer during the S11a handshake, not merely claim to be.
    if operation.unsigned.id_body.author_account_id != peer_account_id {
        return Err(ScopedJoinError::Unauthorized);
    }
    let use_cases = app.scoped_rooms();
    // R-SYNC-6: the joiner's authority, held in memory since its handshake,
    // is stored now that its own acceptance is about to be admitted.
    // Re-check after the peer's acceptance read, before importing or persisting its authority.
    let state = governance::state(app, room_id)?;
    if let Err(error) = use_cases.require_new_member_capacity(&state, peer_account_id) {
        return Err(error.into());
    }
    use_cases.persist_admitted_peer_authority(room_id, peer_account_id)?;
    // ADR 0055 plan slice S26: this session's own authenticated peer is
    // exactly who this acceptance arrived from, so it is attributed to it --
    // see `registry::ScopedLiveAdmission::origin`. ADR 0055 plan slice M11c:
    // admitted here, the issuer, it starts a broadcast under gossip.
    let arrival = admission::ScopedArrival::JoinAcceptance {
        origin: peer_account_id,
    };
    let report = use_cases.admit_batch_with_arrival(
        room_id,
        vec![operation.clone()],
        Vec::new(),
        arrival,
    )?;
    // ADR 0055 plan slice S31b: only a join that founds a membership
    // completes. `validate_join_request` refused an invite predating a
    // denial of the joiner already; the room's governance may still admit an
    // acceptance without effect -- its issuer lost the right to invite, say
    // -- or hold one missing evidence pending: both are refused. It judges a
    // record only as it inserts it, so such an acceptance is stored as
    // evidence first (plan slice S46m).
    let founded = report.admitted.contains(&operation_id)
        && governance::state(app, room_id)?.is_effective(operation_id);
    let invite_author = governance::state(app, room_id)?
        .invite(invite_operation_id)
        .map(|invite| invite.issuer_account_id);
    tracing::debug!(
        target: super::diag::JOIN,
        room = %crate::latency_trace::Short(room_id.as_bytes()),
        joiner = %crate::latency_trace::Short(peer_account_id.as_bytes()),
        invite = %crate::latency_trace::Short(invite_operation_id.as_bytes()),
        invite_issuer = ?invite_author.map(|id| crate::latency_trace::Short(id.as_bytes()).to_string()),
        issued_here = invite_author == use_cases.local_account_id().ok(),
        founded,
        pending = report.pending.len(),
        "join exchange: this device finishes an invitee's join"
    );
    if !founded {
        return Err(ScopedJoinError::Unauthorized);
    }

    // ADR 0055 plan slice S34d: see the module doc's "Issuer-side sealing
    // rule".
    let sealed = use_cases.seal_join(device, room_id, peer_account_id, now_ms);
    tracing::debug!(
        target: super::diag::JOIN,
        room = %crate::latency_trace::Short(room_id.as_bytes()),
        joiner = %crate::latency_trace::Short(peer_account_id.as_bytes()),
        error = ?sealed.as_ref().err(),
        "join exchange: join seals"
    );
    sealed?;

    // This is the join exchange's very last frame: `finish_ticket_join` does
    // not return until this write completes, and the caller
    // (`establish_and_join_scoped_session`/`establish_and_answer_join_link`)
    // does not hand the stream to the ordinary sync loop until this function
    // has already returned -- see the module doc's note right after step 5.
    write_frame(
        send,
        &RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::JoinAccepted(operation),
        },
        SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    )
    .await?;
    Ok(())
}

/// The issuer's own local pre-check on the invitee's `JoinRequest` (see the
/// module doc's step 2): resolves `invite_operation_id` against this
/// device's own locally admitted Space state -- never the wire ticket --
/// and cross-checks every identity involved against `peer_account_id`,
/// this session's own cryptographically authenticated peer. A peer under an
/// effective ban is refused whatever it presents (ADR 0055 plan slice S31b),
/// and so is one whose invite predates a kick, ban or leave of it the
/// invite's read had not seen (`GovernanceState::open_invites_to`): its
/// acceptance would have no effect, so none is signed or stored, however
/// often it retries (plan slice S46m).
fn validate_join_request(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    request: &SignedRoomTargetJoinRequest,
    invite_operation_id: RoomOperationId,
    now_ms: u64,
) -> Result<(), ScopedJoinError> {
    if request.unsigned.requester_account_id != peer_account_id {
        return Err(ScopedJoinError::Unauthorized);
    }
    let state = governance::state(app, room_id)?;
    if state.is_banned(peer_account_id) {
        return Err(ScopedJoinError::Unauthorized);
    }
    app.scoped_rooms()
        .require_new_member_capacity(&state, peer_account_id)?;
    let open = state
        .open_invites_to(peer_account_id, now_ms)
        .any(|(operation_id, _)| operation_id == invite_operation_id);
    if !open {
        return Err(ScopedJoinError::Unauthorized);
    }
    Ok(())
}

/// The invitee side of the join exchange: sends the two join frames and
/// waits for the issuer's echoed acceptance (or a close).
async fn run_invitee_join(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    ticket: &ScopedInviteTicket,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<bool, ScopedJoinError> {
    // An acceptance signed before its invite's own `created_at_ms` is
    // rejected as `BeforeIssue` (`validate_target_invite_acceptance_time`).
    // The invite carries the issuer's clock, so a joiner whose clock lags --
    // or one that read its clock before an open-policy link device authored
    // the invite mid-session (ADR 0055 plan slice S25b2) -- signs no earlier
    // than the invite itself.
    let now_ms = now_ms.max(ticket.invite_operation.unsigned.id_body.created_at_ms);
    let use_cases = app.scoped_rooms();
    let request = use_cases.request_join(device, ticket, now_ms)?;
    write_frame(
        send,
        &RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::JoinRequest(
                request.clone(),
                ticket.invite_operation.unsigned.operation_id,
            ),
        },
        SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    )
    .await?;

    let operation = use_cases.sign_target_invite_acceptance(device, ticket, request, now_ms)?;
    let operation_id = operation.unsigned.operation_id;
    write_frame(
        send,
        &RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::JoinAccepted(operation.clone()),
        },
        SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    )
    .await?;

    // This fully drains the issuer's echo (the join exchange's own last
    // frame) before `run_invitee_join` returns; the caller only hands the
    // stream to the ordinary sync loop's own frame reader afterward, so
    // that loop never has this frame left to see -- see the module doc's
    // note right after step 5. Plan slice S37f: a responder that holds this
    // account for a member answers `JoinAlreadyMember` instead, and its sync
    // loop may send frames ahead of that answer, which are dropped here: its
    // heads follow the answer again (see the module doc's "Already a
    // member").
    let mut skipped = 0;
    let joined = loop {
        let response_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
        match response_frame.kind {
            RoomScopedFrameKind::JoinAccepted(echoed) => {
                if echoed.unsigned.operation_id == operation_id {
                    break true;
                }
                return Err(abort(
                    send,
                    ScopedJoinError::Protocol("issuer echoed a different join acceptance"),
                )
                .await);
            }
            RoomScopedFrameKind::JoinAlreadyMember => break false,
            RoomScopedFrameKind::Close {
                code,
                retry_after_ms,
            } => {
                return Err(ScopedJoinError::ClosedByPeer {
                    code: code.reader_code().code(),
                    retry_after_ms,
                });
            }
            _ if skipped < SCOPED_JOIN_MAX_SKIPPED_FRAMES => skipped += 1,
            _ => {
                return Err(abort(
                    send,
                    ScopedJoinError::Protocol(
                        "expected the issuer's join acceptance or a close frame",
                    ),
                )
                .await);
            }
        }
    };
    // 0.0.1 test #185: joining again ends a leave this device still waits to sign.
    use_cases.cancel_pending_leave(ticket.room_id);
    let rejoined = use_cases
        .record_explicit_rejoin(device, ticket, operation, now_ms)
        .map_err(|error| {
            tracing::warn!(?error, "scoped join: recording the explicit rejoin failed");
            ScopedJoinError::App(ScopedRoomError::SpaceDirectoryUnavailable)
        })?;
    Ok(joined || rejoined)
}

// ---------------------------------------------------------------------------
// ADR 0055 plan slice S25b2, owner decision 23: approval joins, session half.
// A link holder (visibility `Requester`, or `Invitee` reconnecting after
// approval with no ticket of its own) asks the link's own device to join.
// See `session.rs`'s own "Visibility" section for exactly which peer lands
// where; `run_issuer_join`'s own `JoinLinkRequest` arm above covers the
// reconnecting-invitee case, and everything below covers a genuine
// `Requester`.
// ---------------------------------------------------------------------------

/// What [`establish_and_answer_join_link`] leaves behind. `pub(super)` so
/// `session_runtime.rs`'s own `run_inbound_accept` can decide whether a live
/// handle exists to track -- unlike [`establish_and_join_scoped_session`],
/// this never unconditionally hands the caller a handle, since a merely
/// stored or refused request ends the session with nothing to install.
pub(super) enum ScopedJoinLinkAnswer {
    Joined(ScopedSyncHandle),
    Ended { retry_after_ms: Option<u32> },
}

impl ScopedJoinLinkAnswer {
    fn into_handle(self) -> Result<ScopedSyncHandle, ScopedJoinError> {
        match self {
            Self::Joined(handle) => Ok(handle),
            Self::Ended { retry_after_ms } => Err(ScopedJoinError::ClosedByPeer {
                code: if retry_after_ms.is_some() {
                    RoomScopedCloseCode::BUSY
                } else {
                    RoomScopedCloseCode::DONE
                }
                .code(),
                retry_after_ms,
            }),
        }
    }
}

/// Runs the S25b2 join-link exchange for a peer the handshake classified
/// [`ScopedSessionVisibility::Requester`], over the exact stream
/// [`sync::establish_sync_stream`] establishes -- the `Requester` counterpart
/// of [`establish_and_join_scoped_session`]'s own `Member`/`Invitee` paths,
/// called instead of it (never after it: a `Requester` is neither, so
/// neither of that function's own branches would otherwise fire, and it
/// would fall straight through to the ordinary sync loop with no join
/// exchange at all -- exactly what a requester must never reach).
pub(super) async fn establish_and_answer_join_link(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
    device: Arc<DeviceKeyBundle>,
    now_ms: u64,
) -> Result<ScopedJoinLinkAnswer, ScopedJoinError> {
    let room_id = session.room_id;
    let peer_account_id = session.peer_account_id;
    let peer_device = (session.peer_device_id, session.peer_device_generation);
    let transcript_digest = derive_room_scoped_session_transcript_digest(&session.transcript)?;

    let (mut send, mut recv) = sync::establish_sync_stream(&link, &session).await?;

    let answer = run_link_issuer_join(
        &app,
        &mut send,
        &mut recv,
        LinkPeer {
            room_id,
            peer_account_id,
            peer_endpoint: link.remote().endpoint_id(),
            peer_source: link.source_ip(),
            peer_device,
            transcript_digest,
        },
        &device,
        now_ms,
    )
    .await;
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => {
            refuse_join_error(&mut send, &mut recv, &error).await;
            link.close(
                u32::from(
                    close_code_for(&error)
                        .unwrap_or(RoomScopedCloseCode::PROTOCOL)
                        .code(),
                ),
                b"join refused",
            );
            return Err(error);
        }
    };
    match answer {
        LinkIssuerOutcome::Ended { retry_after_ms } => {
            Ok(ScopedJoinLinkAnswer::Ended { retry_after_ms })
        }
        LinkIssuerOutcome::Joined => Ok(ScopedJoinLinkAnswer::Joined(
            sync::spawn_from_established_stream(
                app,
                link,
                room_id,
                peer_account_id,
                peer_device,
                send,
                recv,
                device,
            )
            .mark_joined(),
        )),
    }
}

enum LinkIssuerOutcome {
    Ended { retry_after_ms: Option<u32> },
    Joined,
}

/// Who asks through a link (6e E1): the room, the session's authenticated
/// peer, and the digest of the session's transcript its proof must sign.
#[derive(Clone, Copy)]
struct LinkPeer {
    room_id: RoomId,
    peer_account_id: AccountId,
    /// The endpoint the session's peer dialed from.
    peer_endpoint: IrohEndpointId,
    /// The address the link came from; `None` for a relayed link.
    peer_source: Option<std::net::IpAddr>,
    /// The session's authenticated device: its id and generation.
    peer_device: (DeviceId, u32),
    transcript_digest: RoomScopedSessionTranscriptDigest,
}

/// The link-device (issuer) side of one `JoinLinkRequest` from a genuine
/// `Requester` peer (ADR 0055 plan slice S25b2, owner decision 23; 6e E1).
///
/// The request must carry the proof that its sender holds the key of an
/// effective join link of the room: the link key's signature over the
/// room, the link and this session's transcript digest, which binds both
/// sides' authenticated accounts, devices and fresh handshake nonces, so a
/// proof made for one session -- or by anyone without the link's key -- is
/// refused here, closing the session `UNAUTHORIZED`. A request without a
/// proof, or through a link that admits nobody now (revoked, expired, used
/// up, or its creator lost `invite`), is answered `POLICY_CLOSED`. TH-36: the
/// request must also carry itself as the session's own device signed it
/// ([`SignedRoomJoinLinkRequest`]) -- for this room, link, name and note, at a
/// time within [`ALLOWED_CLOCK_SKEW_MS`] of this device's clock, under an
/// authorization the account's root signed -- which this device stores and
/// every device holding `invite` relays verbatim; one without it is answered
/// `POLICY_CLOSED`, and one that does not hold closes `UNAUTHORIZED`. Then the
/// request must carry the proof of work this device asks (6e E2,
/// `join_guard`): one without it, or too little, is answered
/// `WorkRequired`, and one past the verification rate is closed `BUSY`.
/// Then the request is stored, admitted at once or refused -- see
/// `join_request::ScopedRoomUseCases::record_join_request`'s own doc for
/// exactly how each outcome is decided. `Stored`/`Refused` reply and end the
/// session cleanly (`LinkIssuerOutcome::Ended`, with the written retry hint when BUSY; never
/// an error); `ApproveNow` mints an invite through the link and falls through
/// to [`finish_ticket_join`] exactly like an ordinary ticket holder. Every
/// other device judges that invite by the link's record alone, never by the
/// proof.
async fn run_link_issuer_join(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    peer: LinkPeer,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<LinkIssuerOutcome, ScopedJoinError> {
    let LinkPeer {
        room_id,
        peer_account_id,
        peer_endpoint,
        peer_source,
        peer_device,
        transcript_digest,
    } = peer;
    let first_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
    let (display_name, ext) = match first_frame.kind {
        RoomScopedFrameKind::JoinLinkRequest { display_name, ext } => (display_name, ext),
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => {
            return Err(ScopedJoinError::ClosedByPeer {
                code: code.reader_code().code(),
                retry_after_ms,
            });
        }
        // Plan slice S37f: a device of a removed account that still reads
        // itself a member dials as one; it learns of its removal instead.
        _ if removed_from_space(app, room_id, peer_account_id)? => {
            let opening = Some(first_frame);
            return Ok(link_removal_outcome(
                run_removal_notice(app, send, recv, room_id, peer_account_id, opening).await,
            ));
        }
        _ if super::join_catch_up::member_opening(&first_frame) => {
            let retry_after_ms = recover_member_opening(
                app,
                send,
                recv,
                room_id,
                peer_account_id,
                peer_endpoint,
                first_frame,
                // L8 (kept by decision): no proof first here, as the `join_catch_up_tests` require.
                Some(&[]),
                false,
            )
            .await?;
            return Ok(LinkIssuerOutcome::Ended {
                retry_after_ms: Some(retry_after_ms),
            });
        }
        _ => {
            return Err(ScopedJoinError::Protocol(
                "expected a join-link request as the first frame from a requester peer",
            ));
        }
    };
    let display_name = display_name.map(RoomScopedJoinLinkDisplayName::into_inner);
    let note = ext.note.map(RoomScopedJoinLinkNote::into_inner);

    // 6e E1: an address-only request, of a build from before join links,
    // names no link.
    let Some(proof) = ext.proof else {
        return refuse_join_link(send, recv, RoomScopedJoinLinkRefusal::POLICY_CLOSED).await;
    };
    // TH-36: the request as the session's own device signed it.
    let Some(request) = ext.request else {
        return refuse_join_link(send, recv, RoomScopedJoinLinkRefusal::POLICY_CLOSED).await;
    };
    let statement = &request.statement;
    let signed_here = statement.room_id == room_id
        && statement.requester_account_id == peer_account_id
        && (statement.device_id, statement.device_generation) == peer_device
        && statement.link_operation_id == proof.link_operation_id
        && statement.display_name.as_ref().map(|name| name.as_str()) == display_name.as_deref()
        && statement.note.as_ref().map(|note| note.as_str()) == note.as_deref()
        && statement.requested_at_ms.abs_diff(now_ms) <= ALLOWED_CLOCK_SKEW_MS
        && verify_join_link_request(&request).is_ok();
    if !signed_here {
        return Err(ScopedJoinError::Unauthorized);
    }
    let state = governance::state(app, room_id)?;
    let Some(join_link) = state.join_link(proof.link_operation_id).cloned() else {
        return refuse_join_link(send, recv, RoomScopedJoinLinkRefusal::POLICY_CLOSED).await;
    };
    let possession = RoomJoinLinkPossession {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id,
        link_operation_id: proof.link_operation_id,
        transcript_digest,
    };
    if verify_join_link_possession(join_link.link_key, &possession, proof.signature).is_err() {
        return Err(ScopedJoinError::Unauthorized);
    }
    if join_link.mirror_role.is_some() {
        return refuse_join_link(
            send,
            recv,
            RoomScopedJoinLinkRefusal::MIRROR_ROLE_UNSUPPORTED,
        )
        .await;
    }
    if !state.join_link_admits(join_link.operation_id, now_ms) {
        return refuse_join_link(send, recv, RoomScopedJoinLinkRefusal::POLICY_CLOSED).await;
    }
    drop(state);
    let guard = app.scoped_room_runtime.join_guard();
    let check = guard
        .check(
            room_id,
            join_link.operation_id,
            peer_account_id,
            peer_endpoint,
            peer_source,
            ext.work,
            now_ms,
        )
        .map_err(|_| ScopedJoinError::WorkUnavailable)?;
    match check {
        WorkCheck::Verified => {}
        WorkCheck::Ask(ask) => return ask_join_work(send, recv, ask).await,
        WorkCheck::Busy => {
            write_close_retry(
                send,
                RoomScopedCloseCode::BUSY,
                JOIN_WORK_BUSY_RETRY_AFTER_MS,
            )
            .await?;
            linger(recv).await;
            return Ok(LinkIssuerOutcome::Ended {
                retry_after_ms: Some(JOIN_WORK_BUSY_RETRY_AFTER_MS),
            });
        }
        WorkCheck::Verify {
            challenge,
            work,
            bits,
            retry_bits,
        } => {
            let verified = tokio::task::spawn_blocking(move || {
                hub_crypto::verify_work(JoinGuard::params(), &challenge, &work.work, bits)
            })
            .await
            .map_err(|_| ScopedJoinError::WorkUnavailable)?
            .map_err(|_| ScopedJoinError::WorkUnavailable)?;
            if verified {
                guard.remember_verified(
                    room_id,
                    join_link.operation_id,
                    peer_account_id,
                    work,
                    bits,
                    now_ms,
                );
            } else {
                // R4: a proof that only lacks the level the flood raised may
                // retry once at the calm level, and is not garbage.
                let mut level_rose = false;
                if let Some(retry_bits) = retry_bits
                    && guard.reserve_level_retry(
                        room_id,
                        join_link.operation_id,
                        peer_account_id,
                        &work,
                        now_ms,
                    )
                {
                    level_rose = tokio::task::spawn_blocking(move || {
                        hub_crypto::verify_work(
                            JoinGuard::params(),
                            &challenge,
                            &work.work,
                            retry_bits,
                        )
                        .unwrap_or(false)
                    })
                    .await
                    .map_err(|_| ScopedJoinError::WorkUnavailable)?;
                }
                if !level_rose {
                    guard.note_failed(peer_account_id, peer_endpoint, now_ms);
                }
                let fresh = guard
                    .check(
                        room_id,
                        join_link.operation_id,
                        peer_account_id,
                        peer_endpoint,
                        peer_source,
                        None,
                        now_ms,
                    )
                    .map_err(|_| ScopedJoinError::WorkUnavailable)?;
                if let WorkCheck::Ask(ask) = fresh {
                    return ask_join_work(send, recv, ask).await;
                }
                return Err(ScopedJoinError::WorkUnavailable);
            }
        }
    }

    let use_cases = app.scoped_rooms();
    let recorded = crate::run_store_work(|| {
        use_cases.record_signed_join_request(
            room_id,
            &request,
            &join_link,
            now_ms,
            ext.pending_since_ms,
        )
    });
    let ticket = match recorded {
        Ok(ScopedJoinRequestRecorded::Stored) => {
            reply_join_link(send, RoomScopedJoinLinkResult::RequestStored).await?;
            end_join_link_session(send, recv).await?;
            return Ok(LinkIssuerOutcome::Ended {
                retry_after_ms: None,
            });
        }
        Ok(ScopedJoinRequestRecorded::ApproveNow) => use_cases.admit_through_link(
            device,
            room_id,
            peer_account_id,
            join_link.operation_id,
            now_ms,
        ),
        Err(error) => Err(error),
    };
    let ticket = match ticket {
        Ok(ticket) => ticket,
        Err(error) => {
            return match join_link_refusal(&error) {
                Some(refusal) => refuse_join_link(send, recv, refusal).await,
                None => Err(error.into()),
            };
        }
    };
    reply_join_link(
        send,
        RoomScopedJoinLinkResult::InviteIssued(ticket.invite_operation),
    )
    .await?;
    let next_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
    let (request, invite_operation_id) = match next_frame.kind {
        RoomScopedFrameKind::JoinRequest(request, invite_operation_id) => {
            (request, invite_operation_id)
        }
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => {
            return Err(ScopedJoinError::ClosedByPeer {
                code: code.reader_code().code(),
                retry_after_ms,
            });
        }
        _ => {
            return Err(ScopedJoinError::Protocol(
                "expected a join request right after the invite was issued",
            ));
        }
    };
    finish_ticket_join_inner(
        app,
        send,
        recv,
        room_id,
        peer_account_id,
        device,
        request,
        invite_operation_id,
        now_ms,
    )
    .await?;
    Ok(LinkIssuerOutcome::Joined)
}

/// What `peer`, dialing this device for `room` while this device holds nothing of the Space
/// yet, may bring it with no proof first: `None` when it proves first. The issuer it just
/// joined through ([`super::registry::ScopedRoomRuntime::note_joining`]) brings any history
/// (`Some` of nothing required). For a Space the account's directory only lists -- a device
/// restored from the recovery words, or added to the account, whose sibling devices are gone
/// or offline (0.0.1 test #63) -- only a member the entry hints at does, and its history must
/// hold one of the listed memberships it names
/// ([`super::space_directory::bootstrap_memberships`]): no removed member feeds a stale one.
fn awaited_history(
    app: &Arc<HubApp>,
    room: RoomId,
    peer: AccountId,
) -> Result<Option<Vec<RoomOperationId>>, ScopedJoinError> {
    let issuer = app.scoped_room_runtime.joining_issuer(room) == Some(peer);
    let mut friend = false;
    let awaited = if issuer {
        Some(Vec::new())
    } else {
        // A Space this device only lists takes history from a member its directory entry
        // hints at, or from an accepted friend of this account (a Space the account created
        // names no hint; its friends came back with the backup). Either way the history must
        // carry the listed membership before anything is admitted.
        friend = app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .and_then(|identity| {
                crate::account_restore::friends::accepted_contacts(app, identity.account_id())
            })
            .is_some_and(|friends| friends.contains(&peer));
        let mut required = app
            .scoped_rooms()
            .space_directory()
            .ok()
            .map(|directory| {
                if friend {
                    super::space_directory::listed_memberships(directory.entries(), room)
                } else {
                    super::space_directory::bootstrap_memberships(directory.entries(), room, peer)
                }
            })
            .unwrap_or_default();
        // Rank 35: a Space a words-only restore learned takes history from a member its
        // sources hint at; that history must carry the incarnation they named.
        required.extend(
            crate::account_restore::spaces::candidates_for(app, room)
                .into_iter()
                .filter(|(_, hints)| hints.iter().any(|(account, _)| *account == peer))
                .map(|(incarnation, _)| incarnation),
        );
        Some(required).filter(|required| !required.is_empty())
    };
    let Some(required) = awaited else {
        tracing::debug!(
            ?room,
            ?peer,
            "scoped session: a peer proves first; neither the issuer, a friend nor hinted"
        );
        return Ok(None);
    };
    if governance::state(app, room)?
        .genesis_operation_id()
        .is_some()
    {
        return Ok(None);
    }
    tracing::info!(
        ?room,
        ?peer,
        issuer,
        friend,
        required = required.len(),
        "scoped session: taking a Space this device holds nothing of from a peer"
    );
    Ok(Some(required))
}

/// A returning member learns the admission, or defers this non-member without a protocol penalty.
#[allow(clippy::too_many_arguments)]
async fn recover_member_opening(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    room: RoomId,
    peer: AccountId,
    peer_endpoint: IrohEndpointId,
    opening: RoomScopedFrame,
    awaited: Option<&[RoomOperationId]>,
    blind: bool,
) -> Result<u32, ScopedJoinError> {
    use super::join_catch_up::Recovered;
    let recovered = super::join_catch_up::recover(
        app,
        (room, peer, peer_endpoint),
        send,
        recv,
        opening,
        awaited,
        blind,
    )
    .await;
    let retry_after_ms = match recovered {
        Recovered::Member | Recovered::Progress | Recovered::Transient | Recovered::Proven(_) => {
            JOIN_NOT_READY_RETRY_AFTER_MS
        }
        Recovered::Refused(_) => JOIN_WORK_BUSY_RETRY_AFTER_MS,
    };
    super::join_catch_up::note_ended(app, peer, recovered, retry_after_ms);
    if let Some(reason) = app
        .scoped_room_runtime
        .join_catch_ups
        .note_refusal(room, peer, recovered)
    {
        tracing::info!(
            ?room,
            ?peer,
            reason,
            retry_after_ms,
            "scoped session: answering a peer's session busy for now"
        );
    }
    write_close_retry(send, RoomScopedCloseCode::BUSY, retry_after_ms).await?;
    linger(recv).await;
    Ok(retry_after_ms)
}

/// The typed refusal a join-link request answers `error` with, `None` for a
/// fault of this device's own: the Space's policy or a link that admits
/// nobody now (`POLICY_CLOSED`), an issuer that may not invite or a full
/// Space (`NOT_PERMITTED`), a member asking (`ALREADY_MEMBER`), and a full
/// request book (`REQUEST_BOOK_FULL`).
fn join_link_refusal(error: &ScopedJoinRequestError) -> Option<RoomScopedJoinLinkRefusal> {
    match error {
        ScopedJoinRequestError::PolicyDoesNotAcceptRequests { .. }
        | ScopedJoinRequestError::Room(ScopedRoomError::Rejected(
            ScopedRejectReason::JoinLinkExpired
            | ScopedRejectReason::JoinLinkRevoked
            | ScopedRejectReason::JoinLinkUsedUp
            | ScopedRejectReason::JoinLinkCreatorLostRight
            | ScopedRejectReason::InvalidJoinLinkContext,
        )) => Some(RoomScopedJoinLinkRefusal::POLICY_CLOSED),
        ScopedJoinRequestError::Room(ScopedRoomError::Rejected(
            ScopedRejectReason::MirrorRoleUnsupported,
        )) => Some(RoomScopedJoinLinkRefusal::MIRROR_ROLE_UNSUPPORTED),
        // The policy is `OPEN`, so the request was admitted at once, but this
        // device's own account does not hold the invite permission needed to
        // author the invite -- `ScopedRoomUseCases::invite`'s own reducer
        // rejection -- or the Space is full.
        ScopedJoinRequestError::Room(ScopedRoomError::Rejected(
            ScopedRejectReason::InvitePermissionDenied | ScopedRejectReason::SpaceFull,
        )) => Some(RoomScopedJoinLinkRefusal::NOT_PERMITTED),
        ScopedJoinRequestError::AlreadyMember { .. } => {
            Some(RoomScopedJoinLinkRefusal::ALREADY_MEMBER)
        }
        // The pending-request book (or this room's own slice of it) is
        // already at its bound -- `Store::put_room_scoped_join_request`'s own
        // two quotas.
        ScopedJoinRequestError::Store(
            hub_store::RoomScopedJoinRequestError::RoomQuotaExceeded { .. }
            | hub_store::RoomScopedJoinRequestError::QuotaExceeded,
        ) => Some(RoomScopedJoinLinkRefusal::REQUEST_BOOK_FULL),
        // TH-36: a request no later than a denial this device holds for the
        // same account and link stays denied.
        ScopedJoinRequestError::Store(hub_store::RoomScopedJoinRequestError::Denied) => {
            Some(RoomScopedJoinLinkRefusal::POLICY_CLOSED)
        }
        _ => None,
    }
}

/// Answers a join-link request with the work it must pay first (6e E2) and
/// ends the session cleanly; the requester asks again with the work.
async fn ask_join_work(
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    ask: RoomJoinLinkWorkAsk,
) -> Result<LinkIssuerOutcome, ScopedJoinError> {
    reply_join_link(send, RoomScopedJoinLinkResult::WorkRequired(ask)).await?;
    end_join_link_session(send, recv).await?;
    Ok(LinkIssuerOutcome::Ended {
        retry_after_ms: None,
    })
}

/// Answers a join-link request `refusal` and ends the session cleanly.
async fn refuse_join_link(
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    refusal: RoomScopedJoinLinkRefusal,
) -> Result<LinkIssuerOutcome, ScopedJoinError> {
    reply_join_link(send, RoomScopedJoinLinkResult::Refused(refusal)).await?;
    end_join_link_session(send, recv).await?;
    Ok(LinkIssuerOutcome::Ended {
        retry_after_ms: None,
    })
}

async fn reply_join_link(
    send: &mut ScopedSendStream,
    result: RoomScopedJoinLinkResult,
) -> Result<(), ScopedJoinError> {
    write_frame(
        send,
        &RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::JoinLinkResponse { result },
        },
        SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    )
    .await
}

/// Ends a join-link session cleanly: a normal `DONE` close, never an error
/// close code -- `RequestStored`/`Refused` are themselves the answer, already
/// sent as the preceding `JoinLinkResponse`, so there is nothing left for
/// this session to do (ADR 0055 plan slice S25b2, owner decision 23) -- then
/// lingers while the requester reads it.
async fn end_join_link_session(
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
) -> Result<(), ScopedJoinError> {
    write_close(
        send,
        RoomScopedCloseCode::DONE,
        SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    )
    .await?;
    linger(recv).await;
    Ok(())
}

/// Waits, bounded by [`JOIN_LINK_LINGER`], while the requester reads what
/// this side wrote last and closes: the link closes once this session's
/// task ends, which would cut off frames still in flight.
async fn linger(recv: &mut ScopedRecvStream) {
    let _ = tokio::time::timeout(
        JOIN_LINK_LINGER,
        tokio::io::copy(recv, &mut tokio::io::sink()),
    )
    .await;
}

/// What [`establish_and_redeem_join_link`] leaves behind: joined and syncing
/// exactly like a redeemed invite ticket's own session (ADR 0055 plan slice
/// S15), or pending -- the session already ended cleanly, and the caller
/// learns the outcome only by reconnecting later (owner decision 23:
/// nothing is pushed to a non-member).
pub(super) enum ScopedJoinLinkRequesterOutcome {
    Joined(ScopedSyncHandle),
    Pending,
}

/// Runs the S25b2 join-link exchange as the link holder, over the exact
/// stream [`sync::establish_sync_stream`] establishes, then falls through to
/// the ordinary sync loop on a successful `InviteIssued` exactly like
/// [`run_invitee_join`] does -- see this module's own doc and
/// `session_runtime.rs`'s "Invite redemption"/`redeem_join_link` for why
/// this is called directly rather than through
/// [`establish_and_join_scoped_session`]'s own visibility dispatch: that
/// dispatch exists to resolve a *known* pairing, but a join link names no
/// account to key an attempt by until this exchange's own handshake already
/// authenticated one.
///
/// 6e E1: the request proves that this device holds the key of the join
/// link it asks through, signing this session's own transcript digest with
/// it, so the proof holds for this one session and its link device only.
pub(super) async fn establish_and_redeem_join_link(
    app: Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    session: EstablishedScopedSession,
    device: Arc<DeviceKeyBundle>,
    ask: ScopedLinkAsk,
    now_ms: u64,
) -> Result<ScopedJoinLinkRequesterOutcome, ScopedJoinError> {
    let room_id = session.room_id;
    let peer_account_id = session.peer_account_id;
    let peer_device = (session.peer_device_id, session.peer_device_generation);
    let possession = RoomJoinLinkPossession {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id,
        link_operation_id: ask.link_operation_id,
        transcript_digest: derive_room_scoped_session_transcript_digest(&session.transcript)?,
    };
    let proof = RoomJoinLinkProof {
        link_operation_id: ask.link_operation_id,
        signature: ask.link_key.prove(&possession)?,
    };

    let request = sign_link_request(
        &app,
        &device,
        room_id,
        ask.link_operation_id,
        ask.display_name.clone(),
        ask.note.clone(),
        now_ms,
    )?;

    let (mut send, mut recv) = sync::establish_sync_stream(&link, &session).await?;

    let pending_request = ask
        .pending_since_ms
        .map(|since| (ask.link_operation_id, since));
    let outcome = run_link_requester_join(&mut send, &mut recv, ask, proof, request).await?;
    let joined = match outcome {
        // #35: a request its owner cancelled while this ask was on its way
        // is not joined through.
        LinkRequesterOutcome::InviteIssued(_)
            if pending_request.is_some_and(|(link, since)| {
                !super::outgoing_join::waiting_for(&app, room_id, link, since)
            }) =>
        {
            tracing::info!(
                room = ?room_id,
                "scoped join: an approval of a cancelled join request is dropped"
            );
            return Ok(ScopedJoinLinkRequesterOutcome::Pending);
        }
        LinkRequesterOutcome::InviteIssued(operation) => {
            let ticket = verify_issued_invite(&app, &mut send, room_id, operation).await?;
            run_invitee_join(&app, &mut send, &mut recv, &ticket, &device, now_ms).await?
        }
        // Plan slice S37f: the link device holds this account for a member
        // and goes on syncing it (see the module doc's "Already a member").
        // 0.0.1 test #185: joining again ends a leave this device still
        // waits to sign.
        LinkRequesterOutcome::AlreadyMember => {
            app.scoped_rooms().cancel_pending_leave(room_id);
            false
        }
        LinkRequesterOutcome::Pending => return Ok(ScopedJoinLinkRequesterOutcome::Pending),
    };
    // Only a join that ran over this session marks it: the peer marks it alike.
    if joined {
        app.scoped_room_runtime
            .note_joining(room_id, peer_account_id, link.remote().endpoint_id());
        app.scoped_room_runtime.history_backfill().join_ran(
            &app,
            room_id,
            peer_account_id,
            peer_device.0,
            peer_device.1,
            tokio::time::Instant::now(),
        );
    }
    let handle = sync::spawn_from_established_stream(
        app,
        link,
        room_id,
        peer_account_id,
        peer_device,
        send,
        recv,
        device,
    );
    Ok(ScopedJoinLinkRequesterOutcome::Joined(if joined {
        handle.mark_joined()
    } else {
        handle
    }))
}

// Keep the signed invite inline while handing the protocol response to its admission path.
#[allow(clippy::large_enum_variant)]
enum LinkRequesterOutcome {
    InviteIssued(SignedRoomScopedOperation),
    /// Plan slice S37f: the link device answered `JoinAlreadyMember`.
    AlreadyMember,
    Pending,
}

/// What a link holder asks with (6e E1): the join link it holds -- its
/// record's id and its key -- its own name and note for whoever decides,
/// and the work its link device asked of an earlier try (6e E2), if any.
pub(super) struct ScopedLinkAsk {
    pub(super) link_operation_id: RoomOperationId,
    pub(super) link_key: RoomJoinLinkKey,
    pub(super) display_name: Option<RoomScopedJoinLinkDisplayName>,
    pub(super) note: Option<RoomScopedJoinLinkNote>,
    pub(super) work: Option<RoomJoinLinkWork>,
    /// #35: when this device first asked, when it asks again about that
    /// request (`super::outgoing_join`).
    pub(super) pending_since_ms: Option<u64>,
}

/// TH-36: this device's request to join `room_id` through the link
/// `link_operation_id`, signed by `device` and carrying the root-signed
/// authorization of `device` from its account's own governance, at `now_ms`.
/// The session command validates and bounds the name and note before any network work.
pub(super) fn sign_link_request(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    link_operation_id: RoomOperationId,
    display_name: Option<RoomScopedJoinLinkDisplayName>,
    note: Option<RoomScopedJoinLinkNote>,
    now_ms: u64,
) -> Result<SignedRoomJoinLinkRequest, ScopedJoinError> {
    let authority = app.scoped_rooms().local_account_authority(room_id)?;
    let statement = RoomJoinLinkRequestStatement {
        version: WireVersion::new(),
        room_id,
        requester_account_id: authority.account_id(),
        device_id: device.device_id(),
        device_generation: device.generation(),
        link_operation_id,
        requested_at_ms: now_ms,
        display_name,
        note,
        ext: Default::default(),
    };
    let authorization = own_device_authorization(authority.governance_envelopes(), device).ok_or(
        ScopedJoinError::Protocol("this device's authorization is not in its account's governance"),
    )?;
    // A paired device (schema 2) carries its own activation: without it, it is pending.
    let activation = if authorization.unsigned.id_body.action_schema_version == 2 {
        Some(
            own_device_activation(authority.governance_envelopes(), device, &authorization).ok_or(
                ScopedJoinError::Protocol(
                    "this device's activation is not in its account's governance",
                ),
            )?,
        )
    } else {
        None
    };
    Ok(sign_join_link_request(
        device,
        statement,
        authorization,
        activation,
    )?)
}

/// The device's own `DEVICE_ACTIVATED` of `authorization` among `governance`.
fn own_device_activation(
    governance: &[GovernanceEnvelope],
    device: &DeviceKeyBundle,
    authorization: &GovernanceEnvelope,
) -> Option<GovernanceEnvelope> {
    governance
        .iter()
        .find(|operation| {
            operation
                .unsigned
                .id_body
                .is_known_action(GovernanceActionKind::DEVICE_ACTIVATED)
                && decode_canonical_body::<DeviceActivatedPayload>(
                    operation.unsigned.id_body.action_payload.as_slice(),
                )
                .is_ok_and(|payload| {
                    payload.device_id == device.device_id()
                        && payload.device_generation == device.generation()
                        && payload.authorization_op_id == authorization.unsigned.governance_op_id
                })
        })
        .cloned()
}

/// The root-signed `AUTHORIZE` of `device` among `governance`: the one that
/// names its id, generation and signing key.
fn own_device_authorization(
    governance: &[GovernanceEnvelope],
    device: &DeviceKeyBundle,
) -> Option<GovernanceEnvelope> {
    governance
        .iter()
        .find(|operation| {
            operation.unsigned.id_body.action_kind == GovernanceActionKind::AUTHORIZE
                && decode_canonical_body::<DeviceAuthorizedPayload>(
                    operation.unsigned.id_body.action_payload.as_slice(),
                )
                .is_ok_and(|payload| {
                    payload.device_id == device.device_id()
                        && payload.device_generation == device.generation()
                        && payload.signing_public_key == device.signing_key().public_key()
                })
        })
        .cloned()
}

/// The link-holder (requester) side: sends `JoinLinkRequest` carrying
/// `proof`, the ask's work and `request` -- the request this device signed
/// ([`sign_link_request`]), whose name and note the frame repeats -- and
/// reads the answer. A `WorkRequired` answer ends in
/// [`ScopedJoinError::WorkRequired`], for the caller to solve and ask again.
async fn run_link_requester_join(
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    ask: ScopedLinkAsk,
    proof: RoomJoinLinkProof,
    request: SignedRoomJoinLinkRequest,
) -> Result<LinkRequesterOutcome, ScopedJoinError> {
    write_frame(
        send,
        &RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::JoinLinkRequest {
                display_name: request.statement.display_name.clone(),
                ext: JoinLinkRequestExt {
                    note: request.statement.note.clone(),
                    proof: Some(proof),
                    work: ask.work,
                    request: Some(Box::new(request)),
                    pending_since_ms: ask.pending_since_ms,
                    ..JoinLinkRequestExt::default()
                },
            },
        },
        SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    )
    .await?;

    // Plan slice S37f: as for an invite ticket, a link device that holds
    // this account for a member answers `JoinAlreadyMember`, and what its
    // sync loop sent ahead of that answer is dropped.
    let mut skipped = 0;
    loop {
        let response_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
        return match response_frame.kind {
            RoomScopedFrameKind::JoinLinkResponse {
                result: RoomScopedJoinLinkResult::InviteIssued(operation),
            } => Ok(LinkRequesterOutcome::InviteIssued(operation)),
            RoomScopedFrameKind::JoinLinkResponse {
                result: RoomScopedJoinLinkResult::RequestStored,
            } => Ok(LinkRequesterOutcome::Pending),
            RoomScopedFrameKind::JoinLinkResponse {
                result: RoomScopedJoinLinkResult::Refused(code),
            } => Err(ScopedJoinError::LinkRefused(code)),
            RoomScopedFrameKind::JoinLinkResponse {
                result: RoomScopedJoinLinkResult::WorkRequired(ask),
            } => Err(ScopedJoinError::WorkRequired(ask)),
            RoomScopedFrameKind::JoinAlreadyMember => Ok(LinkRequesterOutcome::AlreadyMember),
            RoomScopedFrameKind::Close {
                code,
                retry_after_ms,
            } => Err(ScopedJoinError::ClosedByPeer {
                code: code.reader_code().code(),
                retry_after_ms,
            }),
            _ if skipped < SCOPED_JOIN_MAX_SKIPPED_FRAMES => {
                skipped += 1;
                continue;
            }
            _ => Err(abort(
                send,
                ScopedJoinError::Protocol("expected a join-link response or a close frame"),
            )
            .await),
        };
    }
}

/// Never trusts `operation` merely because the link device handed it over
/// inside this authenticated session (ADR 0055 plan slice S25b2): it must
/// independently decode as an admitted-shape `TARGET_INVITE_CREATED` in this
/// exact room, naming this device's own local account. A failure here
/// closes `UNAUTHORIZED`: the link device either lied or made a mistake, and
/// either way this session must not proceed as though it had been handed a
/// real invite.
///
/// The invite may be another member's (6e E1, R-SPACE-3): any device
/// holding `invite` approves a request, and the requester asks the link's
/// device again, which hands back the invite it holds for it. A first-time
/// joiner cannot resolve any issuer's authority to check its signature;
/// what it accepts counts only once the link device -- the session's
/// authenticated peer -- admits the acceptance with effect against its own
/// state (see [`finish_ticket_join`]), so trusting an invite of another
/// member gives that device nothing it could not do itself.
async fn verify_issued_invite(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    room_id: RoomId,
    operation: SignedRoomScopedOperation,
) -> Result<ScopedInviteTicket, ScopedJoinError> {
    let local_account_id = app.scoped_rooms().local_account_id()?;
    let valid = operation.unsigned.id_body.scope == authoring::space_scope(room_id)
        && matches!(
            decode_room_scoped_control_action(&operation),
            Ok(DecodedRoomScopedControlAction::TargetInviteCreated(action))
                if action.target_account_id == local_account_id
        );
    if !valid {
        return Err(abort(send, ScopedJoinError::Unauthorized).await);
    }
    Ok(ScopedInviteTicket {
        room_id,
        invite_operation: operation,
        issuer_endpoint_hint: None,
    })
}

async fn read_frame(
    recv: &mut ScopedRecvStream,
    deadline: std::time::Duration,
) -> Result<RoomScopedFrame, ScopedJoinError> {
    let frame = hub_net::read_frame_generic(recv, &[MessageType::RoomScoped], deadline).await?;
    Ok(decode_canonical_body(frame.body())?)
}

async fn write_frame(
    send: &mut ScopedSendStream,
    frame: &RoomScopedFrame,
    deadline: std::time::Duration,
) -> Result<(), ScopedJoinError> {
    let body = encode_canonical_body(frame)?;
    hub_net::write_frame_generic(send, MessageType::RoomScoped, &body, deadline).await?;
    Ok(())
}

/// Closes with `code`, asking the peer to wait `retry_after_ms` first.
async fn write_close_retry(
    send: &mut ScopedSendStream,
    code: RoomScopedCloseCode,
    retry_after_ms: u32,
) -> Result<(), ScopedJoinError> {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Close {
            code,
            retry_after_ms: Some(retry_after_ms),
        },
    };
    write_frame(send, &frame, SCOPED_JOIN_FRAME_WRITE_TIMEOUT).await
}

async fn write_close(
    send: &mut ScopedSendStream,
    code: RoomScopedCloseCode,
    deadline: std::time::Duration,
) -> Result<(), ScopedJoinError> {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Close {
            code,
            retry_after_ms: None,
        },
    };
    write_frame(send, &frame, deadline).await
}

/// Local readiness and storage I/O failures, never an authorization verdict or corrupt data.
pub(super) fn transient_join_error(error: &ScopedJoinError) -> bool {
    use hub_store::{
        GovernanceStoreError, ManifestStoreError, PeerGovernanceStoreError,
        RoomScopedAdmissionError, RoomScopedDurableStoreError, RoomScopedJoinRequestError,
        RoomScopedKeyBundleError, StoreFailureKind,
    };
    let room = match error {
        ScopedJoinError::WorkUnavailable => return true,
        ScopedJoinError::App(room)
        | ScopedJoinError::JoinRequest(ScopedJoinRequestError::Room(room))
        | ScopedJoinError::Sync(sync::ScopedSyncError::App(room)) => room,
        ScopedJoinError::JoinRequest(ScopedJoinRequestError::Store(
            RoomScopedJoinRequestError::Store(store),
        )) => {
            return store.failure_kind() == StoreFailureKind::Io;
        }
        _ => return false,
    };
    let store = match room {
        ScopedRoomError::ActionAdmissionUnavailable
        | ScopedRoomError::StoreReopened
        | ScopedRoomError::PeerGovernance(
            PeerGovernanceStoreError::FrontierChanged | PeerGovernanceStoreError::RefreshInProgress,
        ) => {
            return true;
        }
        ScopedRoomError::Store(store)
        | ScopedRoomError::Governance(GovernanceStoreError::Store(store))
        | ScopedRoomError::PeerGovernance(PeerGovernanceStoreError::Store(store))
        | ScopedRoomError::Manifest(ManifestStoreError::Store(store))
        | ScopedRoomError::KeyBundle(RoomScopedKeyBundleError::Store(store))
        | ScopedRoomError::Durable(RoomScopedDurableStoreError::Store(store))
        | ScopedRoomError::Admission(RoomScopedAdmissionError::Store(store))
        | ScopedRoomError::Admission(RoomScopedAdmissionError::Governance(
            GovernanceStoreError::Store(store),
        ))
        | ScopedRoomError::Admission(RoomScopedAdmissionError::Durable(
            RoomScopedDurableStoreError::Store(store),
        )) => store,
        _ => return false,
    };
    store.failure_kind() == StoreFailureKind::Io
}

/// Only a successfully written refusal needs time to reach the requester.
async fn refuse_join_error(
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    error: &ScopedJoinError,
) {
    if write_error_close(send, error).await {
        linger(recv).await;
    }
}

async fn write_error_close(send: &mut ScopedSendStream, error: &ScopedJoinError) -> bool {
    match close_code_for(error) {
        Some(RoomScopedCloseCode::BUSY) => write_close_retry(
            send,
            RoomScopedCloseCode::BUSY,
            JOIN_NOT_READY_RETRY_AFTER_MS,
        )
        .await
        .is_ok(),
        Some(code) => write_close(send, code, SCOPED_JOIN_FRAME_WRITE_TIMEOUT)
            .await
            .is_ok(),
        None => false,
    }
}

fn close_code_for(error: &ScopedJoinError) -> Option<RoomScopedCloseCode> {
    if transient_join_error(error) {
        return Some(RoomScopedCloseCode::BUSY);
    }
    match error {
        ScopedJoinError::App(ScopedRoomError::Rejected(ScopedRejectReason::SpaceFull)) => {
            Some(RoomScopedCloseCode::UNAUTHORIZED)
        }
        ScopedJoinError::Unauthorized => Some(RoomScopedCloseCode::UNAUTHORIZED),
        ScopedJoinError::Protocol(_) => Some(RoomScopedCloseCode::PROTOCOL),
        _ => None,
    }
}

/// Sends the close frame `error` maps to (if any), then returns `error`
/// unchanged so every call site can `return Err(abort(send, error).await);`.
/// A failure to write the close frame itself is not this function's problem
/// to report: the original `error` is what the caller asked about. Mirrors
/// `session.rs`'s own `abort` helper.
async fn abort(send: &mut ScopedSendStream, error: ScopedJoinError) -> ScopedJoinError {
    write_error_close(send, &error).await;
    error
}

#[cfg(test)]
mod refusal_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    fn streams() -> (
        ScopedSendStream,
        ScopedRecvStream,
        ScopedSendStream,
        ScopedRecvStream,
    ) {
        let (local, remote) = tokio::io::duplex(4096);
        let (recv, send) = tokio::io::split(local);
        let (remote_recv, remote_send) = tokio::io::split(remote);
        (
            Box::pin(send),
            Box::pin(recv),
            Box::pin(remote_send),
            Box::pin(remote_recv),
        )
    }

    #[test]
    fn ended_join_returns_the_written_retry_hint() {
        for (retry_after_ms, expected) in [
            (Some(500), RoomScopedCloseCode::BUSY),
            (Some(5_000), RoomScopedCloseCode::BUSY),
            (None, RoomScopedCloseCode::DONE),
        ] {
            let error = ScopedJoinLinkAnswer::Ended { retry_after_ms }
                .into_handle()
                .unwrap_err();
            assert!(
                matches!(error, ScopedJoinError::ClosedByPeer { code, retry_after_ms: actual } if code == expected.code() && actual == retry_after_ms)
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn transient_join_errors_write_busy_and_drain_before_closing() {
        for error in [
            ScopedJoinError::App(ScopedRoomError::ActionAdmissionUnavailable),
            ScopedJoinRequestError::Room(ScopedRoomError::ActionAdmissionUnavailable).into(),
            ScopedJoinError::WorkUnavailable,
            ScopedRoomError::StoreReopened.into(),
            ScopedJoinRequestError::Store(hub_store::RoomScopedJoinRequestError::Store(
                hub_store::StoreError::Storage(redb::StorageError::Io(std::io::Error::from(
                    std::io::ErrorKind::Interrupted,
                ))),
            ))
            .into(),
            ScopedRoomError::Store(hub_store::StoreError::Storage(
                redb::StorageError::PreviousIo,
            ))
            .into(),
        ] {
            let (mut send, mut recv, mut peer_send, mut peer_recv) = streams();
            tokio::join!(refuse_join_error(&mut send, &mut recv, &error), async {
                let frame = read_frame(&mut peer_recv, SCOPED_JOIN_FRAME_READ_TIMEOUT)
                    .await
                    .unwrap();
                assert!(
                    matches!(
                        frame.kind,
                        RoomScopedFrameKind::Close {
                            code: RoomScopedCloseCode::BUSY,
                            retry_after_ms: Some(500)
                        }
                    ),
                    "{error:?}"
                );
                peer_send.shutdown().await.unwrap();
            });
        }
    }

    #[tokio::test(start_paused = true)]
    async fn governance_changes_in_every_join_wrapper_write_retryable_busy() {
        for make in [
            || hub_store::PeerGovernanceStoreError::FrontierChanged,
            || hub_store::PeerGovernanceStoreError::RefreshInProgress,
        ] {
            for wrapper in 0..3 {
                let room = ScopedRoomError::PeerGovernance(make());
                let error = match wrapper {
                    0 => ScopedJoinError::App(room),
                    1 => ScopedJoinRequestError::Room(room).into(),
                    _ => sync::ScopedSyncError::App(room).into(),
                };
                let (mut send, mut recv, mut peer_send, mut peer_recv) = streams();
                tokio::join!(refuse_join_error(&mut send, &mut recv, &error), async {
                    let frame = read_frame(&mut peer_recv, SCOPED_JOIN_FRAME_READ_TIMEOUT)
                        .await
                        .unwrap();
                    assert!(matches!(
                        frame.kind,
                        RoomScopedFrameKind::Close {
                            code: RoomScopedCloseCode::BUSY,
                            retry_after_ms: Some(500)
                        }
                    ));
                    let retry: super::super::ScopedJoinLinkRedemptionError =
                        ScopedJoinError::ClosedByPeer {
                            code: RoomScopedCloseCode::BUSY.code(),
                            retry_after_ms: Some(500),
                        }
                        .into();
                    assert!(retry.is_transient());
                    peer_send.shutdown().await.unwrap();
                });
            }
        }
        assert!(!transient_join_error(
            &ScopedRoomError::PeerGovernance(hub_store::PeerGovernanceStoreError::InvalidEvidence)
                .into()
        ));
        assert!(!transient_join_error(
            &ScopedRoomError::PeerGovernance(hub_store::PeerGovernanceStoreError::Corrupt).into()
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn removal_notice_errors_write_one_close_and_end_without_a_second_join_refusal() {
        for (error, expected, retry) in [
            (
                ScopedJoinError::Protocol("notice failed"),
                RoomScopedCloseCode::PROTOCOL,
                None,
            ),
            (
                ScopedRoomError::ActionAdmissionUnavailable.into(),
                RoomScopedCloseCode::BUSY,
                Some(500),
            ),
        ] {
            let (mut send, mut recv, mut peer_send, mut peer_recv) = streams();
            let (outcome, ()) = tokio::join!(
                async move {
                    let result = finish_removal_notice(&mut send, &mut recv, Err(error)).await;
                    assert!(result.is_err());
                    link_removal_outcome(result)
                },
                async {
                    let frame = read_frame(&mut peer_recv, SCOPED_JOIN_FRAME_READ_TIMEOUT)
                        .await
                        .unwrap();
                    assert!(
                        matches!(frame.kind, RoomScopedFrameKind::Close { code, retry_after_ms } if code == expected && retry_after_ms == retry)
                    );
                    peer_send.shutdown().await.unwrap();
                    let second = read_frame(&mut peer_recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await;
                    assert!(
                        matches!(second, Err(ScopedJoinError::Frame(GenericFrameIoError::Io(ref error))) if error.kind() == std::io::ErrorKind::UnexpectedEof),
                        "one close followed by EOF, got {second:?}"
                    );
                }
            );
            assert!(
                matches!(outcome, LinkIssuerOutcome::Ended { retry_after_ms } if retry_after_ms == retry)
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn frameless_and_failed_refusals_do_not_linger() {
        for error in [
            ScopedJoinError::Protocol("bad frame"),
            ScopedRoomError::Store(hub_store::StoreError::Corrupt("bad row")).into(),
            ScopedJoinError::ClosedByPeer {
                code: RoomScopedCloseCode::DONE.code(),
                retry_after_ms: None,
            },
        ] {
            let (_, mut recv, _peer_send, _peer_recv) = streams();
            let (closed, remote) = tokio::io::duplex(4096);
            drop(remote);
            let mut send: ScopedSendStream = Box::pin(closed);
            let start = tokio::time::Instant::now();
            refuse_join_error(&mut send, &mut recv, &error).await;
            assert_eq!(start.elapsed(), std::time::Duration::ZERO);
        }
        assert!(!transient_join_error(&ScopedJoinError::Unauthorized));
        assert!(!transient_join_error(&ScopedJoinError::Protocol(
            "bad frame"
        )));
        assert!(!transient_join_error(
            &ScopedRoomError::AccountBanned {
                room_id: RoomId::from_bytes([1; 32]),
                account_id: AccountId::from_bytes([2; 32]),
            }
            .into()
        ));
    }
}
