//! Recipient-side scoped attachment ciphertext fetch (ADR 0055 plan slice
//! S23c2b, owner decision 21): the piece S23c1/S23c2a left missing --
//! nothing before this module ever GETs a scoped `ATTACHMENT` blob, stores
//! it or tells the local projection about it. [`fetch_scoped_attachment_ciphertext`]
//! downloads exactly one attachment a member has not fetched yet, turning
//! [`crate::ScopedAttachmentState::NotDownloaded`] into
//! [`crate::ScopedAttachmentState::Available`] the next time the projection
//! is read.
//!
//! Reached through [`crate::AccountNetworkRuntime::fetch_scoped_attachment`]
//! -- the layer that already owns the three things this needs: the account's
//! own [`hub_net::IrohEndpoint`], its content blob store
//! (`crate::AccountContentRuntimeConfig::blobs`), and its
//! [`crate::scoped_room::ScopedRoomSessionRuntime`]. This module's own
//! entry point is `pub(crate)`, not `pub`: unlike the legacy
//! `crate::space_attachment_fetch::fetch_space_attachment_ciphertext` (which
//! any caller can invoke directly, taking every piece as a parameter), this
//! one's per-content-id concurrency guard ([`ScopedAttachmentFetchGuards`],
//! see its own doc) only actually protects callers that share one instance
//! of it -- exactly the guard `AccountNetworkRuntime` holds for its whole
//! lifetime -- so the only sanctioned way in is through that runtime's own
//! method.
//!
//! # The reference is the authority, not the peer
//!
//! [`resolve_not_downloaded_reference`] is the first thing every fetch does,
//! and it never trusts the network for it: it resolves `create_operation_id`'s
//! current view through [`crate::ScopedRoomUseCases::scoped_message_view`]
//! (the same decrypted-payload projection [`crate::ScopedRoomUseCases::messages`]
//! itself builds from), finds `origin_operation_id` among that message's own
//! claimed [`crate::ScopedMessageAttachmentReference`]s, and requires its
//! resolved [`crate::ScopedAttachmentState`] to be exactly `NotDownloaded`.
//! Every other outcome -- the message not yet known, deleted, its content
//! not yet resolvable, the reference simply absent, or the attachment
//! already `Available`/`Pending`/`Invalid` -- is refused before this module
//! ever asks a peer for anything (see [`ScopedAttachmentFetchError`]'s own
//! variants). The resolved reference's own `content_id`/`ciphertext_blob_hash`/
//! `ciphertext_bytes` are then the *only* values this module ever downloads
//! against or verifies a GET's completion by -- never a peer's own grant,
//! which [`fetch_from_a_connected_peer`] cross-checks against this exact
//! reference and refuses outright, before any Blob GET, the moment it
//! disagrees (see [`ScopedAttachmentTransferError::GrantMismatch`]).
//!
//! # Trying every connected peer
//!
//! [`fetch_from_a_connected_peer`] lists this account's currently live
//! scoped sessions in the attachment's own room
//! ([`crate::scoped_room::ScopedRoomSessionRuntime::connected_peers`]) and
//! asks each in turn
//! ([`crate::scoped_room::ScopedRoomSessionRuntime::request_attachment_permit`])
//! until one grants a permit whose own claims agree with the local
//! reference and then actually delivers a verified transfer. A peer that
//! refuses, cannot be reached, or grants a permit this device cannot
//! redeem is simply the next peer to try; only once every connected peer is
//! exhausted does this return a typed [`ScopedAttachmentFetchError`] saying
//! which of three things happened: no peer was connected at all
//! ([`ScopedAttachmentFetchError::NoConnectedPeer`]), every peer's own
//! permit request failed or was refused and no transfer was ever attempted
//! ([`ScopedAttachmentFetchError::EveryPeerRefused`], carrying the *last*
//! such failure), or at least one peer granted a permit but every resulting
//! transfer attempt failed
//! ([`ScopedAttachmentFetchError::EveryTransferFailed`], carrying the last
//! [`ScopedAttachmentTransferError`]).
//!
//! # The GET itself: reused machinery, not a new transfer path
//!
//! [`attempt_scoped_attachment_transfer`] never speaks a bespoke protocol:
//! it calls the exact same [`hub_net::FilesystemBlobStore::prepare_space_blob_fetch`]/
//! [`hub_net::FilesystemBlobStore::execute_space_blob_fetch`] pair the
//! legacy Space attachment path already uses
//! (`crate::space_attachment_fetch::fetch_space_attachment_ciphertext`),
//! which already verify the downloaded bytes' BLAKE3 stream and exact size
//! against whatever hash/size this call passes in -- always the local
//! reference's own, never a peer's claim (see above). If the blob is
//! already locally complete (a rare edge -- this device once held it but
//! lost only its durable custody row, or an unrelated path already pulled
//! the identical ciphertext), `prepare_space_blob_fetch` reports that
//! without ever touching the network, and this module installs custody for
//! it with no peer involved at all -- [`crate::ScopedAttachmentFetchOutcome::provider_account_id`]
//! is `None` exactly then.
//!
//! **Addressing, and what iroh actually does with a bare endpoint id.** A
//! granted permit only ever names the provider's endpoint id
//! ([`crate::ScopedAttachmentPermitGrant::provider_endpoint_id`]), so the
//! Blob GET dials [`hub_net::endpoint_addr_from_device_route`] with no route
//! hint, exactly `crate::scoped_room::session_runtime`'s own outbound scoped-
//! session dial already does for the identical reason (this slice has no
//! address book of its own to consult). That bare address is unresolvable in
//! `EndpointMode::LocalOnly` *from a cold start* -- that mode binds
//! `presets::Minimal`, wired up with no discovery service at all, per
//! `crate::scoped_room::real_iroh_tests`'s own module doc. But the requester
//! reaches this module only after a *live* scoped session with that exact
//! peer already exists (`connected_peers`/`request_attachment_permit` both
//! require one) -- and Iroh's own per-remote path state
//! (`iroh::Endpoint`'s internal `RemoteStateActor`/`RemotePathState`, read
//! directly from the vendored `iroh` 1.1.0 source since this is not a
//! `hub-net`-documented guarantee: `socket/remote_map/remote_state.rs`'s
//! `handle_msg_resolve_remote`, `socket/remote_map/remote_state/path_state.rs`'s
//! `resolve_remote`) is keyed *only* by the remote's endpoint id, shared
//! across every ALPN and every connection to that same id on one `Endpoint`.
//! Once any connection to a remote -- the scoped session's own, on
//! `hub_core::ALPN_ROOM_SCOPED_SESSION` -- has been established, that
//! remote's path set is non-empty, and `resolve_remote` for a *second*
//! dial to the same bare id, on a *different* ALPN
//! ([`iroh_blobs::ALPN`]), returns immediately from that already-known path
//! with no discovery involved at all. So: **iroh does reuse a live
//! connection's own known paths across ALPNs, keyed by endpoint id alone**,
//! and that is exactly why a bare-id dial for the Blob GET works here even
//! in `LocalOnly` -- no separate address needs to be derived from the
//! session link; the link having been established at all already left
//! behind everything a same-process, same-remote-id second dial needs.
//!
//! # Custody: install, then own -- and unwind only the pin on failure
//!
//! [`install_scoped_attachment_custody`] mirrors exactly how this crate's
//! own `scoped_room::attachment_authoring` installs custody for an
//! attachment this device *authors*: a durable
//! [`hub_net::ScopedAttachmentPin`] (`FilesystemBlobStore::install_verified_scoped_attachment_pin`,
//! new in this slice, the fetch-side sibling of the legacy path's
//! `install_verified_space_attachment_pin`) plus a durable
//! `hub_store::PhysicalBlobOwnerKind::ScopedAttachment(content_id)` owner
//! row -- the exact row [`crate::ScopedAttachmentState`]'s own resolution
//! (`scoped_attachment_blob_is_local`) already reads to decide `Available`
//! versus `NotDownloaded`, so nothing else needs to change for the
//! projection to flip once this commits. `add_owner` is idempotent for the
//! identical owner (`hub_store::transaction::add_owner_in_write` returns
//! `PhysicalBlobApply::Duplicate` rather than erroring), so only the *pin*
//! install can ever leave something to unwind: if recording ownership fails
//! after a fresh pin was just inserted, this removes that exact pin
//! (`FilesystemBlobStore::remove_scoped_attachment_pin_if_hash`, also new in
//! this slice) before returning the error, the same "install, then unpin
//! alone on a later failure" shape
//! `crate::space_attachment_fetch::promote_ciphertext` already uses.
//!
//! # Concurrency: one fetch per content id at a time
//!
//! See [`ScopedAttachmentFetchGuards`]'s own doc for the full shape: a
//! per-[`hub_core::ids::ContentId`] async mutex, held for one call's entire
//! duration, that a second concurrent call for the identical attachment
//! waits on rather than races -- the guard that keeps two fetches from both
//! downloading and both trying to own the same blob at once. Cheap for the
//! overwhelmingly common case (every other content id proceeds
//! unblocked) and self-cleaning (an entry is dropped from the registry the
//! moment nothing references it any more).
//!
//! # Waking the projection
//!
//! [`wake_projection`] publishes the same [`crate::StateInvalidationScope::Space`]/
//! [`crate::StateInvalidationScope::SpaceChannel`] pair ADR 0055 plan slice
//! S18 already publishes for an ordinary channel write (see
//! `crate::scoped_room::ScopedRoomUseCases::commit_one`'s own doc), so a
//! desktop's already-wired invalidation subscription re-reads the channel
//! the moment custody lands -- best-effort, exactly like every other
//! `publish_state_invalidation` call site in this crate: a discarded error
//! here must never turn an otherwise-successful fetch into a reported
//! failure.

