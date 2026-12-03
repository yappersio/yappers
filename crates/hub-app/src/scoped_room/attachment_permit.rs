//! Provider side of ADR 0055 plan slice S23c1, owner decision 21: decides
//! whether this device grants a scoped `ATTACHMENT` blob permit to a
//! connected peer, and reserves the one-use permit
//! (`hub_net::ScopedAttachmentPermitBook`) a grant promises. The requesting
//! side -- sending the request and awaiting the response -- is ADR 0055
//! plan slice S23c2a's own [`super::sync::ScopedSyncHandle::request_attachment_permit`]
//! and does not live here; fetching and pinning the blob itself is still
//! S23c2b and does not exist yet.
//!
//! [`ScopedRoomUseCases::resolve_scoped_attachment_permit`] is the single
//! source of truth for "would this device grant a permit for this origin to
//! this peer right now": [`super::sync`]'s inbound frame handler calls it
//! once (through [`ScopedRoomUseCases::grant_scoped_attachment_permit`],
//! which additionally reserves the permit on a grant) to answer a live
//! `AttachmentPermitRequest`, and `crate::content_serve`'s serve-time
//! interception calls it again, unchanged, through
//! [`ScopedRoomUseCases::revalidate_scoped_attachment_permit`] to check
//! nothing has changed in the up-to-15s window between reservation and the
//! Blob GET actually arriving. Neither caller re-implements any of the
//! four grant conditions itself. The two callers differ in one respect, ADR
//! 0055 plan slice S23c2a: the sync loop always has this device's own
//! `DeviceKeyBundle` to give the liveness condition (step 4) below, since
//! S23c2a threads it all the way down to here; `crate::content_serve` still
//! does not, and does not need to -- see
//! [`super::projection::ScopedRoomUseCases::channel_has_attachment_reference_visible_to`]'s
//! own "Key material" doc for exactly why that stays correct.
//!
//! Live grants and GET/transfer revalidation additionally require the
//! authenticated requester endpoint in its current account manifest. This
//! applies to ordinary members and same-account sibling devices alike;
//! a once-authenticated device cannot keep serving a reserved permit after
//! revocation. The read-only origin resolver below retains its four conditions.
//!
//! # The four grant conditions, in the order they are checked
//!
//! 1. `origin_operation_id` resolves, in this device's content index, to an
//!    `ATTACHMENT` publication stored with effect
//!    (`super::index::indexed_attachment`) -- otherwise
//!    [`RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT`].
//! 2. That publication's own writer scope is among
//!    [`super::sync::visible_scopes_for_peer`] for `peer_account_id` -- the
//!    exact predicate the sync loop already uses for every other frame this
//!    session serves -- otherwise
//!    [`RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE`]. P6-S1: decided
//!    for the one scope by [`super::sync::writer_lane_visible`], a governance
//!    check and one lane point read, never a walk of every channel's lanes.
//! 3. This device custodies the blob: a
//!    `hub_store::PhysicalBlobOwnerKind::ScopedAttachment` owner (or, for a
//!    downloaded copy, `ScopedAttachmentCopy`, test round 1, T38) exists for
//!    the origin's own content id -- otherwise
//!    [`RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED`].
//! 4. The attachment is still live:
//!    [`super::projection::ScopedRoomUseCases::channel_has_attachment_reference_visible_to`]
//!    finds at least one message in the origin's own channel that shows to
//!    the requester under its history entitlement, undeleted, and whose
//!    current revision still references it -- otherwise
//!    [`RoomScopedAttachmentPermitRefusal::NOT_LIVE`]. See that method's own
//!    doc for where it reads that from and what it costs.
//!
//! Resolving the origin (step 1) looks in *any* channel of this room, not
//! only the channels `peer_account_id` can see -- otherwise "unknown
//! anywhere" and "known, but in a channel this peer cannot see" would be
//! indistinguishable, collapsing steps 1 and 2 into one refusal reason. It
//! is one point read of the origin's content row, which names its lane and
//! channel (ADR 0055 plan slice S46f); nothing folds the channel's content.
//!
//! # Not held, a full permit book, or too many requests
//!
//! P6-S1: before anything is resolved, a session over its permit request rate
//! ([`PermitRequestBucket`]) and a request the permit book has no room for
//! ([`hub_net::ScopedAttachmentPermitBook::has_room`]) are answered `BUSY`.
//! Neither costs a resolve. The grant's order is: rate, book room, requester
//! endpoint active, resolve, reserve.
//!
//! A file not held here is refused `NOT_CUSTODIED`, and the requester asks
//! another holder. A full permit book is refused `BUSY`: this device holds
//! the file, so the requester asks it again later and other holders
//! meanwhile (`crate::scoped_attachment_fetch`'s swarm). A refusal for a file
//! not held here logs at debug, one for a full book at warn with the quota
//! that was full, and each counts on its own in
//! [`ScopedRoomUseCases::attachment_serve_stats`].

