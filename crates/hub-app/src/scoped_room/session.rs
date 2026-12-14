//! ADR 0055 plan slice S11a: the scoped session handshake and account
//! authority exchange over a [`hub_net::ScopedLink`] (S9's transport seam).
//! No sync loop (heads/ops exchange is S11b) and no production ALPN
//! registration (S11c) live here; this module only establishes one
//! authenticated, authority-checked session and hands back a small
//! [`EstablishedScopedSession`] describing it.
//!
//! ## Handshake transcript
//!
//! `RoomScopedHello` (initiator) -> `RoomScopedHello` (responder) ->
//! `RoomScopedTranscript` -> `SignedRoomScopedProof` (initiator) ->
//! `SignedRoomScopedProof` (responder) -> `AuthorityPage`* (initiator) ->
//! `AuthorityPage`* (responder) -> `RoomScopedReady` (responder only). Every
//! read/write in that sequence happens on the one bidirectional stream
//! [`ScopedLink::open_bi`]/[`ScopedLink::accept_bi`] returns; nothing here
//! opens a second stream.
//!
//! The exchange is half-duplex, in exactly that order: every message has
//! one writer, and each role runs the sequence as written, so the other
//! role is reading a message while it is written. The initiator writes
//! first in every phase; the responder answers only once it has read the
//! initiator's whole message -- its whole authority closure included, which
//! it also checks before writing its own (so an unauthorized device never
//! receives it). Hence at any moment the first message not yet fully
//! delivered has its writer writing it and its reader reading it: every
//! earlier message is delivered, so both ends are past it. A writer that
//! outruns its flow-control window waits only for a reader that is reading,
//! and the handshake progresses under any window, however small, whatever
//! either closure's size. (Audit NET-01: both roles used to write their
//! whole closure before reading the other's, which stalled both writers
//! once each closure outgrew its window, until the page deadline failed the
//! attempt; the retry repeated it.) A refusal's `Close` frame goes the one
//! direction no message is using at that point, so it never queues behind
//! one.
//!
//! The exporter label is [`hub_crypto::ROOM_SCOPED_SESSION_EXPORTER_LABEL`]
//! and the exporter context is
//! [`hub_crypto::room_scoped_session_exporter_context`] applied to the full
//! two-Hello transcript (`ScopedLink::export_secret(label, context)`), so a
//! proof is bound to this exact transcript on this exact link -- replaying
//! it on a different link or against a different peer's Hello fails to
//! verify. A device's proof cannot be checked as *authorized* until the
//! authority exchange resolves its account's current manifest; this module
//! therefore verifies the raw signature immediately after the Proof frame
//! (self-consistent against the signing key the peer's own Hello claims),
//! then, once authority pages resolve an `AcceptedRoomAccountAuthority`,
//! separately cross-checks that claimed key against the active-device entry
//! for that exact device id/generation in the current manifest of the
//! *union* of the governance this device already holds for the peer's
//! account and the closure the peer presented (ADR 0055 plan slice S37b,
//! owner decision 64, [`verify_peer_device`]): a revoked device presenting a
//! closure from before its revocation is refused by every peer that knows
//! the revocation. Only after both checks pass is the peer's identity
//! trusted.
//!
//! ## Authority exchange carrier and bounds
//!
//! `RoomScopedFrameKind::AuthorityPage` (added in `hub-core`'s
//! `room_scoped_session` for this slice) carries one page of the sender's
//! own complete root-governance closure, bound to a `ManifestAuthorityCommitment`
//! (whose own `account_id` names the exchanged account). Both ends hold the
//! exchange to the scoped authority contract `hub_core::room_scoped_authority`
//! defines (audit NET-02), the one the S27a relay shares: every closure the
//! accepted-authority format admits -- up to 100,000 envelopes and 64 MiB --
//! crosses, and nothing larger. The writer packs its closure with
//! [`authority_pages`] (512 envelopes or 262,000 bytes a page, whichever
//! comes first; a real account's closure is one page, `last = true`). The
//! reader assembles pages with a [`RoomScopedAuthorityAssembly`], which
//! refuses at the first page out of order, under another commitment, over a
//! page bound, past what the first page's commitment declares, or past the
//! page count that declaration allows -- so a misbehaving peer can force
//! neither an unbounded read loop nor more memory than the closure it
//! declared, itself within the format. The completed closure then faces the
//! same full validation (`ManifestAuthorityCommitment::validate_envelopes`,
//! complete-governance replay, current-manifest derivation)
//! [`ScopedRoomUseCases::local_account_authority`] already runs for the local
//! account, building `hub_room::AcceptedRoomAccountAuthority`.
//!
//! Before the reader keeps anything of a closure, the closure's declared
//! bytes take their room in the app's one authority reception budget
//! (`super::authority_budget`, shared with the S27a relay: 96 MiB in all, a
//! 16 MiB lane large closures never take from small ones, at most one
//! maximal closure per transport peer), held until the handshake ends. A
//! reader that finds no room within `AUTHORITY_BUDGET_WAIT` refuses
//! [`ScopedSessionError::AuthorityBusy`]: a responder then closes `BUSY` with
//! its `retry_after_ms` and drains the initiator's remaining pages unread so
//! the initiator reads it, and the session runtime's dialer backs off by it
//! ([`ScopedSessionError::busy_retry_after`]).
//!
//! ## Visibility (G12)
//!
//! [`classify_visibility`] reads the room's governance
//! (`super::governance::state`) from local state only -- never the peer's
//! own claims. The acceptor admits a peer's session as
//! [`ScopedSessionVisibility::Member`] when `GovernanceState::is_member`
//! says so -- never, since
//! ADR 0055 plan slice S31b, for an account a kick, ban or leave removed,
//! which gets no Space data, content or keys. A banned account is closed
//! `UNAUTHORIZED` outright, whatever invite it holds or policy the Space
//! has. Any other non-member is classified
//! [`ScopedSessionVisibility::Invitee`] only when the room's genesis is
//! locally known *and* [`active_invite_operation`] finds an effective
//! `TARGET_INVITE_CREATED` addressed to the peer's account that no
//! effective `TARGET_INVITE_ACCEPTED`/`TARGET_INVITE_CANCELLED` has resolved,
//! that has not expired, and that predates no denial of the account its read
//! had not seen (`GovernanceState::open_invites_to`). `RoomScopedHello`
//! carries no invite-ticket reference of its own (G3/G15's signed join
//! request travels only in the post-handshake `JoinRequest` frame, a later
//! slice's session driver), so this slice cannot have the peer *present* its
//! ticket at handshake time; instead the acceptor looks the invite up
//! itself, by target account (ADR 0055 plan slice S46m). ADR 0055 plan slice S25b2, owner
//! decision 23: a non-member, non-invitee peer is instead classified
//! [`ScopedSessionVisibility::Requester`] when the genesis is known and the
//! Space's own join policy is `APPROVAL` or `OPEN`. ADR 0055 plan slice S37f:
//! an account that joined once and is no member any more, which neither
//! applies to, is [`ScopedSessionVisibility::Removed`] and learns of its
//! removal once authenticated; plan slice S37d: a device of the local
//! account itself is a `Member` of a Space this device holds no state of.
//! Review G3-04: an account that never joined a known `INVITE_ONLY` Space is
//! [`ScopedSessionVisibility::CatchUp`], which may only run the bounded
//! governance catch-up, in case it is a member this device has not learned
//! of yet; so is any account dialing for a Space this device does not know,
//! so that the handshake shows nobody which Spaces this device is in. Owner
//! decision (2026-10-25): any other account dialing for a Space the account's
//! directory hides here (`super::space_directory::space_hidden`) is
//! [`ScopedSessionVisibility::Hidden`], decided before anything else and
//! answered as that unknown Space is, whatever it is to the Space.
//! The initiator applies the same classification to its own account against
//! its own local state purely for the informational
//! `EstablishedScopedSession::visibility` it returns (never a gate on
//! itself); if that local lookup fails outright (for example, a first-time
//! joiner with no local room state yet), it defaults to `Invitee` rather
//! than failing an otherwise-successful handshake. A redemption runs the
//! join exchange whenever it holds a ticket, whatever this reports -- a
//! removed device that never learned of its removal still reads itself a
//! member (see `join.rs`'s "Who runs which side").
//!
//! ## Timeouts
//!
//! Every read uses [`tokio::time::timeout`] (via `hub_net::read_frame_generic`)
//! bounded by [`SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT`] for Hello/Proof/Ready
//! and [`SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT`] for each `AuthorityPage`
//! frame (larger, since one page can carry up to 512 envelopes); writes use
//! [`SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT`]. No step in this module ever
//! awaits a peer without one of these bounds. An inbound handshake also has
//! one total deadline including its first `accept_bi`; cancellation and any
//! refusal before establishment close its transport.
//!
//! One closure's pages also share one deadline, the same at both ends (audit
//! NET-02): [`SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT`] plus the contract's
//! transfer allowance of its declared bytes
//! (`hub_core::room_scoped_authority::room_scoped_authority_transfer_allowance`,
//! 128 KiB/s), counted by the writer from its first page and by the reader
//! from the first page it reads. The initiator's wait for the responder's
//! first page gets its own closure's allowance on top, since the responder
//! reads and checks that closure first. Each closure moved grants the same
//! allowance to an [`AuthorityAllowance`] the handshake's total deadlines --
//! [`SCOPED_SESSION_ACCEPT_DEADLINE`] and the session runtime's own --
//! stretch by: a closure the contract admits always has the time it needs
//! at that rate, a handshake moving no closure keeps its fixed deadlines,
//! and every deadline stays finite (at most 2 x 512 s more for two maximal
//! closures).
//!
//! ## Close-code mapping
//!
//! A frame whose leading `WireVersion` does not match the current wire
//! version closes with `VERSION`; a proof that fails cryptographic or
//! current-manifest-device-key verification, or a peer the visibility check
//! rejects, closes with `UNAUTHORIZED`; no room in the authority reception
//! budget closes with `BUSY` and a `retry_after_ms`; any other structural violation
//! (invalid transcript, out-of-order or inconsistent authority pages, an
//! unexpected frame where a specific one was required) closes with
//! `PROTOCOL`. `RoomScopedFrame::Close` shares `RoomScoped`'s message type
//! with every handshake body and Postcard carries no outer type tag, so
//! [`read_expected`] always tries the peer's intended type first and only
//! falls back to interpreting the same bytes as a `Close` frame on failure.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    bounded::LimitError,
    codec::{CanonicalWireError, WireBody, decode_canonical_body, encode_canonical_body},
    governance::GovernanceEnvelope,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, RoomId},
    limits::ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS,
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
    message::MessageType,
    room_scope::{RoomScopeIdBody, RoomScopeKind},
    room_scoped_authority::{
        RoomScopedAuthorityAssembly, RoomScopedAuthorityContractError, authority_pages,
        room_scoped_authority_transfer_allowance,
    },
    room_scoped_control::RoomScopedJoinPolicy,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        RoomScopedAuthorityEnvelopes, RoomScopedCloseCode, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedHello, RoomScopedReady, RoomScopedSessionRole, RoomScopedSessionScopes,
        RoomScopedTranscript, SignedRoomScopedProof, derive_room_scoped_session_transcript_digest,
    },
    wire::{Ed25519PublicKey, RoomScopedSessionNonce, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, OsEntropy,
    ROOM_SCOPED_SESSION_EXPORTER_LABEL, RoomScopedSessionExporterSecret,
    room_scoped_session_exporter_context, sign_room_scoped_proof,
    verify_room_scoped_proof_signature,
};
use hub_net::{
    GenericFrameIoError, ScopedLink, ScopedLinkError, ScopedRecvStream, ScopedSendStream,
};
use hub_room::{AcceptedRoomAccountAuthority, RoomAccountAuthorityError};
use hub_viewbase::SpaceDirectoryReduction;