use std::{collections::HashMap, sync::Arc};

use hub_core::ids::{
    AccountId, CiphertextBlobHash, ContentId, IrohEndpointId, RoomChannelId, RoomId,
    RoomOperationId,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    BlobStoreError, EndpointHintError, FilesystemBlobStore, IrohEndpoint, ScopedAttachmentPin,
    SpaceAttachmentPinInstall, SpaceBlobFetchPreparation, VerifiedSpaceBlobDownload,
    endpoint_addr_from_device_route,
};
use hub_store::{
    PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobStoreError,
};

use crate::{
    HubApp, ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError, ScopedAttachmentState,
    ScopedMessageAttachmentReference, ScopedMessageContent, ScopedProjectionError,
    StateInvalidationScope, scoped_room::ScopedRoomSessionRuntime,
};

/// Result of a successful [`fetch_scoped_attachment_ciphertext`]: the exact
/// identity the downloaded (or already-local) ciphertext is now custodied
/// under, and which peer -- if any -- actually served it.
/// `provider_account_id` is `None` only when the blob turned out to be
/// locally complete already, with no Blob GET and no peer involved at all
/// (see this module's own doc on that edge case); otherwise it names
/// whichever connected peer's permit and transfer this call actually used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentFetchOutcome {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub origin_operation_id: RoomOperationId,
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub provider_account_id: Option<AccountId>,
}

