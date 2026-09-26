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
//! [`super::projection::ScopedRoomUseCases::channel_has_live_attachment_reference`]'s
//! own "Key material" doc for exactly why that stays correct.
//!
//! # The four grant conditions, in the order they are checked
//!
//! 1. `origin_operation_id` resolves, on this device's own locally admitted
//!    state, to an admitted `ATTACHMENT` publication
//!    (`hub_room::ScopedSpaceState::attachment_origin`) -- otherwise
//!    [`RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT`].
//! 2. That publication's own writer scope is among
//!    [`super::sync::visible_scopes_for_peer`] for `peer_account_id` -- the
//!    exact predicate the sync loop already uses for every other frame this
//!    session serves, reused here rather than restated -- otherwise
//!    [`RoomScopedAttachmentPermitRefusal::SCOPE_NOT_VISIBLE`].
//! 3. This device custodies the blob: a
//!    `hub_store::PhysicalBlobOwnerKind::ScopedAttachment` owner exists for
//!    the origin's own content id -- otherwise
//!    [`RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED`].
//! 4. The attachment is still live:
//!    [`super::projection::ScopedRoomUseCases::channel_has_live_attachment_reference`]
//!    finds at least one currently admitted, non-deleted message in the
//!    origin's own channel that still references it -- otherwise
//!    [`RoomScopedAttachmentPermitRefusal::NOT_LIVE`]. See that method's own
//!    doc for exactly how it decrypts and what it costs.
//!
//! Resolving the origin (step 1) looks in *any* channel of this room, not
//! only the channels `peer_account_id` can see -- otherwise "unknown
//! anywhere" and "known, but in a channel this peer cannot see" would be
//! indistinguishable, collapsing steps 1 and 2 into one refusal reason. It
//! finds the origin by one point read per writer lane this store holds
//! (ADR 0055 plan slice S42c's fix), then folds only that lane's channel:
//! its content fold, the one every read and authoring in it shares a cache
//! entry with. A fold of the whole room would pass the reducer's operation
//! ceiling (`hub_room::MAX_SCOPED_SPACE_OPERATIONS`) long before any one
//! channel does. A channel whose own fold passes it cannot prove the
//! attachment live, so the permit is refused
//! ([`RoomScopedAttachmentPermitRefusal::NOT_LIVE`]) rather than failing,
//! and the session carrying the request goes on.