use crate::HubApp;

use super::{
    ScopedRoomError, authoring,
    authority_budget::{
        AUTHORITY_BUDGET_WAIT, AUTHORITY_BUSY_RETRY_AFTER_MS, AuthorityReservation,
    },
    governance,
};

/// Bound on reading each Hello/Proof/Ready frame during the handshake.
/// Generous for a slow peer or a disk-bound local store read, far below
/// anything a user would perceive as a hang.
pub const SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound on writing each handshake frame.
pub const SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound on reading or writing one G11 `AuthorityPage` frame. Larger than
/// the plain handshake bound because one page can carry up to
/// [`hub_core::limits::ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES`]
/// governance envelopes. Also the fixed part of one closure's whole
/// deadline (module doc "Timeouts").
pub const SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT: Duration = Duration::from_secs(20);
/// One deadline for the whole inbound handshake, including the first stream,
/// stretched only by the [`AuthorityAllowance`] its closures earn.
pub(super) const SCOPED_SESSION_ACCEPT_DEADLINE: Duration = Duration::from_secs(20);
/// How long a responder refusing `BUSY` drains the initiator's remaining
/// pages so the initiator reads its refusal ([`refuse_busy`]).
const SCOPED_SESSION_BUSY_LINGER: Duration = Duration::from_secs(5);
// The replay never accepts a closure the contract cannot carry (audit NET-02); readers accept
// more (the never-brick reachability ceiling) for governance moved by other protocols.
const _: () = assert!(
    ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS <= hub_viewbase::governance::MAX_GOVERNANCE_OPERATIONS
);
/// `RoomScopedHello.issued_at_ms`/`expires_at_ms` window this module issues
/// its own Hellos with. Bounded well inside the carrier's own
/// `ROOM_SCOPED_SESSION_CONTROL_TTL_MS` (30s) so a slow peer still has time
/// to complete the handshake within the Hello's own stated lifetime.
const SCOPED_SESSION_HELLO_TTL_MS: u64 = 20_000;