/// Every way [`fetch_scoped_attachment_ciphertext`] can end without a
/// verified, custodied attachment. See this module's own doc for the shape
/// behind each group of variants.
#[derive(Debug, thiserror::Error)]
pub enum ScopedAttachmentFetchError {
    /// This account's content runtime is not active (`AccountNetworkRuntime`
    /// was started with no [`crate::AccountContentRuntimeConfig`]), so it
    /// holds no blob store to fetch into at all.
    #[error("this account's content runtime is not active")]
    ContentUnavailable,
    /// Wraps [`crate::ScopedRoomError`] as well as this crate's own
    /// projection-specific refusals (channel access, a store fault) --
    /// [`crate::ScopedRoomUseCases::scoped_message_view`]'s own return type
    /// already folds both into this one error.
    #[error(transparent)]
    Projection(#[from] ScopedProjectionError),
    /// [`crate::ScopedRoomUseCases::scoped_message_view`] holds no admitted
    /// `MESSAGE_CREATED` with this id in this channel at all -- a stale,
    /// foreign or mistyped id, or one this device has simply not synced
    /// yet.
    #[error("no admitted message with this create operation id is known locally in this channel")]
    MessageNotFound,
    /// The referencing message carries an admitted tombstone. Checked
    /// *before* this device's own local availability, never after: a
    /// device that already downloaded this exact attachment before the
    /// delete landed still gets this refusal on a later fetch attempt for
    /// the same reference, not [`Self::AlreadyAvailable`] -- deletion wins
    /// over "already have it", matching ADR 0055's own text that a
    /// tombstone "disables the message's references."
    #[error("the message that references this attachment has been deleted")]
    MessageDeleted,
    /// The referencing message's own content is not yet resolvable at all
    /// (its channel object has not arrived, this device's own channel epoch
    /// key is not yet available, or the decrypted bytes do not even decode
    /// as a well-formed payload) -- see
    /// [`crate::ScopedMessageContent::KeyPending`]/[`crate::ScopedMessageContent::ContentPending`]/
    /// [`crate::ScopedMessageContent::Malformed`]. Every one of these may
    /// become resolvable later (except `Malformed`, which never will); a
    /// caller that still wants this attachment simply asks again once the
    /// message itself resolves.
    #[error("the referencing message's own content is not yet locally resolvable")]
    ReferenceUnresolved,
    /// The referencing message's current, resolved content does not name
    /// `origin_operation_id` among its own attachment references at all --
    /// a stale caller-supplied id, or one an intervening edit removed.
    #[error("the referencing message's current content does not name this attachment origin")]
    AttachmentNotReferenced,
    /// [`crate::ScopedAttachmentState::Available`]: this device already
    /// holds this attachment's ciphertext locally. Not an error a caller
    /// should ever normally hit -- the projection already reports this --
    /// but resolved fresh rather than trusted from an earlier read, so a
    /// caller racing itself (or another local caller) sees the true current
    /// state.
    #[error("this attachment is already available locally")]
    AlreadyAvailable,
    /// [`crate::ScopedAttachmentState::Pending`]: no origin matching this
    /// reference has synced to this device yet, so there is nothing to
    /// verify a download against.
    #[error("this attachment's origin has not synced to this device yet")]
    AttachmentPending,
    /// [`crate::ScopedAttachmentState::Invalid`]: the reference resolves to
    /// something this device has admitted, but not to a usable `ATTACHMENT`
    /// origin in this channel. Terminal -- retrying never helps.
    #[error("this attachment's reference does not resolve to a usable origin")]
    AttachmentInvalid,
    /// This account holds no live scoped session with any peer in this
    /// room at all ([`ScopedRoomSessionRuntime::connected_peers`] returned
    /// empty), and the blob was not already locally complete either.
    #[error("this account holds no live scoped session with any peer in this room")]
    NoConnectedPeer,
    /// Every connected peer was tried and none ever granted a redeemable
    /// permit: each either refused outright (carrying the provider's own
    /// typed reason) or the request itself failed locally (timed out, hit
    /// this session's own outstanding-request bound, or the session ended
    /// mid-request) -- see [`ScopedAttachmentPermitRequestError`]'s own
    /// variants. Carries whichever such failure happened *last*; no
    /// transfer was ever attempted.
    #[error("every connected peer's attachment permit request failed: {0}")]
    EveryPeerRefused(ScopedAttachmentPermitRequestError),
    /// At least one connected peer granted a permit, but every resulting
    /// transfer attempt -- including one refused locally for disagreeing
    /// with the local reference, see
    /// [`ScopedAttachmentTransferError::GrantMismatch`] -- failed. Carries
    /// whichever transfer failure happened last.
    #[error("every peer that granted a permit failed to deliver a verified transfer: {0}")]
    EveryTransferFailed(ScopedAttachmentTransferError),
    #[error(transparent)]
    BlobStore(#[from] BlobStoreError),
    #[error(transparent)]
    PhysicalBlob(#[from] PhysicalBlobStoreError),
    /// The local system clock is unavailable or out of range, needed only
    /// to timestamp the durable custody row this fetch installs.
    #[error("the local system clock is unavailable")]
    ClockUnavailable,
}

/// Why one connected peer's own attachment transfer attempt failed, after
/// that peer already granted a permit -- see this module's own "Trying
/// every connected peer" doc. Never itself a reason to stop trying other
/// peers; [`ScopedAttachmentFetchError::EveryTransferFailed`] only surfaces
/// this as the *last* one, once every peer is exhausted.
#[derive(Debug, thiserror::Error)]
pub enum ScopedAttachmentTransferError {
    /// The provider's own granted permit named a different content id,
    /// ciphertext hash or ciphertext byte count than the local reference
    /// this fetch is resolving against -- refused before any Blob GET, per
    /// this module's own "The reference is the authority, not the peer"
    /// doc. A lying or confused peer, never a reason to trust anything it
    /// might send next.
    #[error(
        "the provider's granted permit disagreed with the local reference's own content id, \
         ciphertext hash or size"
    )]
    GrantMismatch,
    #[error(transparent)]
    Endpoint(#[from] EndpointHintError),
    /// Connecting to the provider's endpoint over [`iroh_blobs::ALPN`]
    /// failed -- unreachable, refused, or the connection dropped before the
    /// Blob GET could even start. The underlying Iroh error is not
    /// preserved (the legacy Space attachment fetch path discards it the
    /// same way, for the same reason: nothing downstream of this module
    /// branches on which exact transport failure occurred).
    #[error("connecting to the provider's endpoint over iroh-blobs failed")]
    Connect,
    #[error(transparent)]
    Blob(#[from] BlobStoreError),
}

/// ADR 0055 plan slice S23c2b: per-[`ContentId`] in-process mutual exclusion
/// for [`fetch_scoped_attachment_ciphertext`]. Two concurrent fetches for
/// the *same* attachment would otherwise both try to import, pin and own
/// the identical ciphertext blob at once -- harmless for the durable owner
/// row itself (`add_owner` is idempotent for an identical owner) but wasteful
/// (two full downloads) and racy for the pin (`install_verified_scoped_attachment_pin`
/// would have one caller observe the other's freshly-inserted pin as
/// `Existing` and skip installing its own, which is correct, but only by
/// accident of ordering rather than by design). One instance lives on
/// [`crate::AccountNetworkRuntime`] for that account's whole process
/// lifetime, so every fetch this account ever runs shares the same
/// registry.
///
/// A caller waits for any fetch already in flight for the same content id
/// rather than racing it. [`fetch_scoped_attachment_ciphertext`] re-resolves
/// the reference fresh immediately after acquiring the guard -- the same
/// [`resolve_not_downloaded_reference`] call it makes before ever waiting --
/// so a waiter sees exactly what the holder left behind: `Available` if the
/// holder succeeded (this waiter's own attempt then fails fast with
/// [`ScopedAttachmentFetchError::AlreadyAvailable`] rather than downloading
/// a second time), or still `NotDownloaded` if the holder failed (this
/// waiter simply becomes the next attempt). A failed fetch therefore never
/// wedges every later retry behind it.
///
/// The registry entry for a content id is removed the moment nothing
/// references it any more (checked, under the same lock that would let a
/// new waiter observe or miss it, immediately after a holder's own guard
/// drops) so this never grows unboundedly across a long process lifetime
/// for attachments that are only ever fetched once.
#[derive(Default)]
pub(crate) struct ScopedAttachmentFetchGuards {
    locks: std::sync::Mutex<HashMap<ContentId, Arc<tokio::sync::Mutex<()>>>>,
}

impl ScopedAttachmentFetchGuards {
    async fn acquire(&self, content_id: ContentId) -> ScopedAttachmentFetchGuard<'_> {
        let entry = {
            let mut locks = self
                .locks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(
                locks
                    .entry(content_id)
                    .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
            )
        };
        let permit = entry.lock_owned().await;
        ScopedAttachmentFetchGuard {
            guards: self,
            content_id,
            permit: Some(permit),
        }
    }

    /// Drops the registry entry for `content_id` iff nothing else still
    /// references it. Called only from [`ScopedAttachmentFetchGuard::drop`],
    /// strictly after that guard's own held permit has already been
    /// dropped -- otherwise the guard's own still-live clone of the `Arc`
    /// would always keep the count above one and this could never reclaim
    /// anything.
    fn release(&self, content_id: ContentId) {
        let mut locks = self
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = locks.get(&content_id)
            && Arc::strong_count(entry) == 1
        {
            locks.remove(&content_id);
        }
    }
}

struct ScopedAttachmentFetchGuard<'a> {
    guards: &'a ScopedAttachmentFetchGuards,
    content_id: ContentId,
    // `Option` so `Drop` can release the inner mutex permit *before* asking
    // the registry whether to reclaim this content id's entry -- see
    // `ScopedAttachmentFetchGuards::release`'s own doc for why that order
    // is load-bearing.
    permit: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for ScopedAttachmentFetchGuard<'_> {
    fn drop(&mut self) {
        drop(self.permit.take());
        self.guards.release(self.content_id);
    }
}

/// ADR 0055 plan slice S23c2b, owner decision 21: downloads one attachment
/// this device has not fetched yet. See this module's own doc for the full
/// shape; `pub(crate)` because only [`crate::AccountNetworkRuntime::fetch_scoped_attachment`]
/// -- the one caller that shares `guards` correctly across every fetch this
/// account ever runs -- is a sanctioned way in.
// Mirrors `crate::space_attachment_fetch::fetch_space_attachment_ciphertext`'s
// own shape: every parameter is a distinct piece `AccountNetworkRuntime`
// owns, none of which naturally group into one struct without inventing a
// caller-visible type for no other purpose.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_scoped_attachment_ciphertext(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionRuntime,
    guards: &ScopedAttachmentFetchGuards,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    origin_operation_id: RoomOperationId,
) -> Result<ScopedAttachmentFetchOutcome, ScopedAttachmentFetchError> {
    let reference = resolve_not_downloaded_reference(
        &app,
        device,
        room_id,
        channel_id,
        create_operation_id,
        origin_operation_id,
    )?;
    let content_id = reference.content_id;
    let _guard = guards.acquire(content_id).await;
    // Re-resolve after the wait: see `ScopedAttachmentFetchGuards`'s own
    // doc -- a sibling fetch for this exact content id may have already
    // finished, successfully or not, while this call was waiting for it.
    let reference = resolve_not_downloaded_reference(
        &app,
        device,
        room_id,
        channel_id,
        create_operation_id,
        origin_operation_id,
    )?;

    let prepared = blobs
        .prepare_space_blob_fetch(reference.ciphertext_blob_hash, reference.ciphertext_bytes)
        .await?;
    let (verified, provider_account_id) = match prepared {
        SpaceBlobFetchPreparation::Local(verified) => (verified, None),
        SpaceBlobFetchPreparation::Remote(_) => {
            fetch_from_a_connected_peer(
                endpoint,
                blobs,
                scoped_room_sessions,
                room_id,
                origin_operation_id,
                &reference,
            )
            .await?
        }
    };

    install_scoped_attachment_custody(
        &app,
        blobs,
        content_id,
        reference.ciphertext_blob_hash,
        reference.ciphertext_bytes,
        &verified,
    )
    .await?;

    wake_projection(&app, room_id, channel_id);

    Ok(ScopedAttachmentFetchOutcome {
        room_id,
        channel_id,
        origin_operation_id,
        content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
        provider_account_id,
    })
}

