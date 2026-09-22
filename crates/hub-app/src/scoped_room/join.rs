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
//! means this side must act as the *invitee*. A session where either side
//! is already a member skips this module entirely and goes straight to
//! the ordinary sync loop -- exactly [`super::sync::spawn_scoped_sync`]'s
//! existing behaviour, unchanged.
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
//!    other inbound operation. On success, grants the new member access to
//!    every channel of the Space ([`super::ScopedRoomUseCases::grant_channel_access`]
//!    -- this slice has no private/restricted channels yet, so that is
//!    every channel [`super::projection::known_channel_ids`] names),
//!    including (K2b, `include_history: true`) sealing that channel's
//!    retained epoch key(s) to the new member's own devices.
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
//! ## Channel epoch key grants reach the new member too (owner decision 20)
//!
//! Step 4's epoch key grant is committed to the issuer's own store exactly
//! like the channel's `CHANNEL_KEY_EPOCH` announcement and every other
//! operation that step admits -- there is nothing join-exchange-specific
//! left to do about it here. Once both sides fall through to the ordinary
//! sync loop ([`super::sync::spawn_from_established_stream`]), the new
//! member already reads as a current Space/channel member from the
//! issuer's own local state, so [`super::sync::visible_scopes_for_peer`]
//! names its channel scope and [`super::sync::serve_want_ops`] (or, for a
//! message sent after the join finishes, [`super::sync::send_live_admission`])
//! attaches the new member's own devices' current channel epoch key grant to
//! the very first `OpsPush` that serves the channel's operations
//! ([`super::sync::epoch_key_grants_for_peer`] -- see that module's own
//! "Channel epoch key grants"). Nothing about that path is specific to a
//! freshly joined member: it is the exact mechanism any already-member
//! peer's own catch-up or live push already goes through.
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
//! ## Issuer-side auto-grant rule
//!
//! "Every channel that is not restricted" is, for this slice, simply
//! "every channel": M05's private-channel/RBAC work has not landed, so
//! [`super::projection::known_channel_ids`] already names exactly the
//! channels a newly admitted member should see, with no filtering to add
//! yet. A later slice that adds private channels must narrow this loop,
//! not widen it.
//!
//! ## Failure handling (decided, this slice)
//!
//! An issuer that locally detects the peer is not authorized to join --
//! an unknown, cancelled, already-accepted or expired invite reference; a
//! join request or acceptance whose claimed identity does not match this
//! session's own authenticated peer; or an acceptance `admit_batch` itself
//! does not admit -- closes the session with `UNAUTHORIZED`
//! ([`ScopedJoinError::Unauthorized`]) and never proceeds to the ordinary
//! sync loop. The invitee observes this as
//! [`ScopedJoinError::ClosedByPeer`] carrying that same code. Neither side
//! admits anything in this case: the issuer never calls `admit_batch` at
//! all when step 2's cheap pre-check already fails, and even when it does
//! (an acceptance that fails admission for some other reason), nothing is
//! committed because nothing was admitted.
//!
//! An invitee that sends any frame other than `JoinRequest` first, or any
//! frame other than `JoinAccepted` right after, is a structural
//! [`ScopedJoinError::Protocol`] violation (closed `PROTOCOL`): before
//! becoming a member, an invitee's only legitimate traffic on this stream
//! is its own two join frames, in that exact order.

use std::sync::Arc;

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId, RoomOperationId},
    message::MessageType,
    room_scoped_session::{
        RoomScopedCloseCode, RoomScopedFrame, RoomScopedFrameKind, RoomScopedSessionRole,
    },
    room_target_join::SignedRoomTargetJoinRequest,
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{GenericFrameIoError, ScopedLink, ScopedRecvStream, ScopedSendStream};

use crate::HubApp;

use super::{
    EstablishedScopedSession, ScopedInviteTicket, ScopedRoomError, ScopedSessionVisibility,
    ScopedSyncHandle, authoring, sync,
};

/// Bound on reading each join-phase frame. Matches the handshake's own
/// [`super::SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT`]: the join exchange is
/// handshake-adjacent (small, fixed-shape frames, no bulk transfer) and
/// deserves the same generous-but-bounded treatment.
pub const SCOPED_JOIN_FRAME_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Bound on writing each join-phase frame.
pub const SCOPED_JOIN_FRAME_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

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
}

/// Runs the S11b2 join exchange (if `session`'s visibility calls for one)
/// over the exact stream [`sync::establish_sync_stream`] establishes, then
/// falls through to the ordinary S11b1 sync loop on the same stream --
/// see the module doc. `invite_ticket` is required exactly when this side
/// is a self-classified invitee (`local_role == INITIATOR` and
/// `visibility == Invitee`) and ignored otherwise.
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
    let room_id = session.room_id;
    let peer_account_id = session.peer_account_id;
    let local_role = session.local_role;
    let visibility = session.visibility;

    let (mut send, mut recv, permit) = sync::establish_sync_stream(&app, &link, &session).await?;

    let is_invitee = visibility == ScopedSessionVisibility::Invitee;
    if local_role == RoomScopedSessionRole::RESPONDER && is_invitee {
        run_issuer_join(
            &app,
            &mut send,
            &mut recv,
            room_id,
            peer_account_id,
            &device,
            now_ms,
        )
        .await?;
    } else if local_role == RoomScopedSessionRole::INITIATOR && is_invitee {
        let ticket = invite_ticket.ok_or(ScopedJoinError::Protocol(
            "an invitee-visibility session requires an invite ticket to join",
        ))?;
        run_invitee_join(&app, &mut send, &mut recv, ticket, &device, now_ms).await?;
    }
    // Otherwise either side is already a member: no join exchange to run,
    // exactly `spawn_scoped_sync`'s own existing behaviour.

    Ok(sync::spawn_from_established_stream(
        app,
        link,
        room_id,
        peer_account_id,
        send,
        recv,
        permit,
        device,
    ))
}