/// Coarse admission class a completed handshake settles into (owner
/// decision/gap G12). See the module doc for exactly how each side decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedSessionVisibility {
    /// The peer is a current member of the Space per local reducer state.
    Member,
    /// The peer is not yet a member; this slice allows the session to exist
    /// only so a later slice's session driver can carry join frames over it.
    Invitee,
    /// ADR 0055 plan slice S25b2, owner decision 23: the peer is neither a
    /// member nor an invitee, but the room's genesis is locally known and
    /// its join policy currently accepts requests (`APPROVAL` or `OPEN`).
    /// It may do nothing on this session but ask to join
    /// (`hub_app::scoped_room::join`'s own link-issuer path) -- see
    /// [`classify_visibility`] for exactly how this is decided and
    /// `visible_scopes_for_peer`/the ordinary sync loop for why a peer
    /// classified this way is never handed any scope or admitted into that
    /// loop at all.
    Requester,
    /// ADR 0055 plan slice S37f: the peer's account joined the Space once
    /// and a kick, ban or leave this device admitted ended its membership,
    /// and neither an invite nor the join policy lets it back in. Once the
    /// handshake authenticated its device, it is served its own removal and
    /// what that removal rests on, then closed `UNAUTHORIZED`
    /// (`super::join::serve_removal_notice`), so a device that was offline
    /// while its account was removed learns of it from any member.
    Removed,
    /// Review G3-04: an account that never joined an `INVITE_ONLY` Space
    /// this device knows -- possibly a member admitted while this device was
    /// away -- or any other account dialing for a Space this device does not
    /// know, which looks the same to it. Its session runs the bounded,
    /// pull-only governance catch-up alone (`super::join_catch_up`), which ends
    /// `BUSY`: no join request, no join link and no Space data.
    CatchUp,
    /// Owner decision (2026-10-25): any account but the local one dialing for
    /// a Space the account's directory hides here -- a leave or removal
    /// another device of the account recorded -- member, invitee or stranger
    /// alike. Its session is a [`Self::CatchUp`] one that reads the Space as
    /// this device holding nothing of it (`super::join_catch_up::recover`'s
    /// `blind`), so it sees exactly what a Space this device never held shows.
    Hidden,
}

/// One established, authority-checked scoped room session. No sync loop or
/// live frame routing exists yet (S11b); this is the handshake's own result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EstablishedScopedSession {
    pub room_id: RoomId,
    pub local_role: RoomScopedSessionRole,
    pub peer_account_id: AccountId,
    pub peer_device_id: DeviceId,
    pub peer_device_generation: u32,
    pub peer_manifest_id: ManifestId,
    pub visibility: ScopedSessionVisibility,
    pub transcript: RoomScopedTranscript,
}