/// See this module's own "The reference is the authority, not the peer"
/// doc. `app: &Arc<HubApp>`, not `&HubApp`: [`crate::HubApp::scoped_rooms`]
/// itself requires `self: &Arc<Self>` (an `Arc`'s own `Deref` can only ever
/// strip a layer, never add one back), the same constraint
/// `crate::content_serve`'s own module doc already records for the
/// identical reason.
fn resolve_not_downloaded_reference(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    origin_operation_id: RoomOperationId,
) -> Result<ScopedMessageAttachmentReference, ScopedAttachmentFetchError> {
    let view = app
        .scoped_rooms()
        .scoped_message_view(device, room_id, channel_id, create_operation_id)?
        .ok_or(ScopedAttachmentFetchError::MessageNotFound)?;
    let attachments = match view.content {
        ScopedMessageContent::Deleted => return Err(ScopedAttachmentFetchError::MessageDeleted),
        ScopedMessageContent::KeyPending
        | ScopedMessageContent::ContentPending
        | ScopedMessageContent::Malformed => {
            return Err(ScopedAttachmentFetchError::ReferenceUnresolved);
        }
        ScopedMessageContent::Available { attachments, .. } => attachments,
    };
    let reference = attachments
        .into_iter()
        .find(|attachment| attachment.origin_operation_id == origin_operation_id)
        .ok_or(ScopedAttachmentFetchError::AttachmentNotReferenced)?;
    match reference.state {
        ScopedAttachmentState::Available => Err(ScopedAttachmentFetchError::AlreadyAvailable),
        ScopedAttachmentState::Pending => Err(ScopedAttachmentFetchError::AttachmentPending),
        ScopedAttachmentState::Invalid => Err(ScopedAttachmentFetchError::AttachmentInvalid),
        ScopedAttachmentState::NotDownloaded => Ok(reference),
    }
}