use std::sync::atomic::{AtomicU64, Ordering};

use hub_core::{
    channel_publication::ChannelPublicationKind,
    ids::{
        AccountId, CiphertextBlobHash, ContentId, IrohEndpointId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_session::{
        RoomScopedAttachmentPermitGrant, RoomScopedAttachmentPermitRefusal,
        RoomScopedAttachmentPermitResult,
    },
    space_blob_get::{SpaceBlobChunkRanges, SpaceBlobGetIntentV1},
};
use hub_crypto::{DeviceKeyBundle, derive_space_avatar_content_id};
use hub_net::{
    SCOPED_ATTACHMENT_PERMIT_TTL_MS, ScopedAttachmentPermitAuthority, ScopedAttachmentPermitError,
};
use hub_store::{MAX_PHYSICAL_BLOB_OWNERS, PhysicalBlobKey, PhysicalBlobOwnerKind};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, governance, index, member_profiles, sync,
};

/// One resolved permit decision (see this module's own doc for the four
/// conditions behind it). Never itself a wire type: both callers translate
/// it into whatever their own protocol needs -- a
/// [`RoomScopedAttachmentPermitResult`] for a fresh grant, a plain `bool`
/// match against an already-reserved permit's own recorded facts for a
/// serve-time revalidation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScopedAttachmentPermitOutcome {
    Granted {
        /// The origin's own channel, or `None` for the members-only Space
        /// avatar (ADR 0055 plan slice S24b, owner decision 22) -- see
        /// [`ScopedRoomUseCases::resolve_scoped_space_avatar_permit`]'s own
        /// doc.
        channel_id: Option<RoomChannelId>,
        content_id: ContentId,
        ciphertext_blob_hash: CiphertextBlobHash,
        ciphertext_bytes: u64,
    },
    Refused(RoomScopedAttachmentPermitRefusal),
}

/// How this device answered the live attachment permit requests its sessions
/// served since the app started, for diagnostics and the bot swarm's report.
/// A full permit book (`BUSY`) is told by the quota that was full (see the
/// module doc).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScopedAttachmentServeStats {
    /// Permits granted, an identical one still outstanding included.
    pub granted: u64,
    /// `NOT_CUSTODIED`: this device holds no copy of the file.
    pub not_held: u64,
    /// `BUSY`: the requesting endpoint's quota was full.
    pub endpoint_full: u64,
    /// `BUSY`: the requesting account's quota was full.
    pub account_full: u64,
    /// `BUSY`: the Space's quota was full.
    pub room_full: u64,
    /// `BUSY`: the whole book was full.
    pub global_full: u64,
    /// Every other refusal: no such attachment, no access, a message deleted,
    /// a revoked device.
    pub other_refusals: u64,
    /// `BUSY`: the requesting session was over its permit request rate.
    pub rate_limited: u64,
}

impl ScopedAttachmentServeStats {
    /// Refusals for a full permit book, whichever quota was full.
    #[must_use]
    pub const fn book_full(&self) -> u64 {
        self.endpoint_full
            .saturating_add(self.account_full)
            .saturating_add(self.room_full)
            .saturating_add(self.global_full)
    }
}

/// The counters behind [`ScopedAttachmentServeStats`], held by the registry.
#[derive(Default)]
pub(super) struct PermitAnswers {
    granted: AtomicU64,
    not_held: AtomicU64,
    /// By [`permit_quota`]'s index: endpoint, account, room, global.
    book_full: [AtomicU64; 4],
    other_refusals: AtomicU64,
    rate_limited: AtomicU64,
    /// Test-only: how many times a permit was resolved, grant or revalidation.
    #[cfg(test)]
    resolves: AtomicU64,
}