#[derive(Debug, thiserror::Error)]
pub enum ScopedSessionError {
    #[error(transparent)]
    App(#[from] ScopedRoomError),
    #[error(transparent)]
    Link(#[from] ScopedLinkError),
    #[error(transparent)]
    Frame(#[from] GenericFrameIoError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Authority(#[from] RoomAccountAuthorityError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    /// An authority closure, or a page of one, fell outside the scoped
    /// authority contract (audit NET-02): this device's own closure before
    /// any page of it was written, or a peer's page, which closes `PROTOCOL`.
    #[error(transparent)]
    AuthorityContract(#[from] RoomScopedAuthorityContractError),
    /// The peer closed the handshake with a typed `RoomScopedFrame::Close`.
    #[error("scoped session peer closed with code {code} (retry_after_ms {retry_after_ms:?})")]
    ClosedByPeer {
        code: u16,
        retry_after_ms: Option<u32>,
    },
    /// A frame's leading `WireVersion` did not match this wire version.
    #[error("scoped session frame version mismatch")]
    VersionMismatch,
    /// A structural handshake violation other than a version mismatch.
    #[error("scoped session protocol violation: {0}")]
    Protocol(&'static str),
    /// The peer failed proof or visibility authorization.
    #[error("peer is not authorized to establish this scoped session")]
    Unauthorized,
    /// Audit NET-02 follow-up: the app's authority reception budget
    /// (`super::authority_budget`) found no room for the peer's closure
    /// within [`super::authority_budget::AUTHORITY_BUDGET_WAIT`]. Closes
    /// `BUSY` with `retry_after_ms`.
    #[error("no room to receive the peer's authority now; retry after {retry_after_ms} ms")]
    AuthorityBusy { retry_after_ms: u32 },
}

impl ScopedSessionError {
    /// How long a `BUSY` refusal of this handshake -- the peer's, or this
    /// side's own for want of room -- asks before the next attempt.
    pub(super) fn busy_retry_after(&self) -> Option<Duration> {
        match self {
            Self::ClosedByPeer {
                code,
                retry_after_ms: Some(retry_after_ms),
            } if *code == RoomScopedCloseCode::BUSY.code() => {
                Some(Duration::from_millis(u64::from(*retry_after_ms)))
            }
            Self::AuthorityBusy { retry_after_ms } => {
                Some(Duration::from_millis(u64::from(*retry_after_ms)))
            }
            _ => None,
        }
    }
}

/// Audit NET-02: the time one handshake's authority exchange has earned on
/// top of the fixed deadlines that bound it -- the contract's transfer
/// allowance of each closure it moves, granted alike at both ends once that
/// closure's size is known (module doc "Timeouts"). Clones share one
/// account, so the deadlines a caller nests around one handshake all
/// stretch by the same grants.
#[derive(Clone, Debug, Default)]
pub(super) struct AuthorityAllowance {
    millis: Arc<AtomicU64>,
    // A redemption may redial. Its outer clock earns at most one
    // handshake's transfer allowance, even across work challenges.
    redemption: Option<Arc<AtomicU64>>,
}

impl AuthorityAllowance {
    pub(super) fn join_attempt(&self) -> Self {
        Self {
            redemption: Some(Arc::clone(&self.millis)),
            ..Self::default()
        }
    }

    /// Adds the transfer allowance of one closure of `closure_bytes`
    /// declared canonical bytes; the contract bounds both how much one
    /// closure earns and how many one handshake moves (two).
    pub(super) fn grant(&self, closure_bytes: u32) {
        let allowance = room_scoped_authority_transfer_allowance(closure_bytes);
        let millis = u64::try_from(allowance.as_millis()).unwrap_or(u64::MAX);
        let before = self.millis.fetch_add(millis, Ordering::Relaxed);
        if let Some(total) = &self.redemption {
            total.fetch_max(before.saturating_add(millis), Ordering::Relaxed);
        }
    }

    /// Called once after authentication, only on a join. Sealing and
    /// acknowledging membership needs a frame window even if the handshake
    /// used nearly the whole base deadline. This never extends a Hello.
    pub(super) fn grant_join_exchange(&self) {
        let extra = super::join::SCOPED_JOIN_FRAME_READ_TIMEOUT;
        self.millis.fetch_add(
            u64::try_from(extra.as_millis()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }

    /// Everything granted so far.
    pub(super) fn granted(&self) -> Duration {
        Duration::from_millis(self.millis.load(Ordering::Relaxed))
    }

    /// Runs `future` until `base` from now plus whatever this allowance is
    /// granted meanwhile; `None` once that passes first. Every grant is
    /// finite, so is the deadline.
    pub(super) async fn bound<F: Future>(&self, base: Duration, future: F) -> Option<F::Output> {
        let start = tokio::time::Instant::now();
        let mut future = std::pin::pin!(future);
        loop {
            let deadline = start + base + self.granted();
            match tokio::time::timeout_at(deadline, future.as_mut()).await {
                Ok(output) => return Some(output),
                Err(_) if start + base + self.granted() > deadline => {}
                Err(_) => return None,
            }
        }
    }
}

/// Initiates a scoped session for `room_id` as `device`, over an already
/// established `link`. See the module doc for the full transcript and
/// close-code mapping.
pub async fn scoped_session_initiate(
    app: &Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    room_id: RoomId,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<EstablishedScopedSession, ScopedSessionError> {
    scoped_session_initiate_within(
        app,
        link,
        room_id,
        device,
        now_ms,
        &AuthorityAllowance::default(),
    )
    .await
}

/// [`scoped_session_initiate`], granting what its authority exchange earns
/// to `allowance`, which a caller's own deadline around it stretches by.
pub(super) async fn scoped_session_initiate_within(
    app: &Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    room_id: RoomId,
    device: &DeviceKeyBundle,
    now_ms: u64,
    allowance: &AuthorityAllowance,
) -> Result<EstablishedScopedSession, ScopedSessionError> {
    let use_cases = app.scoped_rooms();
    let local_authority = use_cases.local_account_authority(room_id)?;
    let local_account_id = local_authority.account_id();
    let local_manifest_id = local_authority.current_manifest().manifest_id;

    let initiator_hello =
        build_hello(room_id, device, local_account_id, local_manifest_id, now_ms)?;

    let (mut send, mut recv) = link.open_bi().await?;

    write_body(
        &mut send,
        &initiator_hello,
        SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT,
    )
    .await?;
    let responder_hello: RoomScopedHello =
        match read_expected(&mut recv, SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT).await {
            Ok(value) => value,
            Err(error) => return Err(abort(&mut send, error).await),
        };

    let transcript = RoomScopedTranscript {
        version: WireVersion::new(),
        initiator: initiator_hello.clone(),
        responder: responder_hello.clone(),
    };
    if transcript.validate_shape().is_err() {
        let error = ScopedSessionError::Protocol("invalid scoped session transcript");
        return Err(abort(&mut send, error).await);
    }

    let exporter = derive_exporter(&link, &transcript)?;

    let own_proof = sign_room_scoped_proof(
        device,
        &transcript,
        RoomScopedSessionRole::INITIATOR,
        &exporter,
    )?;
    write_body(
        &mut send,
        &own_proof,
        SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT,
    )
    .await?;

    let responder_proof: SignedRoomScopedProof =
        match read_expected(&mut recv, SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT).await {
            Ok(value) => value,
            Err(error) => return Err(abort(&mut send, error).await),
        };
    if verify_room_scoped_proof_signature(
        &transcript,
        RoomScopedSessionRole::RESPONDER,
        &exporter,
        responder_hello.device_signing_public_key,
        &responder_proof,
    )
    .is_err()
    {
        return Err(abort(&mut send, ScopedSessionError::Unauthorized).await);
    }

    // Audit NET-01: the initiator's whole closure goes first, while the
    // responder reads it; the responder's comes back only after it, once
    // the responder has read and checked this one -- which its first page
    // waits on, within this closure's own allowance (NET-02).
    write_authority_pages(
        &mut send,
        local_authority.commitment(),
        local_authority.governance_envelopes(),
        allowance,
    )
    .await?;
    let own_allowance = room_scoped_authority_transfer_allowance(
        local_authority.commitment().aggregate_closure_byte_count,
    );
    // The reservation `_reception` holds the closure's room in the app's
    // authority budget until the handshake ends, however it ends.
    let (peer_commitment, peer_envelopes, _reception) = match read_authority_pages(
        &mut recv,
        SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT + own_allowance,
        allowance,
        app,
        link.remote().endpoint_id(),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return Err(abort(&mut send, error).await),
    };
    if peer_commitment.account_id != responder_hello.account_id {
        let error = ScopedSessionError::Protocol(
            "authority page commitment account does not match the peer hello",
        );
        return Err(abort(&mut send, error).await);
    }

    let peer_authority = match AcceptedRoomAccountAuthority::new(
        room_id,
        responder_hello.account_id,
        peer_commitment,
        peer_envelopes,
        Vec::new(),
    ) {
        Ok(authority) => authority,
        Err(error) => return Err(abort(&mut send, ScopedSessionError::Authority(error)).await),
    };
    let remote = link.remote().endpoint_id();
    if let Err(error) = verify_peer_device(app, &peer_authority, &responder_hello, remote) {
        return Err(abort(&mut send, error).await);
    }
    use_cases.persist_peer_account_authority(&peer_authority)?;

    let ready: RoomScopedReady =
        match read_expected(&mut recv, SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT).await {
            Ok(value) => value,
            Err(error) => return Err(abort(&mut send, error).await),
        };
    let expected_digest = derive_room_scoped_session_transcript_digest(&transcript)?;
    if ready.transcript_digest != expected_digest {
        let error = ScopedSessionError::Protocol("ready frame transcript digest mismatch");
        return Err(abort(&mut send, error).await);
    }

    // Informational: the catch-up class is the acceptor's own, as before it.
    let visibility = match classify_visibility(app, room_id, local_account_id, false, None, now_ms)
    {
        Ok(ScopedSessionVisibility::CatchUp | ScopedSessionVisibility::Hidden) | Err(_) => {
            ScopedSessionVisibility::Invitee
        }
        Ok(visibility) => visibility,
    };

    Ok(EstablishedScopedSession {
        room_id,
        local_role: RoomScopedSessionRole::INITIATOR,
        peer_account_id: responder_hello.account_id,
        peer_device_id: responder_hello.device_id,
        peer_device_generation: responder_hello.device_generation,
        peer_manifest_id: responder_hello.manifest_id,
        visibility,
        transcript,
    })
}

/// Accepts one inbound scoped session as `device`, over an already
/// established `link`. See the module doc, especially "Visibility", for the
/// admission rule this enforces before any authority is exchanged.
pub async fn scoped_session_accept(
    app: &Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<EstablishedScopedSession, ScopedSessionError> {
    scoped_session_accept_with_first_stream_deadline(
        app,
        link,
        device,
        now_ms,
        SCOPED_SESSION_ACCEPT_DEADLINE,
    )
    .await
}

/// An unknown transport must open its first stream and deliver its whole
/// Hello promptly. After the Hello, the usual total accept deadline still
/// covers the authority exchange.
pub(super) async fn scoped_session_accept_with_first_stream_deadline(
    app: &Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    device: &DeviceKeyBundle,
    now_ms: u64,
    first_stream_deadline: Duration,
) -> Result<EstablishedScopedSession, ScopedSessionError> {
    scoped_session_accept_within(
        app,
        link,
        device,
        now_ms,
        first_stream_deadline,
        &AuthorityAllowance::default(),
        None,
    )
    .await
}

/// [`scoped_session_accept_with_first_stream_deadline`], whose total
/// deadline -- [`SCOPED_SESSION_ACCEPT_DEADLINE`] -- stretches by what its
/// authority exchange grants `allowance`, as a caller's own deadline around
/// it may too (module doc "Timeouts"). `hiding`, the session runtime's Space
/// directory, classifies a Space it hides [`ScopedSessionVisibility::Hidden`];
/// `None` hides nothing.
pub(super) async fn scoped_session_accept_within(
    app: &Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    device: &DeviceKeyBundle,
    now_ms: u64,
    first_stream_deadline: Duration,
    allowance: &AuthorityAllowance,
    hiding: Option<&SpaceDirectoryReduction>,
) -> Result<EstablishedScopedSession, ScopedSessionError> {
    let mut pending = PendingScopedLink::new(Arc::clone(&link));
    let result = allowance
        .bound(
            SCOPED_SESSION_ACCEPT_DEADLINE,
            scoped_session_accept_inner(
                app,
                link,
                device,
                now_ms,
                first_stream_deadline,
                allowance,
                hiding,
            ),
        )
        .await
        .unwrap_or(Err(ScopedSessionError::Frame(
            GenericFrameIoError::ReadTimeout,
        )));
    if result.is_ok() {
        pending.established();
    } else if let Err(error) = &result
        && let Some(code) = close_code_for(error)
        && let Some(link) = pending.link.take()
    {
        link.close(u32::from(code.code()), b"session refused");
    }
    result
}

/// Closing on drop also covers timeout, task cancellation and an early `?`.
pub(super) struct PendingScopedLink {
    link: Option<Arc<dyn ScopedLink>>,
    served_close: Option<(RoomScopedCloseCode, &'static [u8])>,
}
impl PendingScopedLink {
    pub(super) fn new(link: Arc<dyn ScopedLink>) -> Self {
        Self {
            link: Some(link),
            served_close: None,
        }
    }
    pub(super) fn established(&mut self) {
        self.link = None;
    }
    pub(super) fn served(&mut self, code: RoomScopedCloseCode, reason: &'static [u8]) {
        self.served_close = Some((code, reason));
    }
    pub(super) fn finish(&mut self) {
        if let Some(link) = self.link.take() {
            let (code, reason) = self
                .served_close
                .unwrap_or((RoomScopedCloseCode::PROTOCOL, b"session refused"));
            link.close(u32::from(code.code()), reason);
        }
    }
}
impl Drop for PendingScopedLink {
    fn drop(&mut self) {
        if let Some(link) = &self.link {
            let (code, reason) = self
                .served_close
                .unwrap_or((RoomScopedCloseCode::PROTOCOL, b"session not established"));
            link.close(u32::from(code.code()), reason);
        }
    }
}

async fn scoped_session_accept_inner(
    app: &Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    device: &DeviceKeyBundle,
    now_ms: u64,
    first_stream_deadline: Duration,
    allowance: &AuthorityAllowance,
    hiding: Option<&SpaceDirectoryReduction>,
) -> Result<EstablishedScopedSession, ScopedSessionError> {
    // `first_stream_deadline` covers the first stream and the whole Hello on
    // it (R03): opening a stream and sending one byte buys no more time.
    let hello_deadline = tokio::time::Instant::now() + first_stream_deadline;
    let timed_out = || ScopedSessionError::Frame(GenericFrameIoError::ReadTimeout);
    let (mut send, mut recv) = tokio::time::timeout_at(hello_deadline, link.accept_bi())
        .await
        .map_err(|_| timed_out())??;

    let result = accept_on_stream(
        app,
        link,
        device,
        now_ms,
        hello_deadline,
        allowance,
        hiding,
        &mut send,
        &mut recv,
    )
    .await;
    match result {
        Err(error) if close_code_for(&error).is_some() => {
            Err(refuse_busy(&mut send, &mut recv, error).await)
        }
        other => other,
    }
}

#[allow(clippy::too_many_arguments)]
async fn accept_on_stream(
    app: &Arc<HubApp>,
    link: Arc<dyn ScopedLink>,
    device: &DeviceKeyBundle,
    now_ms: u64,
    hello_deadline: tokio::time::Instant,
    allowance: &AuthorityAllowance,
    hiding: Option<&SpaceDirectoryReduction>,
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
) -> Result<EstablishedScopedSession, ScopedSessionError> {
    let initiator_hello: RoomScopedHello = match tokio::time::timeout_at(
        hello_deadline,
        read_expected(recv, SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT),
    )
    .await
    {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => return Err(error),
        Err(_) => return Err(ScopedSessionError::Frame(GenericFrameIoError::ReadTimeout)),
    };
    let room_id = initiator_hello.room_id;

    // ADR 0055 plan slice S37d: a device of the local account itself.
    let from_own_device = initiator_hello.account_id == app.scoped_rooms().local_account_id()?;
    let visibility = match classify_visibility(
        app,
        room_id,
        initiator_hello.account_id,
        from_own_device,
        hiding,
        now_ms,
    ) {
        Ok(visibility) => visibility,
        Err(error) => return Err(error),
    };
    // Plan slice S40: a device of an account the local account blocked is
    // refused exactly as a stranger to the Space is -- the same close, at the
    // same step, after the same governance read, before this device says
    // anything of itself -- so the session layer tells it nothing a stranger
    // does not learn (`super::blocks`).
    if !from_own_device && super::blocks::is_blocked(app, initiator_hello.account_id) {
        return Err(ScopedSessionError::Unauthorized);
    }

    let use_cases = app.scoped_rooms();
    let local_authority =
        use_cases
            .local_account_authority(room_id)
            .map_err(|error| match error {
                ScopedRoomError::AccountAuthorityUnavailable
                | ScopedRoomError::AuthorityUnavailable { .. } => {
                    ScopedSessionError::AuthorityBusy {
                        retry_after_ms: 500,
                    }
                }
                other => other.into(),
            })?;
    let local_account_id = local_authority.account_id();
    let local_manifest_id = local_authority.current_manifest().manifest_id;
    let responder_hello =
        build_hello(room_id, device, local_account_id, local_manifest_id, now_ms)?;

    let transcript = RoomScopedTranscript {
        version: WireVersion::new(),
        initiator: initiator_hello.clone(),
        responder: responder_hello.clone(),
    };
    if transcript.validate_shape().is_err() {
        let error = ScopedSessionError::Protocol("invalid scoped session transcript");
        return Err(error);
    }

    write_body(
        send,
        &responder_hello,
        SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT,
    )
    .await?;

    let initiator_proof: SignedRoomScopedProof =
        match read_expected(recv, SCOPED_SESSION_HANDSHAKE_READ_TIMEOUT).await {
            Ok(value) => value,
            Err(error) => return Err(error),
        };

    let exporter = derive_exporter(&link, &transcript)?;
    if verify_room_scoped_proof_signature(
        &transcript,
        RoomScopedSessionRole::INITIATOR,
        &exporter,
        initiator_hello.device_signing_public_key,
        &initiator_proof,
    )
    .is_err()
    {
        return Err(ScopedSessionError::Unauthorized);
    }

    let own_proof = sign_room_scoped_proof(
        device,
        &transcript,
        RoomScopedSessionRole::RESPONDER,
        &exporter,
    )?;
    write_body(send, &own_proof, SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT).await?;

    // Audit NET-01: the responder reads the initiator's whole closure, and
    // checks it, before it writes a byte of its own (module doc "Handshake
    // transcript"); the initiator is writing it meanwhile and reads only
    // once it is done.
    let (peer_commitment, peer_envelopes, _reception) = match read_authority_pages(
        recv,
        SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT,
        allowance,
        app,
        link.remote().endpoint_id(),
    )
    .await
    {
        Ok(value) => value,
        Err(error @ ScopedSessionError::AuthorityBusy { .. }) => {
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    if peer_commitment.account_id != initiator_hello.account_id {
        let error = ScopedSessionError::Protocol(
            "authority page commitment account does not match the peer hello",
        );
        return Err(error);
    }

    let peer_authority = match AcceptedRoomAccountAuthority::new(
        room_id,
        initiator_hello.account_id,
        peer_commitment,
        peer_envelopes,
        Vec::new(),
    ) {
        Ok(authority) => authority,
        Err(error) => return Err(ScopedSessionError::Authority(error)),
    };
    let remote = link.remote().endpoint_id();
    verify_peer_device(app, &peer_authority, &initiator_hello, remote)?;
    write_authority_pages(
        send,
        local_authority.commitment(),
        local_authority.governance_envelopes(),
        allowance,
    )
    .await?;
    // R-SYNC-6: an account the Space has not admitted leaves nothing in the store; its
    // authority waits in memory for its join's admission.
    if matches!(
        visibility,
        ScopedSessionVisibility::CatchUp | ScopedSessionVisibility::Hidden
    ) {
        use_cases.hold_catch_up_peer_authority(peer_authority);
    } else if matches!(
        visibility,
        ScopedSessionVisibility::Requester | ScopedSessionVisibility::Invitee
    ) {
        use_cases.hold_unadmitted_peer_authority(peer_authority);
    } else {
        use_cases.persist_peer_account_authority(&peer_authority)?;
    }

    let ready = RoomScopedReady {
        ext: Default::default(),
        version: WireVersion::new(),
        transcript_digest: derive_room_scoped_session_transcript_digest(&transcript)?,
    };
    write_body(send, &ready, SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT).await?;

    Ok(EstablishedScopedSession {
        room_id,
        local_role: RoomScopedSessionRole::RESPONDER,
        peer_account_id: initiator_hello.account_id,
        peer_device_id: initiator_hello.device_id,
        peer_device_generation: initiator_hello.device_generation,
        peer_manifest_id: initiator_hello.manifest_id,
        visibility,
        transcript,
    })
}

/// The acceptor's own visibility gate (G12): local-state-only, never the
/// peer's own claims. See the module doc for the exact rule.
///
/// ADR 0055 plan slices S37d and S37f add two cases. A device of the local
/// account itself (`from_own_device`, only ever set by the acceptor), for a
/// Space this device holds no state of, or one the account's Space directory
/// lists live, is a `Member`: it may only bring this device the Space, which
/// its account belongs to -- a sibling this device learns the Space from
/// while its directory does not list it yet, or one that holds the
/// account's rejoin this device has not admitted -- and for a Space the
/// account left or was removed from it is `Removed`, never an invitee or a
/// requester. And an account that joined once and is
/// no member any more, whom neither an invite nor the join policy lets back
/// in -- a banned one included -- is [`ScopedSessionVisibility::Removed`],
/// served the removal once its device authenticated; any other account is
/// refused at once.
///
/// Owner decision (2026-10-25): before all of that, any other account
/// dialing for a Space `hiding`, the session runtime's Space directory, hides
/// here is [`ScopedSessionVisibility::Hidden`]: no membership, invite, ban or
/// policy of the Space is read for it, so its class tells it nothing a Space
/// this device never held would not. The same reads precede the class of a
/// Space this device does not know.
fn classify_visibility(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    from_own_device: bool,
    hiding: Option<&SpaceDirectoryReduction>,
    now_ms: u64,
) -> Result<ScopedSessionVisibility, ScopedSessionError> {
    let state = governance::state(app, room_id)?;
    let hidden = !from_own_device
        && hiding.is_some_and(|directory| {
            app.scoped_rooms()
                .local_account_id()
                .is_ok_and(|local| super::space_directory::space_hidden(directory, &state, local))
        });
    if hidden {
        return Ok(ScopedSessionVisibility::Hidden);
    }
    if state.is_member(peer_account_id) {
        return Ok(ScopedSessionVisibility::Member);
    }
    let holds_nothing = state.genesis_operation_id().is_none();
    let listed = || {
        app.scoped_rooms()
            .space_directory()
            .is_ok_and(|directory| super::space_directory::directory_lists(&directory, room_id))
    };
    if from_own_device && (holds_nothing || listed()) {
        return Ok(ScopedSessionVisibility::Member);
    }
    // Review G3-04: a Space this device does not know answers a stranger exactly as a known
    // invite-only one does, so the handshake tells nobody which Spaces this device is in.
    if holds_nothing {
        return Ok(ScopedSessionVisibility::CatchUp);
    }
    // Plan slice S37f: read off the governance, so a stranger's handshake costs
    // this device no walk of the Space's history.
    let removed = || -> Result<ScopedSessionVisibility, ScopedSessionError> {
        if state.has_joined(peer_account_id) {
            Ok(ScopedSessionVisibility::Removed)
        } else {
            Err(ScopedSessionError::Unauthorized)
        }
    };
    // ADR 0055 plan slice S31b: a banned account may neither join through an
    // invite nor ask to join, so it is refused before either is considered;
    // a kicked or departed one is simply no member any more. Nor does a
    // device of the local account join or ask to: this device's own account
    // left or was removed.
    if from_own_device || state.is_banned(peer_account_id) {
        return removed();
    }
    if active_invite_operation(app, room_id, peer_account_id, now_ms)?.is_some() {
        return Ok(ScopedSessionVisibility::Invitee);
    }
    // ADR 0055 plan slice S25b2, owner decision 23: a non-member, non-invitee
    // peer may still open a join-link session while the Space's own policy
    // accepts requests -- see `ScopedSessionVisibility::Requester`'s own doc.
    match state.join_policy() {
        RoomScopedJoinPolicy::INVITE_ONLY
            if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP) =>
        {
            Ok(ScopedSessionVisibility::Requester)
        }
        RoomScopedJoinPolicy::APPROVAL | RoomScopedJoinPolicy::OPEN => {
            Ok(ScopedSessionVisibility::Requester)
        }
        // Review G3-04: a newcomer this device has not learned of yet may
        // still teach it its own admission.
        RoomScopedJoinPolicy::INVITE_ONLY if !state.has_joined(peer_account_id) => {
            Ok(ScopedSessionVisibility::CatchUp)
        }
        _ => removed(),
    }
}

/// `peer_account_id`'s own currently active target invite operation in
/// `room_id`'s governance, if any: the lowest by id of the invites it may
/// join through as of `now_ms` (`GovernanceState::open_invites_to`), one
/// durable point read. `pub(super)` (ADR 0055 plan slice S25b2) so
/// `join.rs`'s own link-issuer path can hand a previously-approved,
/// reconnecting requester back its own already-active invite -- see that
/// module's "Invitee + JoinLinkRequest" handling. Returns the bare
/// [`ScopedRoomError`] its own read can produce, not [`ScopedSessionError`]:
/// unlike every other function in this module, both of its callers (this
/// module's own [`classify_visibility`] and `join.rs`) convert into two
/// *different* outer error types, and [`ScopedRoomError`] already has a
/// `#[from]` conversion into each.
pub(super) fn active_invite_operation(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer_account_id: AccountId,
    now_ms: u64,
) -> Result<Option<SignedRoomScopedOperation>, ScopedRoomError> {
    let state = governance::state(app, room_id)?;
    let Some((invite_id, _)) = state.open_invites_to(peer_account_id, now_ms).next() else {
        return Ok(None);
    };
    authoring::find_scope_operation(app.store(), authoring::space_scope(room_id), invite_id)
}

/// ADR 0055 plan slice S37b, owner decision 64: cross-checks the peer's
/// claimed device (from its Hello and proof) against the current manifest
/// of the union of the peer account's governance this device already holds
/// ([`super::ScopedRoomUseCases::resolve_authority`]) and the closure the
/// peer `presented`. The presented closure alone would let a revoked device
/// pass by presenting governance from before its revocation; the union
/// carries every revocation either side knows. TH-35: the device's entry
/// must also name `remote`, the link's authenticated iroh endpoint, so a
/// device's signing key opens sessions only from its own endpoint, as voice
/// links and attachment permits already require. Refused as
/// [`ScopedSessionError::Unauthorized`], which closes `UNAUTHORIZED`.
fn verify_peer_device(
    app: &Arc<HubApp>,
    presented: &AcceptedRoomAccountAuthority,
    hello: &RoomScopedHello,
    remote: IrohEndpointId,
) -> Result<(), ScopedSessionError> {
    let use_cases = app.scoped_rooms();
    let stored = match use_cases.resolve_authority(presented.room_id(), presented.account_id()) {
        Ok(stored) => Some(stored),
        Err(ScopedRoomError::AuthorityUnavailable { .. }) => None,
        Err(other) => return Err(ScopedSessionError::App(other)),
    };
    let manifest = union_current_manifest(stored.as_deref(), presented)?;
    verify_peer_device_key(
        &manifest,
        hello.device_id,
        hello.device_generation,
        hello.device_signing_public_key,
        remote,
    )
}

/// The current manifest of the union of `stored` and `presented`, one
/// account's governance closures: whichever closure contains the other
/// already holds it, and only two diverging closures are merged and reduced
/// again. A union that does not reduce cleanly is refused. `pub(super)` so
/// `session_tests` can check it against a real revocation.
pub(super) fn union_current_manifest<'a>(
    stored: Option<&'a AcceptedRoomAccountAuthority>,
    presented: &'a AcceptedRoomAccountAuthority,
) -> Result<Cow<'a, DeviceManifest>, ScopedSessionError> {
    let Some(stored) = stored else {
        return Ok(Cow::Borrowed(presented.current_manifest()));
    };
    let closure_ids = |authority: &AcceptedRoomAccountAuthority| {
        authority
            .governance_envelopes()
            .iter()
            .map(|envelope| envelope.unsigned.governance_op_id)
            .collect::<BTreeSet<GovernanceOpId>>()
    };
    let stored_ids = closure_ids(stored);
    let presented_ids = closure_ids(presented);
    if stored_ids.is_subset(&presented_ids) {
        return Ok(Cow::Borrowed(presented.current_manifest()));
    }
    if presented_ids.is_subset(&stored_ids) {
        return Ok(Cow::Borrowed(stored.current_manifest()));
    }
    let mut merged: BTreeMap<GovernanceOpId, &GovernanceEnvelope> = BTreeMap::new();
    for envelope in stored
        .governance_envelopes()
        .iter()
        .chain(presented.governance_envelopes())
    {
        merged
            .entry(envelope.unsigned.governance_op_id)
            .or_insert(envelope);
    }
    let operations: Vec<GovernanceEnvelope> = merged.into_values().cloned().collect();
    let governance =
        hub_viewbase::validate_complete_governance(presented.account_id(), &operations)
            .map_err(|_| ScopedSessionError::Unauthorized)?;
    if !governance.reduction().rejected.is_empty() {
        return Err(ScopedSessionError::Unauthorized);
    }
    let manifest = governance
        .reduction()
        .manifest
        .clone()
        .map_err(|_| ScopedSessionError::Unauthorized)?;
    Ok(Cow::Owned(manifest))
}

/// Cross-checks a peer's claimed `device_signing_public_key` (from its Hello
/// and proof) against `manifest`'s active device entry for that exact device
/// id/generation. This is the deferred half of "verifies the proof signature
/// against the peer's current manifest device key":
/// `verify_room_scoped_proof_signature` alone only proves the signer held the
/// private key matching the Hello's claimed public key, never that key's
/// current standing. The entry must name `remote` as its endpoint too
/// (TH-35).
fn verify_peer_device_key(
    manifest: &DeviceManifest,
    peer_device_id: DeviceId,
    peer_device_generation: u32,
    claimed_signing_public_key: Ed25519PublicKey,
    remote: IrohEndpointId,
) -> Result<(), ScopedSessionError> {
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == peer_device_id && entry.device_generation == peer_device_generation
        })
        .ok_or(ScopedSessionError::Unauthorized)?;
    if entry.signing_public_key != claimed_signing_public_key || entry.iroh_endpoint_id != remote {
        return Err(ScopedSessionError::Unauthorized);
    }
    Ok(())
}

fn build_hello(
    room_id: RoomId,
    device: &DeviceKeyBundle,
    account_id: AccountId,
    manifest_id: ManifestId,
    now_ms: u64,
) -> Result<RoomScopedHello, ScopedSessionError> {
    let mut entropy = OsEntropy;
    let mut nonce_bytes = [0_u8; 32];
    entropy.fill(&mut nonce_bytes)?;
    let scope = RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    };
    let expires_at_ms = now_ms
        .checked_add(SCOPED_SESSION_HELLO_TTL_MS)
        .ok_or(ScopedSessionError::Protocol("hello expiry overflowed"))?;
    Ok(RoomScopedHello {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id,
        account_id,
        device_id: device.device_id(),
        device_generation: device.generation(),
        manifest_id,
        device_signing_public_key: device.signing_key().public_key(),
        requested_scopes: RoomScopedSessionScopes::new(vec![scope])?,
        nonce: RoomScopedSessionNonce::from_bytes(nonce_bytes),
        issued_at_ms: now_ms,
        expires_at_ms,
    })
}

fn derive_exporter(
    link: &Arc<dyn ScopedLink>,
    transcript: &RoomScopedTranscript,
) -> Result<RoomScopedSessionExporterSecret, ScopedSessionError> {
    let context = room_scoped_session_exporter_context(transcript)?;
    let bytes = link.export_secret(ROOM_SCOPED_SESSION_EXPORTER_LABEL, &context)?;
    Ok(RoomScopedSessionExporterSecret::try_from_bytes(bytes)?)
}

async fn write_body<T: WireBody>(
    send: &mut ScopedSendStream,
    value: &T,
    deadline: Duration,
) -> Result<(), ScopedSessionError> {
    let body = encode_canonical_body(value)?;
    hub_net::write_frame_generic(send, T::MESSAGE_TYPE, &body, deadline).await?;
    Ok(())
}

/// Reads one frame within `deadline` and decodes it as `T`. See the module
/// doc's "Close-code mapping" for why a decode failure is not immediately
/// fatal: the same bytes are tried as a `RoomScopedFrame::Close` before
/// giving up, since every carrier here shares one wire message type.
async fn read_expected<T: WireBody>(
    recv: &mut ScopedRecvStream,
    deadline: Duration,
) -> Result<T, ScopedSessionError> {
    let frame = hub_net::read_frame_generic(recv, &[MessageType::RoomScoped], deadline).await?;
    match decode_canonical_body::<T>(frame.body()) {
        Ok(value) => Ok(value),
        Err(primary) => {
            if peek_wire_version_mismatch(frame.body()) {
                return Err(ScopedSessionError::VersionMismatch);
            }
            match decode_canonical_body::<RoomScopedFrame>(frame.body()) {
                Ok(RoomScopedFrame {
                    kind:
                        RoomScopedFrameKind::Close {
                            code,
                            retry_after_ms,
                        },
                    ..
                }) => Err(ScopedSessionError::ClosedByPeer {
                    code: code.reader_code().code(),
                    retry_after_ms,
                }),
                _ => Err(ScopedSessionError::Canonical(primary)),
            }
        }
    }
}

/// Peeks just the leading `WireVersion` field every carrier in this module
/// starts with, without running full canonical shape validation. `WireVersion`
/// itself rejects any other code at `Deserialize` time (defense in depth,
/// see `hub-core`'s own note on this), so a full decode can never surface a
/// version mismatch as a distinct, typed reason once wrapped in
/// `CanonicalWireError` -- this peek is what lets [`read_expected`] tell a
/// version mismatch apart from any other malformed body.
fn peek_wire_version_mismatch(body: &[u8]) -> bool {
    match postcard::take_from_bytes::<u16>(body) {
        Ok((code, _)) => code != WireVersion::new().code(),
        Err(_) => false,
    }
}

async fn write_close(
    send: &mut ScopedSendStream,
    code: RoomScopedCloseCode,
    retry_after_ms: Option<u32>,
    deadline: Duration,
) -> Result<(), ScopedSessionError> {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Close {
            code,
            retry_after_ms,
        },
    };
    write_body(send, &frame, deadline).await
}

fn close_code_for(error: &ScopedSessionError) -> Option<RoomScopedCloseCode> {
    match error {
        ScopedSessionError::VersionMismatch => Some(RoomScopedCloseCode::VERSION),
        ScopedSessionError::Unauthorized => Some(RoomScopedCloseCode::UNAUTHORIZED),
        ScopedSessionError::Protocol(_) | ScopedSessionError::AuthorityContract(_) => {
            Some(RoomScopedCloseCode::PROTOCOL)
        }
        ScopedSessionError::AuthorityBusy { .. } => Some(RoomScopedCloseCode::BUSY),
        ScopedSessionError::Link(_)
        | ScopedSessionError::Frame(
            GenericFrameIoError::Io(_)
            | GenericFrameIoError::ReadTimeout
            | GenericFrameIoError::WriteTimeout,
        ) => None,
        _ => Some(RoomScopedCloseCode::PROTOCOL),
    }
}

/// Sends the close frame `error` maps to (if any), then returns `error`
/// unchanged so every call site can `return Err(abort(&mut send, error).await);`.
/// A failure to write the close frame itself is not this function's problem
/// to report: the original `error` is what the caller asked about.
async fn abort(send: &mut ScopedSendStream, error: ScopedSessionError) -> ScopedSessionError {
    if let Some(code) = close_code_for(&error) {
        let retry_after_ms = match &error {
            ScopedSessionError::AuthorityBusy { retry_after_ms } => Some(*retry_after_ms),
            _ => None,
        };
        let _ = write_close(
            send,
            code,
            retry_after_ms,
            SCOPED_SESSION_HANDSHAKE_WRITE_TIMEOUT,
        )
        .await;
    }
    error
}

/// The responder's `BUSY` refusal of an initiator still writing its
/// closure (audit NET-02 follow-up): the `Close` frame, then the rest of
/// the closure drained unread -- nothing kept -- for at most
/// [`SCOPED_SESSION_BUSY_LINGER`], so the initiator, which reads only once
/// its last page is out, reaches the refusal and backs off by it, as
/// `sync::refuse_inbound_member_busy` lets a refused dialer do.
async fn refuse_busy(
    send: &mut ScopedSendStream,
    recv: &mut ScopedRecvStream,
    error: ScopedSessionError,
) -> ScopedSessionError {
    let error = abort(send, error).await;
    let _ = tokio::time::timeout(
        SCOPED_SESSION_BUSY_LINGER,
        tokio::io::copy(recv, &mut tokio::io::sink()),
    )
    .await;
    error
}

/// Writes this device's own closure as the contract packs it (audit
/// NET-02), every page within [`SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT`] and
/// all of them within one deadline: that timeout plus the closure's transfer
/// allowance, which `allowance` is granted first. A closure outside the
/// contract is refused before a page is written.
async fn write_authority_pages(
    send: &mut ScopedSendStream,
    commitment: &ManifestAuthorityCommitment,
    envelopes: &[GovernanceEnvelope],
    allowance: &AuthorityAllowance,
) -> Result<(), ScopedSessionError> {
    let pages = authority_pages(envelopes)?;
    allowance.grant(commitment.aggregate_closure_byte_count);
    let deadline = tokio::time::Instant::now()
        + SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT
        + room_scoped_authority_transfer_allowance(commitment.aggregate_closure_byte_count);
    let last_index = pages.len() - 1;
    for (index, page) in pages.into_iter().enumerate() {
        let page_index = u32::try_from(index)
            .map_err(|_| ScopedSessionError::Protocol("authority page index overflowed"))?;
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::AuthorityPage {
                commitment: commitment.clone(),
                envelopes: RoomScopedAuthorityEnvelopes::new(page.to_vec())?,
                page_index,
                last: index == last_index,
            },
        };
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err(ScopedSessionError::Frame(GenericFrameIoError::WriteTimeout));
        }
        write_body(
            send,
            &frame,
            left.min(SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT),
        )
        .await?;
    }
    Ok(())
}

/// Reads the peer's closure page by page, held to the contract by a
/// [`RoomScopedAuthorityAssembly`] (audit NET-02). The first page has
/// `first_page_timeout`; from it on, every page has
/// [`SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT`] and all of them one deadline:
/// that timeout plus the transfer allowance of the closure the first page
/// declares, which `allowance` is granted once the page is admitted.
///
/// Before keeping anything of the first page, the declared closure takes
/// its room in the app's authority reception budget
/// (`super::authority_budget`), waiting up to
/// [`AUTHORITY_BUDGET_WAIT`] for it, else refusing
/// [`ScopedSessionError::AuthorityBusy`]; `peer` is the transport peer the
/// budget charges. The returned reservation holds that room until dropped.
async fn read_authority_pages(
    recv: &mut ScopedRecvStream,
    first_page_timeout: Duration,
    allowance: &AuthorityAllowance,
    app: &Arc<HubApp>,
    peer: IrohEndpointId,
) -> Result<
    (
        ManifestAuthorityCommitment,
        Vec<GovernanceEnvelope>,
        AuthorityReservation,
    ),
    ScopedSessionError,
> {
    let mut assembly = RoomScopedAuthorityAssembly::new();
    let mut admitted: Option<(tokio::time::Instant, AuthorityReservation)> = None;
    loop {
        let wait = match &admitted {
            None => first_page_timeout,
            Some((deadline, _)) => {
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() {
                    return Err(ScopedSessionError::Frame(GenericFrameIoError::ReadTimeout));
                }
                left.min(SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT)
            }
        };
        let frame: RoomScopedFrame = read_expected(recv, wait).await?;
        let (commitment, envelopes, page_index, last) = match frame.kind {
            RoomScopedFrameKind::AuthorityPage {
                commitment,
                envelopes,
                page_index,
                last,
            } => (commitment, envelopes, page_index, last),
            // A refusal in place of a page -- the peer's `BUSY`, say -- is
            // the peer's close, not a stray frame: `read_expected` cannot
            // tell them apart here, as a `Close` is a `RoomScopedFrame` too.
            RoomScopedFrameKind::Close {
                code,
                retry_after_ms,
            } => {
                return Err(ScopedSessionError::ClosedByPeer {
                    code: code.reader_code().code(),
                    retry_after_ms,
                });
            }
            _ => {
                return Err(ScopedSessionError::Protocol(
                    "expected an authority-page frame",
                ));
            }
        };
        let declared_bytes = commitment.aggregate_closure_byte_count;
        let reservation = if admitted.is_some() {
            None
        } else {
            Some(
                app.scoped_room_runtime
                    .authority_reception()
                    .reserve(peer, u64::from(declared_bytes), AUTHORITY_BUDGET_WAIT)
                    .await
                    .ok_or(ScopedSessionError::AuthorityBusy {
                        retry_after_ms: AUTHORITY_BUSY_RETRY_AFTER_MS,
                    })?,
            )
        };
        let assembled = assembly.push_page(commitment, envelopes.into_inner(), page_index, last)?;
        if let Some(reservation) = reservation {
            allowance.grant(declared_bytes);
            let deadline = tokio::time::Instant::now()
                + SCOPED_SESSION_AUTHORITY_PAGE_TIMEOUT
                + room_scoped_authority_transfer_allowance(declared_bytes);
            admitted = Some((deadline, reservation));
        }
        if let Some((commitment, envelopes)) = assembled {
            let (_, reservation) = admitted.expect("set by the first page, admitted above");
            return Ok((commitment, envelopes, reservation));
        }
    }
}