/// See this module's own "Trying every connected peer" doc.
async fn fetch_from_a_connected_peer(
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    origin_operation_id: RoomOperationId,
    reference: &ScopedMessageAttachmentReference,
) -> Result<(VerifiedSpaceBlobDownload, Option<AccountId>), ScopedAttachmentFetchError> {
    let peers = scoped_room_sessions.connected_peers(room_id).await;
    if peers.is_empty() {
        return Err(ScopedAttachmentFetchError::NoConnectedPeer);
    }

    let mut any_grant = false;
    let mut last_permit_error = None;
    let mut last_transfer_error = None;
    for peer_account_id in peers {
        let grant = match scoped_room_sessions
            .request_attachment_permit(room_id, peer_account_id, origin_operation_id)
            .await
        {
            Ok(grant) => grant,
            Err(error) => {
                last_permit_error = Some(error);
                continue;
            }
        };
        any_grant = true;
        if !grant_matches_reference(&grant, reference) {
            last_transfer_error = Some(ScopedAttachmentTransferError::GrantMismatch);
            continue;
        }
        match attempt_scoped_attachment_transfer(
            endpoint,
            blobs,
            grant.provider_endpoint_id,
            reference,
        )
        .await
        {
            Ok(verified) => return Ok((verified, Some(peer_account_id))),
            Err(error) => {
                last_transfer_error = Some(error);
            }
        }
    }

    if any_grant {
        Err(ScopedAttachmentFetchError::EveryTransferFailed(
            last_transfer_error.expect("any_grant implies at least one transfer was attempted"),
        ))
    } else {
        Err(ScopedAttachmentFetchError::EveryPeerRefused(
            last_permit_error
                .expect("no grant implies every peer's request produced a local error"),
        ))
    }
}