/// The issuer side of the join exchange: reads and validates the two join
/// frames, admits the acceptance, grants and regrants channel access, and
/// echoes the acceptance back. `pub(super)` so `join_tests` can drive it
/// directly against a hand-fed peer, without a real invitee-side driver,
/// for the "wrong frame first" protocol-violation case.
async fn run_issuer_join(
    app: &Arc<HubApp>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    room_id: RoomId,
    peer_account_id: AccountId,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<(), ScopedJoinError> {
    let request_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
    let (request, invite_operation_id) = match request_frame.kind {
        RoomScopedFrameKind::JoinRequest(request, invite_operation_id) => {
            (request, invite_operation_id)
        }
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => {
            return Err(ScopedJoinError::ClosedByPeer {
                code: code.code(),
                retry_after_ms,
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

    if let Err(error) = validate_join_request(
        app,
        room_id,
        peer_account_id,
        &request,
        invite_operation_id,
        now_ms,
    ) {
        return Err(abort(send, error).await);
    }

    let accepted_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
    let operation = match accepted_frame.kind {
        RoomScopedFrameKind::JoinAccepted(operation) => operation,
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => {
            return Err(ScopedJoinError::ClosedByPeer {
                code: code.code(),
                retry_after_ms,
            });
        }
        _ => {
            return Err(abort(
                send,
                ScopedJoinError::Protocol(
                    "expected the join acceptance right after the join request",
                ),
            )
            .await);
        }
    };
    let operation_id = operation.unsigned.operation_id;
    // Never trust the wire ticket/request: the acceptance must genuinely
    // be authored by the account this exact session authenticated as its
    // peer during the S11a handshake, not merely claim to be.
    if operation.unsigned.id_body.author_account_id != peer_account_id {
        return Err(abort(send, ScopedJoinError::Unauthorized).await);
    }

    let use_cases = app.scoped_rooms();
    // ADR 0055 plan slice S26: this session's own authenticated peer is
    // exactly who this acceptance arrived from, so it goes through the
    // peer-attributed entry point -- see `registry::ScopedLiveAdmission::origin`.
    let report = use_cases.admit_batch_from_peer(
        room_id,
        vec![operation.clone()],
        Vec::new(),
        Vec::new(),
        peer_account_id,
    )?;
    if !report.admitted.contains(&operation_id) {
        return Err(abort(send, ScopedJoinError::Unauthorized).await);
    }

    for channel_id in super::projection::known_channel_ids(app.store(), room_id)? {
        // ADR 0055 owner decision 20: `grant_channel_access` itself now
        // seals the channel's retained epoch keys to the new member
        // (`include_history: true`), replacing the separate
        // `regrant_channel_history` call this join exchange used to make
        // right after it.
        use_cases.grant_channel_access(
            device,
            room_id,
            channel_id,
            peer_account_id,
            operation_id,
            true,
            now_ms,
        )?;
    }

    // This is the join exchange's very last frame: `run_issuer_join` does
    // not return until this write completes, and the caller
    // (`establish_and_join_scoped_session`) does not hand the stream to the
    // ordinary sync loop until this function has already returned -- see
    // the module doc's note right after step 5.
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
/// this session's own cryptographically authenticated peer.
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
    let space_scope = authoring::space_scope(room_id);
    let state = authoring::fetch_state(app.store(), room_id, &[space_scope])?;
    let Some(invite) = state.invite(invite_operation_id) else {
        return Err(ScopedJoinError::Unauthorized);
    };
    if invite.target_account_id != peer_account_id
        || invite.cancelled
        || invite.accepted_by.is_some()
        || now_ms >= invite.expires_at_ms
    {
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
) -> Result<(), ScopedJoinError> {
    let use_cases = app.scoped_rooms();
    let request = use_cases.request_join(device, ticket, now_ms)?;
    write_frame(
        send,
        &RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::JoinRequest(
                request,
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
            kind: RoomScopedFrameKind::JoinAccepted(operation),
        },
        SCOPED_JOIN_FRAME_WRITE_TIMEOUT,
    )
    .await?;

    // This fully drains the issuer's echo (the join exchange's own last
    // frame) before `run_invitee_join` returns; the caller only hands the
    // stream to the ordinary sync loop's own frame reader afterward, so
    // that loop never has this frame left to see -- see the module doc's
    // note right after step 5.
    let response_frame = read_frame(recv, SCOPED_JOIN_FRAME_READ_TIMEOUT).await?;
    match response_frame.kind {
        RoomScopedFrameKind::JoinAccepted(echoed) => {
            if echoed.unsigned.operation_id == operation_id {
                Ok(())
            } else {
                Err(abort(
                    send,
                    ScopedJoinError::Protocol("issuer echoed a different join acceptance"),
                )
                .await)
            }
        }
        RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        } => Err(ScopedJoinError::ClosedByPeer {
            code: code.code(),
            retry_after_ms,
        }),
        _ => Err(abort(
            send,
            ScopedJoinError::Protocol("expected the issuer's join acceptance or a close frame"),
        )
        .await),
    }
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

fn close_code_for(error: &ScopedJoinError) -> Option<RoomScopedCloseCode> {
    match error {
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
    if let Some(code) = close_code_for(&error) {
        let _ = write_close(send, code, SCOPED_JOIN_FRAME_WRITE_TIMEOUT).await;
    }
    error
}