use hub_core::{
    channel_publication::ChannelPublicationKind,
    ids::{
        AccountId, CiphertextBlobHash, ContentId, IrohEndpointId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_session::{
        RoomScopedAttachmentPermitGrant, RoomScopedAttachmentPermitRefusal,
        RoomScopedAttachmentPermitResult,
    },
    space_blob_get::{SpaceBlobChunkRange, SpaceBlobGetIntentV1},
};
use hub_crypto::{DeviceKeyBundle, derive_space_avatar_content_id};
use hub_net::{SCOPED_ATTACHMENT_PERMIT_TTL_MS, ScopedAttachmentPermitAuthority};
use hub_store::{MAX_PHYSICAL_BLOB_OWNERS, PhysicalBlobKey, PhysicalBlobOwnerKind};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, sync};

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
    /// [`super::projection::ScopedRoomUseCases::channel_has_live_attachment_reference`]'s
    /// "Key material" doc for what each caller passes and why.
    pub(crate) fn resolve_scoped_attachment_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        origin_operation_id: RoomOperationId,
        local_device: Option<&DeviceKeyBundle>,
    ) -> Result<ScopedAttachmentPermitOutcome, ScopedRoomError> {
        let store = self.app.store();

        // Step 1: resolve the origin, room-wide (see the module doc for why
        // this cannot be narrowed to the peer's own visible channels yet):
        // the lane that holds it, then its channel's content fold.
        let space_scope = authoring::space_scope(room_id);
        let mut held_in = None;
        for scope in store.room_scoped_known_scopes(room_id)? {
            if scope.kind != RoomScopeKind::WRITER_LANE {
                continue;
            }
            let scope_id = derive_room_scope_id(&scope)?;
            if store
                .room_scoped_durable_operation(scope_id, origin_operation_id)?
                .is_some()
            {
                held_in = scope.channel_id;
                break;
            }
        }
        let origin = match held_in {
            Some(channel_id) => {
                match authoring::fetch_channel_content_state(&self.app, room_id, channel_id) {
                    Ok(state) => state.attachment_origin(origin_operation_id),
                    Err(ScopedRoomError::ScopedSpace(_)) => {
                        return Ok(ScopedAttachmentPermitOutcome::Refused(
                            RoomScopedAttachmentPermitRefusal::NOT_LIVE,
                        ));
                    }
                    Err(error) => return Err(error),
                }
            }
            None => None,
        };
        let Some(origin) = origin else {
            // ADR 0055 plan slice S24b, owner decision 22: not an admitted
            // attachment origin at all -- try the Space avatar before
            // falling back to `NOT_AN_ATTACHMENT`.
            let state = authoring::fetch_state(&self.app, room_id, &[space_scope])?;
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
            // Unreachable in practice: `state.attachment_origin` only ever
            // records an id the same fold's own scopes already admitted an
            // `ATTACHMENT` publication for, at exactly this writer scope --
            // kept total, matching this whole crate's convention, rather
            // than panicking on an invariant this call cannot itself prove.
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT,
            ));
        };
        let publication =
            hub_core::channel_publication::decode_scoped_channel_publication(&operation)?;
        if publication.kind != ChannelPublicationKind::ATTACHMENT {
            // Also unreachable in practice, for the same reason as above;
            // `attachment_origin` is recorded only for this exact kind.
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT,
            ));
        }
        let binding = &publication.commitment.binding;

        // Step 2: visibility, the sync loop's own predicate, reused.
        let visible = sync::visible_scopes_for_peer(&self.app, room_id, peer_account_id)?;
        if !visible.contains(&writer_scope) {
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
                    if content_id == binding.content_id
            )
        });
        if !custodied {
            return Ok(ScopedAttachmentPermitOutcome::Refused(
                RoomScopedAttachmentPermitRefusal::NOT_CUSTODIED,
            ));
        }

        // Step 4: liveness -- see that method's own doc for cost and key
        // material. A channel past the operation ceiling cannot prove it.
        let live = match self.channel_has_live_attachment_reference(
            room_id,
            origin.channel_id,
            origin_operation_id,
            local_device,
        ) {
            Ok(live) => live,
            Err(ScopedRoomError::ScopedSpace(_)) => false,
            Err(error) => return Err(error),
        };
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
    ///   itself (`sync::visible_scopes_for_peer`), the same scope every
    ///   current member and unresolved invitee already sees the avatar's own
    ///   content key through.
    /// - Custodied: this device must hold a
    ///   `hub_store::PhysicalBlobOwnerKind::ScopedAttachment` owner for the
    ///   avatar's own derived content id, exactly the attachment path's own
    ///   step 3.
    fn resolve_scoped_space_avatar_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        origin_operation_id: RoomOperationId,
        space_scope: hub_core::room_scope::RoomScopeIdBody,
        state: &hub_room::ScopedSpaceState,
    ) -> Result<ScopedAttachmentPermitOutcome, ScopedRoomError> {
        let Some(current) = state
            .space_avatar()
            .filter(|current| current.operation_id == origin_operation_id)
        else {
            let stored = authoring::find_scope_operation(
                self.app.store(),
                space_scope,
                origin_operation_id,
            )?;
            let was_ever_an_avatar_set = stored
                .and_then(|operation| decode_room_scoped_control_action(&operation).ok())
                .is_some_and(|decoded| {
                    matches!(decoded, DecodedRoomScopedControlAction::SpaceAvatarSet(_))
                });
            let refusal = if was_ever_an_avatar_set {
                RoomScopedAttachmentPermitRefusal::NOT_LIVE
            } else {
                RoomScopedAttachmentPermitRefusal::NOT_AN_ATTACHMENT
            };
            return Ok(ScopedAttachmentPermitOutcome::Refused(refusal));
        };

        let visible = sync::visible_scopes_for_peer(&self.app, room_id, peer_account_id)?;
        if !visible.contains(&space_scope) {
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
    /// The reserved intent always names the *whole* blob (one chunk range
    /// covering byte 0 through the end): this slice never negotiates a
    /// partial range, so there is nothing for a requester to choose and
    /// nothing this device needs the request itself to carry beyond the
    /// origin id.
    ///
    /// A permit-book failure (a duplicate reservation, an exhausted quota)
    /// propagates as a hard [`ScopedRoomError`] rather than a typed wire
    /// refusal: both are rare, protective conditions, never a normal
    /// per-request outcome a typed refusal should have to model.
    ///
    /// `local_device` (ADR 0055 plan slice S23c2a): the sync loop's own
    /// device, always available here (unlike
    /// [`Self::revalidate_scoped_attachment_permit`]'s own caller) since
    /// this method's only caller is the live session itself, which now
    /// holds a shared `Arc<DeviceKeyBundle>` for its whole lifetime -- see
    /// `super::sync::spawn_scoped_sync`'s own doc.
    pub(super) fn grant_scoped_attachment_permit(
        &self,
        room_id: RoomId,
        peer_account_id: AccountId,
        peer_endpoint_id: IrohEndpointId,
        origin_operation_id: RoomOperationId,
        local_device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<RoomScopedAttachmentPermitResult, ScopedRoomError> {
        let outcome = self.resolve_scoped_attachment_permit(
            room_id,
            peer_account_id,
            origin_operation_id,
            Some(local_device),
        )?;
        let (channel_id, content_id, ciphertext_blob_hash, ciphertext_bytes) = match outcome {
            ScopedAttachmentPermitOutcome::Refused(reason) => {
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

        // The whole-blob range `SpaceBlobChunkRange::new(0, None)` never
        // fails its own shape check (an unbounded final interval is always
        // valid), and `ciphertext_blob_hash` is nonzero by construction
        // (`resolve_scoped_attachment_permit` only ever returns a `Granted`
        // whose binding came from an admitted, successfully decoded
        // publication) -- both `.expect` calls below document a provable
        // invariant, not a real error path.
        let intent = SpaceBlobGetIntentV1::new(
            ciphertext_blob_hash,
            vec![
                SpaceBlobChunkRange::new(0, None)
                    .expect("an unbounded final chunk range is always well-shaped"),
            ],
        )
        .expect("a granted origin's own ciphertext hash is always nonzero");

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
        self.app.scoped_room_runtime.attachment_permits().reserve(
            peer_endpoint_id,
            intent,
            authority,
            now_ms,
            SCOPED_ATTACHMENT_PERMIT_TTL_MS,
        )?;

        Ok(RoomScopedAttachmentPermitResult::Granted(
            RoomScopedAttachmentPermitGrant {
                content_id,
                ciphertext_blob_hash,
                ciphertext_bytes,
            },
        ))
    }

    /// Re-decides [`Self::resolve_scoped_attachment_permit`] fresh against
    /// `authority` -- an already-consumed permit
    /// (`hub_net::ScopedAttachmentPermitBook::consume`) -- and requires the
    /// freshly resolved facts to match exactly what the permit recorded.
    /// `pub(crate)`: `crate::content_serve` (outside `scoped_room`) is this
    /// method's only caller, at serve time, to revalidate what a permit's
    /// own TTL window could have let change -- deletion and lost channel
    /// access are exactly the two facts a fresh call to
    /// [`Self::resolve_scoped_attachment_permit`] re-checks from scratch.
    pub(crate) fn revalidate_scoped_attachment_permit(
        &self,
        authority: &ScopedAttachmentPermitAuthority,
    ) -> Result<bool, ScopedRoomError> {
        // `None`: `crate::content_serve` has no device key to give -- see
        // `channel_has_live_attachment_reference`'s own "Key material" doc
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
            ScopedAttachmentPermitOutcome::Refused(_) => false,
        })
    }
}