/// Whether `grant`'s own claims agree with `reference` -- the local
/// authority -- on every field that matters: content id, ciphertext hash
/// and ciphertext byte count. See this module's own "The reference is the
/// authority, not the peer" doc.
fn grant_matches_reference(
    grant: &ScopedAttachmentPermitGrant,
    reference: &ScopedMessageAttachmentReference,
) -> bool {
    grant.grant.content_id == reference.content_id
        && grant.grant.ciphertext_blob_hash == reference.ciphertext_blob_hash
        && grant.grant.ciphertext_bytes == reference.ciphertext_bytes
}

/// One provider's own transfer attempt: plan the fetch (a fresh
/// completeness check, in case a previous peer's own attempt -- or
/// something entirely unrelated -- already completed it), and only if
/// still missing, dial `provider_endpoint_id` on [`iroh_blobs::ALPN`] and
/// run exactly the GET [`hub_net::FilesystemBlobStore::prepare_space_blob_fetch`]
/// prepared. See this module's own "The GET itself" doc for why a bare-id
/// dial resolves here, and "Trying every connected peer" for how a caller
/// loops this across peers.
async fn attempt_scoped_attachment_transfer(
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    provider_endpoint_id: IrohEndpointId,
    reference: &ScopedMessageAttachmentReference,
) -> Result<VerifiedSpaceBlobDownload, ScopedAttachmentTransferError> {
    let prepared = blobs
        .prepare_space_blob_fetch(reference.ciphertext_blob_hash, reference.ciphertext_bytes)
        .await?;
    let prepared = match prepared {
        SpaceBlobFetchPreparation::Local(verified) => return Ok(verified),
        SpaceBlobFetchPreparation::Remote(prepared) => prepared,
    };
    let remote = endpoint_addr_from_device_route(provider_endpoint_id, None)?;
    let connection = endpoint
        .connect(remote, iroh_blobs::ALPN)
        .await
        .map_err(|_connect_error| ScopedAttachmentTransferError::Connect)?;
    Ok(blobs.execute_space_blob_fetch(connection, prepared).await?)
}