impl PermitAnswers {
    fn note(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

/// P6-S1: how many permit requests one session may send at once.
pub(super) const PERMIT_REQUEST_BURST: u32 = 32;
/// P6-S1: how many permit requests per second one session's budget regains.
pub(super) const PERMIT_REQUEST_RATE: u32 = 16;
/// The time one permit request of [`PERMIT_REQUEST_RATE`] takes to regain.
const PERMIT_REQUEST_REFILL: std::time::Duration =
    std::time::Duration::from_nanos(1_000_000_000 / PERMIT_REQUEST_RATE as u64);

/// P6-S1: one session's permit request budget, a token bucket of
/// [`PERMIT_REQUEST_BURST`] refilled at [`PERMIT_REQUEST_RATE`] a second. A
/// request over it is answered `BUSY` before anything is resolved or
/// reserved. A well-behaved fetcher paces itself below the rate, so it never
/// meets this.
#[derive(Debug)]
pub(super) struct PermitRequestBucket {
    tokens: u32,
    /// When the tokens were last brought up to date; `None` before the first request.
    at: Option<tokio::time::Instant>,
}

impl Default for PermitRequestBucket {
    fn default() -> Self {
        Self {
            tokens: PERMIT_REQUEST_BURST,
            at: None,
        }
    }
}

impl PermitRequestBucket {
    /// Takes one request from the budget at `now`; `false` when it is spent.
    pub(super) fn take(&mut self, now: tokio::time::Instant) -> bool {
        let at = self.at.get_or_insert(now);
        let elapsed = now.saturating_duration_since(*at);
        let regained = u32::try_from(elapsed.as_nanos() / PERMIT_REQUEST_REFILL.as_nanos())
            .unwrap_or(u32::MAX);
        if self.tokens.saturating_add(regained) >= PERMIT_REQUEST_BURST {
            self.tokens = PERMIT_REQUEST_BURST;
            *at = now;
        } else if regained > 0 {
            // The part of a refill not yet regained carries over.
            self.tokens += regained;
            *at += PERMIT_REQUEST_REFILL * regained;
        }
        if self.tokens == 0 {
            return false;
        }
        self.tokens -= 1;
        true
    }
}

impl ScopedRoomUseCases {
    /// Decides whether this device would grant a scoped attachment permit
    /// for `origin_operation_id` to `peer_account_id` right now -- see this
    /// module's own doc for the four conditions and their order. Read-only:
    /// never reserves anything, never touches the permit book. `Err` is
    /// reserved for a genuine local fault (a store error, a malformed
    /// locally-admitted publication); every ordinary "no" is a typed
    /// [`ScopedAttachmentPermitOutcome::Refused`], not an error.
    ///
    /// `local_device` (ADR 0055 plan slice S23c2a) is threaded straight
    /// through to step 4's own liveness check -- see
    /// [`super::projection::ScopedRoomUseCases::channel_has_attachment_reference_visible_to`]'s
    /// "Key material" doc for what each caller passes and why.
    pub(crate) fn resolve_scoped_attachment_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        origin_operation_id: RoomOperationId,
        local_device: Option<&DeviceKeyBundle>,
    ) -> Result<ScopedAttachmentPermitOutcome, ScopedRoomError> {
        let store = self.app.store();
        #[cfg(test)]
        PermitAnswers::note(
            &self
                .app
                .scoped_room_runtime
                .attachment_permit_answers()
                .resolves,
        );
        // P6-S1: one governance snapshot for every step below.
        let state = governance::state(&self.app, room_id)?;

        // Step 1: resolve the origin, room-wide (see the module doc for why
        // this cannot be narrowed to the peer's own visible channels yet):
        // one point read of its content row.
        let space_scope = authoring::space_scope(room_id);
        let Some(origin) = index::indexed_attachment(store, origin_operation_id)? else {
            // ADR 0055 plan slice S24b, owner decision 22: not an admitted
            // attachment origin at all -- try the Space avatar before
            // falling back to `NOT_AN_ATTACHMENT`.
            return self.resolve_scoped_space_avatar_permit(
                room_id,
                peer_account_id,
                origin_operation_id,
                space_scope,
                &state,
            );
        };
        let writer_scope = authoring::writer_scope(
            room_id,
            origin.channel_id,
            origin.account_id,
            origin.membership_operation_id,
        );
        let Some(operation) =
            authoring::find_scope_operation(store, writer_scope, origin_operation_id)?
        else {
            // Unreachable in practice: the content index keeps a row only
            // for an operation the store holds, in exactly this writer
            // scope -- kept total, matching this whole crate's convention,
            // rather than panicking on an invariant this call cannot itself
            // prove.
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT,
            ));
        };
        let publication =
            hub_core::channel_publication::decode_scoped_channel_publication(&operation)?;
        if publication.kind != ChannelPublicationKind::ATTACHMENT {
            // Also unreachable in practice, for the same reason as above;
            // the index files only this exact kind as an attachment.
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT,
            ));
        }
        let binding = &publication.commitment.binding;

        // Step 2: visibility of the origin's writer scope to the peer, exactly
        // `sync::visible_scopes_for_peer(..).contains(&writer_scope)` without
        // building that set: a governance check and one lane point read.
        if !sync::writer_lane_visible(
            store,
            &state,
            room_id,
            origin.channel_id,
            origin.account_id,
            origin.membership_operation_id,
            peer_account_id,
        )? {
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE,
            ));
        }

        // Step 3: custody, by exact content id -- never merely "some owner
        // of any kind shares this physical hash" (the looser proxy
        // `super::projection::ScopedRoomUseCases::scoped_attachment_blob_is_local`
        // uses for its own read-side availability display, where that
        // looseness is harmless; granting network access is not).
        let key = PhysicalBlobKey::from_bytes(*binding.ciphertext_blob_hash.as_bytes());
        let owners = self
            .app
            .store()
            .physical_blobs()
            .owners(key, MAX_PHYSICAL_BLOB_OWNERS)?;
        let custodied = owners.into_iter().any(|owner| {
            matches!(
                owner.kind,
                PhysicalBlobOwnerKind::ScopedAttachment(content_id)
                    | PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id)
                    | PhysicalBlobOwnerKind::ScopedAttachmentMirror(content_id)
                    if content_id == binding.content_id
            )
        });
        if !custodied {
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED,
            ));
        }

        // Step 4: liveness -- see that method's own doc for cost and key
        // material.
        let live = self.channel_has_attachment_reference_visible_to(
            &state,
            room_id,
            origin.channel_id,
            origin_operation_id,
            peer_account_id,
            local_device,
        )?;
        if !live {
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_LIVE,
            ));
        }

        Ok(ScopedAttachmentPermitOutcome::Granted {
            channel_id: Some(origin.channel_id),
            content_id: binding.content_id,
            ciphertext_blob_hash: binding.ciphertext_blob_hash,
            ciphertext_bytes: binding.ciphertext_bytes,
        })
    }

    /// ADR 0055 plan slice S24b, owner decision 22: the Space-avatar
    /// counterpart of steps 1-3 above, reached only once `origin_operation_id`
    /// has already failed to resolve to an admitted `ATTACHMENT` origin
    /// (step 1). The avatar has no writer scope, channel or liveness
    /// condition of its own -- it is never referenced by any message; its
    /// own admission into `SPACE_GOVERNANCE` *is* its liveness -- so this
    /// checks only visibility and custody, exactly owner decision 22's own
    /// text: "The provider checks that the peer sees the Space scope, that
    /// it holds the ciphertext and that the avatar is still current".
    ///
    /// - Not the Space's *current* avatar (cleared, replaced by a later
    ///   `SPACE_AVATAR_SET`, or `origin_operation_id` names no admitted
    ///   `SPACE_AVATAR_SET` at all): distinguishes a once-live, now-stale
    ///   avatar operation this device still knows about
    ///   ([`RoomScopedAttachmentPermitRefusal::NOT_LIVE`]) from an
    ///   `origin_operation_id` that was never an avatar operation to begin
    ///   with ([`RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT`]),
    ///   the same distinction `resolve_scoped_attachment_permit`'s own step
    ///   1 draws for an unresolved attachment origin.
    /// - Visible: `peer_account_id` must currently see `SPACE_GOVERNANCE`
    ///   itself, the same scope every current member already sees the
    ///   avatar's own content key through: by `sync::visible_scopes_for_peer`
    ///   that is exactly a member, of a deleted Space too (P6-S1 reads
    ///   `is_member` alone instead of building that set).
    /// - Custodied: this device must hold a
    ///   `hub_store::PhysicalBlobOwnerKind::ScopedAttachment` owner for the
    ///   avatar's own derived content id, exactly the attachment path's own
    ///   step 3.
    ///
    /// P-PRESENCE-SCALE section 3: an origin that names no avatar operation
    /// may name a member photo by its hash, served the same way
    /// (`member_profiles::member_photo_permit`): to a current member, for a
    /// photo a current member shows in the Space, while this device holds
    /// it.
    ///
    /// Soundboard (design 2.4): an origin that names neither may name a live
    /// Space sound, its `SPACE_SOUND_ADDED` operation
    /// (`super::space_sounds`'s `resolve_space_sound_permit`): to a current
    /// member while this device custodies the clip. A sound since removed is
    /// [`RoomScopedAttachmentPermitRefusal::NOT_LIVE`], as a replaced avatar
    /// is.
    fn resolve_scoped_space_avatar_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        origin_operation_id: RoomOperationId,
        space_scope: hub_core::room_scope::RoomScopeIdBody,
        state: &hub_room::GovernanceState,
    ) -> Result<ScopedAttachmentPermitOutcome, ScopedRoomError> {
        let Some(current) = state
            .space_avatar()
            .filter(|current| current.operation_id == origin_operation_id)
        else {
            // P-PRESENCE-SCALE section 3: a member photo, named by its hash.
            if let Some((content_id, photo)) = member_profiles::member_photo_permit(
                &self.app,
                room_id,
                peer_account_id,
                origin_operation_id,
                state,
            )? {
                return Ok(ScopedAttachmentPermitOutcome::Granted {
                    channel_id: None,
                    content_id,
                    ciphertext_blob_hash: photo.hash,
                    ciphertext_bytes: u64::from(photo.bytes),
                });
            }
            // A bot's command list, named by its hash (docs/design/bot-accounts.md).
            if let Some((content_id, commands)) = super::bot_commands::bot_commands_permit(
                &self.app,
                room_id,
                peer_account_id,
                origin_operation_id,
                state,
            )? {
                return Ok(ScopedAttachmentPermitOutcome::Granted {
                    channel_id: None,
                    content_id,
                    ciphertext_blob_hash: commands.hash,
                    ciphertext_bytes: u64::from(commands.bytes),
                });
            }
            // 2026-11-29 covers: the banner's or a channel cover's record.
            if let Some(outcome) =
                self.resolve_cover_permit(room_id, peer_account_id, origin_operation_id, state)?
            {
                return Ok(outcome);
            }
            if let Some(sound) = state.space_sound(origin_operation_id) {
                return self.resolve_space_sound_permit(room_id, peer_account_id, sound, state);
            }
            let stored = authoring::find_scope_operation(
                self.app.store(),
                space_scope,
                origin_operation_id,
            )?;
            let was_ever_live = stored
                .and_then(|operation| decode_room_scoped_control_action(&operation).ok())
                .is_some_and(|decoded| {
                    matches!(
                        decoded,
                        DecodedRoomScopedControlAction::SpaceAvatarSet(_)
                            | DecodedRoomScopedControlAction::SpaceSoundAdded(_)
                    )
                });
            let refusal = if was_ever_live {
                RoomScopedAttachmentPermitRefusal::NOT_LIVE
            } else {
                RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT
            };
            return Ok(ScopedAttachmentPermitOutcome::Refused(refusal));
        };

        if !state.is_member(peer_account_id) {
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE,
            ));
        }

        let content_id = derive_space_avatar_content_id(room_id, current.avatar.image.branding_id);
        let key = PhysicalBlobKey::from_bytes(*current.avatar.ciphertext_blob_hash.as_bytes());
        let owners = self
            .app
            .store()
            .physical_blobs()
            .owners(key, MAX_PHYSICAL_BLOB_OWNERS)?;
        let custodied = owners.into_iter().any(|owner| {
            matches!(
                owner.kind,
                PhysicalBlobOwnerKind::ScopedAttachment(owned_content_id)
                    | PhysicalBlobOwnerKind::ScopedAttachmentCopy(owned_content_id)
                    | PhysicalBlobOwnerKind::ScopedAttachmentMirror(owned_content_id)
                    if owned_content_id == content_id
            )
        });
        if !custodied {
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED,
            ));
        }

        Ok(ScopedAttachmentPermitOutcome::Granted {
            channel_id: None,
            content_id,
            ciphertext_blob_hash: current.avatar.ciphertext_blob_hash,
            ciphertext_bytes: current.avatar.ciphertext_bytes,
        })
    }

    /// [`Self::resolve_scoped_attachment_permit`], plus -- on a grant --
    /// reserving the one-use permit `peer_endpoint_id` must present to
    /// actually GET the blob (`crate::content_serve`'s scoped branch).
    /// `pub(super)`: [`super::sync`]'s inbound `AttachmentPermitRequest`
    /// handler is this method's only caller.
    ///
    /// The reserved intent names exactly the `chunk_ranges` the request
    /// carries: the requester plans its Blob GET before asking, and a download
    /// resumed after a partial one asks for the missing remainder alone, so a
    /// whole-blob intent would never match the GET
    /// ([`hub_net::ScopedAttachmentPermitBook::consume`] compares intents
    /// exactly, and stays that strict). The hash is always the origin's own,
    /// never one the request names.
    ///
    /// Neither a repeated request nor a full permit book ends the session
    /// (the session loop turns any `Err` here into its own end). A
    /// duplicate reservation means the identical permit is still
    /// outstanding, so the same grant is answered again. An exhausted quota
    /// (endpoint, account, room or global) answers
    /// [`RoomScopedAttachmentPermitRefusal::BUSY`]: this device holds the
    /// ciphertext but cannot serve it right now, so the requester asks it
    /// again later. Every other permit-book failure is a local fault and
    /// stays a hard [`ScopedRoomError`].
    ///
    /// `local_device` (ADR 0055 plan slice S23c2a): the sync loop's own
    /// device, always available here (unlike
    /// [`Self::revalidate_scoped_attachment_permit`]'s own caller) since
    /// this method's only caller is the live session itself, which now
    /// holds a shared `Arc<DeviceKeyBundle>` for its whole lifetime -- see
    /// `super::sync::spawn_scoped_sync`'s own doc.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn grant_scoped_attachment_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        peer_endpoint_id: IrohEndpointId,
        origin_operation_id: RoomOperationId,
        chunk_ranges: SpaceBlobChunkRanges,
        local_device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<RoomScopedAttachmentPermitResult, ScopedRoomError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::AttachmentServe);
        let answers = self.app.scoped_room_runtime.attachment_permit_answers();
        // P6-S1: a full book answers `BUSY` before anything is resolved.
        if let Err(error) = self.app.scoped_room_runtime.attachment_permits().has_room(
            peer_endpoint_id,
            peer_account_id,
            room_id,
            origin_operation_id,
            chunk_ranges.as_slice(),
            now_ms,
        ) {
            return self.answer_book_full(
                error,
                room_id,
                peer_account_id,
                peer_endpoint_id,
                origin_operation_id,
            );
        }
        // Membership is not enough: a device revoked after session authentication must
        // neither reserve nor consume a fresh attachment permit under its old endpoint.
        if !self.scoped_attachment_requester_endpoint_is_active(
            room_id,
            peer_account_id,
            peer_endpoint_id,
        )? {
            PermitAnswers::note(&answers.other_refusals);
            return Ok(RoomScopedAttachmentPermitResult::Refused(
                RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE,
            ));
        }
        let outcome = self.resolve_scoped_attachment_permit(
            room_id,
            peer_account_id,
            origin_operation_id,
            Some(local_device),
        )?;
        let (channel_id, content_id, ciphertext_blob_hash, ciphertext_bytes) = match outcome {
            ScopedAttachmentPermitOutcome::Refused(reason) => {
                if reason == RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED {
                    // A non-holder's normal answer: the requester asks the next holder.
                    PermitAnswers::note(&answers.not_held);
                    tracing::debug!(?room_id, peer = ?peer_account_id,
                        origin = ?origin_operation_id,
                        "scoped attachment permit refused: no copy held here");
                } else {
                    PermitAnswers::note(&answers.other_refusals);
                }
                return Ok(RoomScopedAttachmentPermitResult::Refused(reason));
            }
            ScopedAttachmentPermitOutcome::Granted {
                channel_id,
                content_id,
                ciphertext_blob_hash,
                ciphertext_bytes,
            } => (
                channel_id,
                content_id,
                ciphertext_blob_hash,
                ciphertext_bytes,
            ),
        };

        // `ciphertext_blob_hash` is nonzero by construction
        // (`resolve_scoped_attachment_permit` only ever returns a `Granted`
        // whose binding came from an admitted, successfully decoded
        // publication), and the wire frame this session decoded only ever
        // carries canonical ranges
        // (`RoomScopedFrameKind::validate_shape`), so the shape check inside
        // `new` cannot fail here; it still maps to the permit book's own
        // invalid-intent error rather than panicking on a peer's input.
        let intent = SpaceBlobGetIntentV1::new(ciphertext_blob_hash, chunk_ranges.into_inner())
            .map_err(|_| ScopedAttachmentPermitError::InvalidIntent)?;

        let authority = ScopedAttachmentPermitAuthority {
            requester_account_id: peer_account_id,
            requester_endpoint_id: peer_endpoint_id,
            room_id,
            channel_id,
            origin_operation_id,
            content_id,
            ciphertext_blob_hash,
            ciphertext_bytes,
        };
        let reserved = self.app.scoped_room_runtime.attachment_permits().reserve(
            peer_endpoint_id,
            intent,
            authority,
            now_ms,
            SCOPED_ATTACHMENT_PERMIT_TTL_MS,
        );
        match reserved {
            Ok(digest) => {
                PermitAnswers::note(&answers.granted);
                tracing::info!(?room_id, peer = ?peer_account_id, endpoint = ?peer_endpoint_id,
                    ?digest, origin = ?origin_operation_id, "scoped attachment permit reserved");
            }
            Err(ScopedAttachmentPermitError::Duplicate) => {
                // The identical permit (same endpoint, same exact intent) is
                // still outstanding and consumable: the grant it promised is
                // simply answered again.
                PermitAnswers::note(&answers.granted);
                tracing::debug!(?room_id, peer = ?peer_account_id, endpoint = ?peer_endpoint_id,
                    origin = ?origin_operation_id, "scoped attachment permit already reserved");
            }
            Err(error) => {
                return self.answer_book_full(
                    error,
                    room_id,
                    peer_account_id,
                    peer_endpoint_id,
                    origin_operation_id,
                );
            }
        }

        Ok(RoomScopedAttachmentPermitResult::Granted(
            RoomScopedAttachmentPermitGrant {
                content_id,
                ciphertext_blob_hash,
                ciphertext_bytes,
            },
        ))
    }

    /// A permit-book failure: an exhausted quota answers `BUSY`, counted by the
    /// quota that was full; any other failure is a local fault.
    fn answer_book_full(
        &self,
        error: ScopedAttachmentPermitError,
        room_id: RoomId,
        peer_account_id: AccountId,
        peer_endpoint_id: IrohEndpointId,
        origin_operation_id: RoomOperationId,
    ) -> Result<RoomScopedAttachmentPermitResult, ScopedRoomError> {
        let Some(quota) = permit_quota(error) else {
            return Err(error.into());
        };
        let answers = self.app.scoped_room_runtime.attachment_permit_answers();
        PermitAnswers::note(&answers.book_full[quota]);
        tracing::warn!(?room_id, peer = ?peer_account_id, endpoint = ?peer_endpoint_id,
            origin = ?origin_operation_id, ?error,
            "scoped attachment permit refused: permit book full");
        Ok(RoomScopedAttachmentPermitResult::Refused(
            RoomScopedAttachmentPermitRefusal::BUSY,
        ))
    }

    /// P6-S1: the answer to a permit request over its session's rate
    /// ([`PermitRequestBucket`]): `BUSY`, with nothing resolved or reserved.
    pub(super) fn refuse_attachment_permit_over_rate(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
    ) -> RoomScopedAttachmentPermitResult {
        PermitAnswers::note(
            &self
                .app
                .scoped_room_runtime
                .attachment_permit_answers()
                .rate_limited,
        );
        tracing::debug!(?room_id, peer = ?peer_account_id,
            "scoped attachment permit refused: request rate exceeded");
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::BUSY)
    }

    /// Test-only: how many times this device resolved a permit, grant or
    /// revalidation, since it started.
    #[cfg(test)]
    pub(super) fn attachment_permit_resolves(&self) -> u64 {
        self.app
            .scoped_room_runtime
            .attachment_permit_answers()
            .resolves
            .load(Ordering::Relaxed)
    }

    /// Re-decides [`Self::resolve_scoped_attachment_permit`] fresh against
    /// `authority` -- an already-consumed permit
    /// (`hub_net::ScopedAttachmentPermitBook::consume`) -- and requires the
    /// freshly resolved facts to match exactly what the permit recorded.
    /// `pub(crate)`: `crate::content_serve` (outside `scoped_room`) is this
    /// method's only caller, at serve time, to revalidate what a permit's
    /// own TTL window could have let change: requester device revocation,
    /// deletion/replacement, custody and current scope access.
    pub(crate) fn revalidate_scoped_attachment_permit(
        &self,
        authority: &ScopedAttachmentPermitAuthority,
    ) -> Result<bool, ScopedRoomError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::AttachmentServe);
        if !self.scoped_attachment_requester_endpoint_is_active(
            authority.room_id,
            authority.requester_account_id,
            authority.requester_endpoint_id,
        )? {
            return Ok(false);
        }
        // `None`: `crate::content_serve` has no device key to give -- see
        // `channel_has_attachment_reference_visible_to`'s own "Key material" doc
        // for why that stays correct here.
        let outcome = self.resolve_scoped_attachment_permit(
            authority.room_id,
            authority.requester_account_id,
            authority.origin_operation_id,
            None,
        )?;
        Ok(match outcome {
            ScopedAttachmentPermitOutcome::Granted {
                channel_id,
                content_id,
                ciphertext_blob_hash,
                ciphertext_bytes,
            } => {
                channel_id == authority.channel_id
                    && content_id == authority.content_id
                    && ciphertext_blob_hash == authority.ciphertext_blob_hash
                    && ciphertext_bytes == authority.ciphertext_bytes
            }
            ScopedAttachmentPermitOutcome::Refused(reason) => {
                tracing::warn!(room = ?authority.room_id, origin = ?authority.origin_operation_id,
                    ?reason, "scoped attachment permit authority was refused on revalidation");
                false
            }
        })
    }

    /// How this device answered the live attachment permit requests its
    /// sessions served since the app started (see the module doc).
    pub fn attachment_serve_stats(&self) -> ScopedAttachmentServeStats {
        let answers = self.app.scoped_room_runtime.attachment_permit_answers();
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        ScopedAttachmentServeStats {
            granted: read(&answers.granted),
            not_held: read(&answers.not_held),
            endpoint_full: read(&answers.book_full[0]),
            account_full: read(&answers.book_full[1]),
            room_full: read(&answers.book_full[2]),
            global_full: read(&answers.book_full[3]),
            other_refusals: read(&answers.other_refusals),
            rate_limited: read(&answers.rate_limited),
        }
    }

    fn scoped_attachment_requester_endpoint_is_active(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        endpoint_id: IrohEndpointId,
    ) -> Result<bool, ScopedRoomError> {
        match self.resolve_authority(room_id, account_id) {
            Ok(authority) => Ok(authority
                .current_manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|device| device.iroh_endpoint_id == endpoint_id)),
            Err(ScopedRoomError::AuthorityUnavailable { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// An exhausted permit-book quota -- a full book, answered with a typed
/// refusal (see [`ScopedRoomUseCases::grant_scoped_attachment_permit`]) -- as
/// its index in [`PermitAnswers`]'s `book_full`: endpoint, account, room,
/// global.
const fn permit_quota(error: ScopedAttachmentPermitError) -> Option<usize> {
    match error {
        ScopedAttachmentPermitError::EndpointQuota => Some(0),
        ScopedAttachmentPermitError::AccountQuota => Some(1),
        ScopedAttachmentPermitError::RoomQuota => Some(2),
        ScopedAttachmentPermitError::GlobalQuota => Some(3),
        _ => None,
    }
}