/// See this module's own "Custody: install, then own" doc.
async fn install_scoped_attachment_custody(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    content_id: ContentId,
    ciphertext_blob_hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    verified: &VerifiedSpaceBlobDownload,
) -> Result<(), ScopedAttachmentFetchError> {
    let pin = ScopedAttachmentPin {
        content_id,
        hash: ciphertext_blob_hash,
    };
    let pin_install = blobs
        .install_verified_scoped_attachment_pin(verified, pin)
        .await?;
    let now_ms = system_now_ms()?;
    let key = PhysicalBlobKey::from_bytes(*ciphertext_blob_hash.as_bytes());
    let owner = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
    };
    if let Err(error) = app
        .store()
        .physical_blobs()
        .add_owner(key, ciphertext_bytes, owner, now_ms)
    {
        if pin_install == SpaceAttachmentPinInstall::Inserted {
            let _ = blobs.remove_scoped_attachment_pin_if_hash(pin).await;
        }
        return Err(error.into());
    }
    Ok(())
}

/// See this module's own "Waking the projection" doc.
fn wake_projection(app: &Arc<HubApp>, room_id: RoomId, channel_id: RoomChannelId) {
    if let Ok(Some(identity)) = app.store().local_identity() {
        let _ = app.publish_state_invalidation(
            identity.account_id(),
            [
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
        );
    }
}

fn system_now_ms() -> Result<u64, ScopedAttachmentFetchError> {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ScopedAttachmentFetchError::ClockUnavailable)?
        .as_millis();
    u64::try_from(millis).map_err(|_| ScopedAttachmentFetchError::ClockUnavailable)
}
