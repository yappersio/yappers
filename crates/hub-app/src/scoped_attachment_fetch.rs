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
//! entry point is `pub(crate)`, not `pub`: its per-content-id concurrency
//! guard ([`ScopedAttachmentFetchGuards`], see its own doc) only actually
//! protects callers that share one instance of it -- exactly the guard
//! `AccountNetworkRuntime` holds for its whole lifetime -- so the only
//! sanctioned way in is through that runtime's own method.
//!
//! # The current reference and immutable origin authorize the fetch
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
//! A caller also binds its purpose to the three metadata fields it reviewed.
//! Fresh resolution checks them before local availability and again after
//! waiting for the content guard. Every ciphertext binding and plaintext size
//! must match the admitted immutable origin; an automatic fetch additionally
//! requires a positive plaintext count within the 8 MiB budget. A message
//! reference cannot underreport a larger origin to bypass that budget.
//!
//! # Trying every connected peer
//!
//! [`fetch_from_a_connected_peer`] lists this account's currently live
//! scoped sessions in the attachment's own room
//! ([`crate::scoped_room::ScopedRoomSessionRuntime::connected_peers`]) and
//! asks each in turn
//! ([`crate::scoped_room::ScopedRoomSessionRuntime::request_attachment_permit`])
//! until one grants a permit whose own claims agree with the local
//! reference and then actually delivers a verified transfer. Each peer's
//! GET is planned afresh *before* its permit is requested, and the request
//! names exactly that GET's chunk ranges: the provider reserves a permit
//! for one exact intent, so a download resumed after a partial one -- whose
//! GET asks for the missing remainder alone, and whose remainder shrinks
//! again when an earlier peer delivered part of it -- redeems only a permit
//! reserved for those very ranges. A peer that refuses, cannot be reached,
//! or grants a permit this device cannot redeem is simply the next peer to
//! try; only once every connected peer is exhausted does this return a
//! typed [`ScopedAttachmentFetchError`] saying which of three things
//! happened: no peer was connected at all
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
//! it calls the [`hub_net::FilesystemBlobStore::prepare_space_blob_fetch`]/
//! [`hub_net::FilesystemBlobStore::execute_space_blob_fetch`] pair, which
//! already verify the downloaded bytes' BLAKE3 stream and exact size
//! against whatever hash/size this call passes in -- always the local
//! reference's own, never a peer's claim (see above). The prepared GET runs
//! unchanged once its permit is granted, so the intent the permit was
//! reserved for and the GET that redeems it are the same one. If the blob is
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
//! new in this slice) plus a durable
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
//! this slice) before returning the error: install, then unpin alone on a
//! later failure.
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
    BlobStoreError, EndpointHintError, FilesystemBlobStore, IrohEndpoint, PreparedSpaceBlobFetch,
    ScopedAttachmentPin, SpaceAttachmentPinInstall, SpaceBlobFetchPreparation,
    VerifiedSpaceBlobDownload, endpoint_addr_from_device_route,
};
use hub_store::{
    PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobStoreError,
};

use crate::{
    AttachmentFetchIntent, AttachmentFetchIntentError, AttachmentFetchMetadata, HubApp,
    ScopedAttachmentPermitGrant, ScopedAttachmentPermitRequestError, ScopedAttachmentState,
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
    #[error(transparent)]
    Intent(#[from] AttachmentFetchIntentError),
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
    /// preserved: nothing downstream of this module branches on which exact
    /// transport failure occurred.
    #[error("connecting to the provider's endpoint over iroh-blobs failed")]
    Connect,
    #[error(transparent)]
    Blob(#[from] BlobStoreError),
}

/// The Space-avatar counterpart of [`ScopedAttachmentFetchOutcome`] (ADR
/// 0055 plan slice S24b, owner decision 22): the avatar has no channel or
/// referencing message, so this carries `avatar_operation_id` -- the exact
/// `SPACE_AVATAR_SET` operation this fetch downloaded against -- in place of
/// `channel_id`/`origin_operation_id`'s pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedSpaceAvatarFetchOutcome {
    pub room_id: RoomId,
    pub avatar_operation_id: RoomOperationId,
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub provider_account_id: Option<AccountId>,
}

/// Every way [`fetch_scoped_space_avatar_ciphertext`] can end without a
/// verified, custodied avatar ciphertext -- the Space-avatar counterpart of
/// [`ScopedAttachmentFetchError`], deliberately its own smaller type rather
/// than that one reused: an avatar has no referencing message, so it has no
/// [`ScopedAttachmentFetchError::MessageDeleted`]/`MessageNotFound`/
/// `ReferenceUnresolved`/`AttachmentNotReferenced`/`AttachmentPending`/
/// `AttachmentInvalid` equivalent, and a caller of this function should
/// never have to match a variant that can never actually occur here.
#[derive(Debug, thiserror::Error)]
pub enum ScopedSpaceAvatarFetchError {
    /// This account's content runtime is not active (`AccountNetworkRuntime`
    /// was started with no [`crate::AccountContentRuntimeConfig`]), so it
    /// holds no blob store to fetch into at all.
    #[error("this account's content runtime is not active")]
    ContentUnavailable,
    /// Wraps [`crate::ScopedRoomError`] -- in particular
    /// [`crate::ScopedRoomError::NotSpaceMember`] for a local account that is
    /// not (or is no longer) a member of this Space, and any store fault
    /// resolving [`crate::scoped_room::ScopedRoomUseCases::current_space_avatar_reference`].
    #[error(transparent)]
    Room(#[from] crate::ScopedRoomError),
    /// `room_id`'s Space currently has no avatar set at all.
    #[error("room {0:?} has no space avatar set")]
    NoAvatar(RoomId),
    /// This device already holds the current avatar's ciphertext locally.
    /// Not an error a caller should ever normally hit -- the projection
    /// already reports this (`ScopedSpaceAvatarSummary::available`) -- but
    /// resolved fresh rather than trusted from an earlier read, matching
    /// [`ScopedAttachmentFetchError::AlreadyAvailable`]'s own reasoning.
    #[error("this space's avatar is already available locally")]
    AlreadyAvailable,
    /// This account holds no live scoped session with any peer in this room
    /// at all, and the ciphertext was not already locally complete either.
    #[error("this account holds no live scoped session with any peer in this room")]
    NoConnectedPeer,
    /// Every connected peer was tried and none ever granted a redeemable
    /// permit -- see [`ScopedAttachmentFetchError::EveryPeerRefused`]'s own
    /// doc for the identical shape.
    #[error("every connected peer's attachment permit request failed: {0}")]
    EveryPeerRefused(ScopedAttachmentPermitRequestError),
    /// At least one connected peer granted a permit, but every resulting
    /// transfer attempt failed -- see
    /// [`ScopedAttachmentFetchError::EveryTransferFailed`]'s own doc for the
    /// identical shape.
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

/// Shared by [`fetch_scoped_attachment_ciphertext`] and
/// [`fetch_scoped_space_avatar_ciphertext`]: every way the machinery both
/// entry points reuse -- trying every connected peer
/// ([`fetch_from_a_connected_peer`]) and installing custody for whatever
/// ciphertext that (or an already-local blob) produced
/// ([`install_scoped_attachment_custody`]) -- can fail once each function's
/// own resolution-against-local-state has already succeeded. Not itself
/// returned by either public entry point: each converts it into its own
/// honest variant set (`From` below) at its own call sites, so a caller of
/// either public function only ever sees that function's own error type.
#[derive(Debug, thiserror::Error)]
enum ScopedCiphertextFetchError {
    #[error("this account holds no live scoped session with any peer in this room")]
    NoConnectedPeer,
    #[error("every connected peer's attachment permit request failed: {0}")]
    EveryPeerRefused(ScopedAttachmentPermitRequestError),
    #[error("every peer that granted a permit failed to deliver a verified transfer: {0}")]
    EveryTransferFailed(ScopedAttachmentTransferError),
    #[error(transparent)]
    BlobStore(#[from] BlobStoreError),
    #[error(transparent)]
    PhysicalBlob(#[from] PhysicalBlobStoreError),
    #[error("the local system clock is unavailable")]
    ClockUnavailable,
}

impl From<ScopedCiphertextFetchError> for ScopedAttachmentFetchError {
    fn from(error: ScopedCiphertextFetchError) -> Self {
        match error {
            ScopedCiphertextFetchError::NoConnectedPeer => Self::NoConnectedPeer,
            ScopedCiphertextFetchError::EveryPeerRefused(inner) => Self::EveryPeerRefused(inner),
            ScopedCiphertextFetchError::EveryTransferFailed(inner) => {
                Self::EveryTransferFailed(inner)
            }
            ScopedCiphertextFetchError::BlobStore(inner) => Self::BlobStore(inner),
            ScopedCiphertextFetchError::PhysicalBlob(inner) => Self::PhysicalBlob(inner),
            ScopedCiphertextFetchError::ClockUnavailable => Self::ClockUnavailable,
        }
    }
}

impl From<ScopedCiphertextFetchError> for ScopedSpaceAvatarFetchError {
    fn from(error: ScopedCiphertextFetchError) -> Self {
        match error {
            ScopedCiphertextFetchError::NoConnectedPeer => Self::NoConnectedPeer,
            ScopedCiphertextFetchError::EveryPeerRefused(inner) => Self::EveryPeerRefused(inner),
            ScopedCiphertextFetchError::EveryTransferFailed(inner) => {
                Self::EveryTransferFailed(inner)
            }
            ScopedCiphertextFetchError::BlobStore(inner) => Self::BlobStore(inner),
            ScopedCiphertextFetchError::PhysicalBlob(inner) => Self::PhysicalBlob(inner),
            ScopedCiphertextFetchError::ClockUnavailable => Self::ClockUnavailable,
        }
    }
}

/// The ciphertext identity [`fetch_from_a_connected_peer`]/
/// [`attempt_scoped_attachment_transfer`]/[`grant_matches_expected`] download
/// and verify against -- shared by the attachment and Space-avatar fetch
/// entry points (ADR 0055 plan slice S24b), since neither the per-peer loop
/// nor the transfer itself cares whether this identity came from a message's
/// own attachment reference or from the Space's own current avatar. Built by
/// each entry point from its own, differently-shaped local resolution
/// ([`ScopedMessageAttachmentReference`] for an attachment,
/// [`crate::scoped_room::ScopedSpaceAvatarReference`] for the avatar) right
/// before calling into this shared machinery.
struct ExpectedScopedCiphertext {
    content_id: ContentId,
    ciphertext_blob_hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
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
    /// Also taken by a DM file fetch (test round 1, T29h,
    /// `crate::dm_attachments`): content ids are random, so both kinds share
    /// one registry.
    pub(crate) async fn acquire(&self, content_id: ContentId) -> ScopedAttachmentFetchGuard<'_> {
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

    #[cfg(test)]
    pub(crate) fn has_waiter_for_tests(&self, content_id: ContentId) -> bool {
        self.locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&content_id)
            .is_some_and(|entry| Arc::strong_count(entry) > 2)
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

pub(crate) struct ScopedAttachmentFetchGuard<'a> {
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
// Every parameter is a distinct piece `AccountNetworkRuntime` owns, none of
// which naturally group into one struct without inventing a caller-visible
// type for no other purpose.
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
    intent: &AttachmentFetchIntent,
) -> Result<ScopedAttachmentFetchOutcome, ScopedAttachmentFetchError> {
    let reference = resolve_not_downloaded_reference(
        &app,
        device,
        room_id,
        channel_id,
        create_operation_id,
        origin_operation_id,
        intent,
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
        intent,
    )?;

    let expected = ExpectedScopedCiphertext {
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
    };
    let prepared = blobs
        .prepare_space_blob_fetch(expected.ciphertext_blob_hash, expected.ciphertext_bytes)
        .await?;
    let (verified, provider_account_id) = match prepared {
        SpaceBlobFetchPreparation::Local(verified) => (verified, None),
        SpaceBlobFetchPreparation::Remote(_) => {
            fetch_with_targeted_retry(
                endpoint,
                blobs,
                scoped_room_sessions,
                room_id,
                origin_operation_id,
                &expected,
                reference.origin_account_id,
            )
            .await?
        }
    };

    install_scoped_attachment_custody(
        &app,
        blobs,
        content_id,
        fetched_custody(&app, content_id, reference.origin_account_id),
        expected.ciphertext_blob_hash,
        expected.ciphertext_bytes,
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
    intent: &AttachmentFetchIntent,
) -> Result<ScopedMessageAttachmentReference, ScopedAttachmentFetchError> {
    let reference = resolve_reviewed_reference(
        app,
        device,
        room_id,
        channel_id,
        create_operation_id,
        origin_operation_id,
        intent,
    )?;
    if reference.state == ScopedAttachmentState::Available {
        return Err(ScopedAttachmentFetchError::AlreadyAvailable);
    }
    Ok(reference)
}

/// Resolves current message/channel authority and reviewed metadata without
/// starting a network runtime, acquiring fetch guards or opening a blob.
#[allow(clippy::too_many_arguments)]
pub fn preflight_scoped_attachment_fetch(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    origin_operation_id: RoomOperationId,
    intent: &AttachmentFetchIntent,
) -> Result<bool, ScopedAttachmentFetchError> {
    Ok(resolve_reviewed_reference(
        app,
        device,
        room_id,
        channel_id,
        create_operation_id,
        origin_operation_id,
        intent,
    )?
    .state
        == ScopedAttachmentState::Available)
}

#[allow(clippy::too_many_arguments)]
fn resolve_reviewed_reference(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    origin_operation_id: RoomOperationId,
    intent: &AttachmentFetchIntent,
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
    intent.validate(&AttachmentFetchMetadata::from(&reference))?;
    match reference.state {
        ScopedAttachmentState::Pending => {
            return Err(ScopedAttachmentFetchError::AttachmentPending);
        }
        ScopedAttachmentState::Invalid => {
            return Err(ScopedAttachmentFetchError::AttachmentInvalid);
        }
        ScopedAttachmentState::Available | ScopedAttachmentState::NotDownloaded => {}
    }
    let binding = app
        .scoped_rooms()
        .scoped_attachment_origin_binding(room_id, channel_id, origin_operation_id)
        .map_err(ScopedProjectionError::from)?;
    // The immutable binding stores ciphertext length, not a plaintext field.
    // Container length is strictly increasing with plaintext length, including
    // every chunk's tag; checked arithmetic therefore binds the claimed size.
    let ciphertext_bytes = hub_core::content::ContentContainerHeader::new(
        reference.content_id,
        [0; 16],
        reference.plaintext_bytes,
    )
    .and_then(|header| header.ciphertext_bytes())
    .map_err(|_| AttachmentFetchIntentError::ReferenceMismatch)?;
    if reference.content_id != binding.content_id
        || reference.ciphertext_blob_hash != binding.ciphertext_blob_hash
        || reference.ciphertext_bytes != binding.ciphertext_bytes
        || ciphertext_bytes != binding.ciphertext_bytes
    {
        return Err(AttachmentFetchIntentError::ReferenceMismatch.into());
    }
    Ok(reference)
}

/// ADR 0055 plan slice S24b, owner decision 22: downloads `room_id`'s
/// current Space avatar ciphertext, the same shape
/// [`fetch_scoped_attachment_ciphertext`] already uses -- per-content-id
/// guard, "try every connected peer", the GET itself, custody install -- but
/// resolving the ciphertext identity to fetch from
/// [`crate::scoped_room::ScopedRoomUseCases::current_space_avatar_reference`]
/// (the avatar's own local-authority resolution, no referencing message to
/// decrypt) rather than a message's own attachment reference. `pub(crate)`
/// for the identical reason [`fetch_scoped_attachment_ciphertext`] is: only
/// [`crate::AccountNetworkRuntime::fetch_scoped_space_avatar`] shares
/// `guards` correctly across every fetch this account ever runs.
pub(crate) async fn fetch_scoped_space_avatar_ciphertext(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionRuntime,
    guards: &ScopedAttachmentFetchGuards,
    room_id: RoomId,
) -> Result<ScopedSpaceAvatarFetchOutcome, ScopedSpaceAvatarFetchError> {
    let reference = resolve_undownloaded_space_avatar(&app, room_id)?;
    let content_id = reference.content_id;
    let _guard = guards.acquire(content_id).await;
    // Re-resolve after the wait: see `ScopedAttachmentFetchGuards`'s own
    // doc -- a sibling fetch for this exact content id may have already
    // finished, successfully or not, while this call was waiting for it.
    let reference = resolve_undownloaded_space_avatar(&app, room_id)?;

    let expected = ExpectedScopedCiphertext {
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
    };
    let prepared = blobs
        .prepare_space_blob_fetch(expected.ciphertext_blob_hash, expected.ciphertext_bytes)
        .await?;
    let (verified, provider_account_id) = match prepared {
        SpaceBlobFetchPreparation::Local(verified) => (verified, None),
        SpaceBlobFetchPreparation::Remote(_) => {
            fetch_with_targeted_retry(
                endpoint,
                blobs,
                scoped_room_sessions,
                room_id,
                reference.avatar_operation_id,
                &expected,
                reference.author_account_id,
            )
            .await?
        }
    };

    install_scoped_attachment_custody(
        &app,
        blobs,
        content_id,
        fetched_custody(&app, content_id, reference.author_account_id),
        expected.ciphertext_blob_hash,
        expected.ciphertext_bytes,
        &verified,
    )
    .await?;

    wake_space_projection(&app, room_id);

    Ok(ScopedSpaceAvatarFetchOutcome {
        room_id,
        avatar_operation_id: reference.avatar_operation_id,
        content_id,
        ciphertext_blob_hash: expected.ciphertext_blob_hash,
        ciphertext_bytes: expected.ciphertext_bytes,
        provider_account_id,
    })
}

/// The avatar counterpart of [`resolve_not_downloaded_reference`]: resolves
/// `room_id`'s current avatar from local state alone (never the network)
/// through
/// [`crate::scoped_room::ScopedRoomUseCases::current_space_avatar_reference`],
/// and requires it to exist and be not-yet-downloaded -- the same "local
/// state is the authority" discipline, and the same "resolve fresh on every
/// call, including after the concurrency guard" pattern
/// [`fetch_scoped_space_avatar_ciphertext`] uses it for.
fn resolve_undownloaded_space_avatar(
    app: &Arc<HubApp>,
    room_id: RoomId,
) -> Result<crate::scoped_room::ScopedSpaceAvatarReference, ScopedSpaceAvatarFetchError> {
    let reference = app
        .scoped_rooms()
        .current_space_avatar_reference(room_id)?
        .ok_or(ScopedSpaceAvatarFetchError::NoAvatar(room_id))?;
    if reference.available {
        return Err(ScopedSpaceAvatarFetchError::AlreadyAvailable);
    }
    Ok(reference)
}

/// ADR 0055 plan slice S27, owner decision 24: runs
/// [`fetch_from_a_connected_peer`], and if it failed because no connected
/// peer ever granted a permit at all
/// ([`ScopedCiphertextFetchError::NoConnectedPeer`]/`EveryPeerRefused` --
/// deliberately never `EveryTransferFailed`, where some peer *did* grant a
/// permit but the transfer itself then failed: a different, unrelated
/// problem a second peer would not fix), asks `holder_account_id` -- if
/// this call's own caller could resolve one -- to be dialed
/// ([`ScopedRoomSessionRuntime::ensure_session_with`]), then retries
/// exactly once more through the ordinary per-peer loop, which, once that
/// session is live, now also tries `holder_account_id` alongside whichever
/// peers were already connected. A bounded device (this slice's own fan-out
/// cap, `ScopedSessionFanout::outbound_target_per_room`) may simply not
/// have dialed the one member actually holding this content; this is what
/// closes that gap for a person actively waiting on this exact fetch,
/// without changing what an ordinary, unattended reconcile pass dials on
/// its own.
///
/// `holder_account_id: None` (this call's own caller could not resolve one)
/// or the retry's own outcome still failing both return the *original*
/// error unchanged, exactly as if this whole retry had never been
/// attempted -- this never turns one honest failure into a different,
/// less honest one.
async fn fetch_with_targeted_retry(
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    origin_operation_id: RoomOperationId,
    expected: &ExpectedScopedCiphertext,
    holder_account_id: Option<AccountId>,
) -> Result<(VerifiedSpaceBlobDownload, Option<AccountId>), ScopedCiphertextFetchError> {
    let first_attempt = fetch_from_a_connected_peer(
        endpoint,
        blobs,
        scoped_room_sessions,
        room_id,
        origin_operation_id,
        expected,
    )
    .await;
    let retryable = matches!(
        first_attempt,
        Err(ScopedCiphertextFetchError::NoConnectedPeer)
            | Err(ScopedCiphertextFetchError::EveryPeerRefused(_))
    );
    let Some(holder_account_id) = holder_account_id.filter(|_| retryable) else {
        return first_attempt;
    };
    scoped_room_sessions
        .ensure_session_with(room_id, holder_account_id)
        .await;
    fetch_from_a_connected_peer(
        endpoint,
        blobs,
        scoped_room_sessions,
        room_id,
        origin_operation_id,
        expected,
    )
    .await
}

/// See this module's own "Trying every connected peer" doc. Shared by the
/// attachment and Space-avatar fetch entry points (ADR 0055 plan slice
/// S24b): `expected` is the local authority either resolved for itself
/// before calling in, never a peer's own claim (see this module's own "The
/// reference is the authority, not the peer" doc, which applies identically
/// to an avatar's own resolved ciphertext identity).
async fn fetch_from_a_connected_peer(
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionRuntime,
    room_id: RoomId,
    origin_operation_id: RoomOperationId,
    expected: &ExpectedScopedCiphertext,
) -> Result<(VerifiedSpaceBlobDownload, Option<AccountId>), ScopedCiphertextFetchError> {
    let peers = scoped_room_sessions
        .connected_attachment_providers(room_id)
        .await;
    if peers.is_empty() {
        return Err(ScopedCiphertextFetchError::NoConnectedPeer);
    }

    let mut any_grant = false;
    let mut last_permit_error = None;
    let mut last_transfer_error = None;
    for provider in peers {
        let peer_account_id = provider.account_id();
        // Plan the GET first, afresh for every peer: an earlier peer's attempt
        // may have left part of the blob behind (or, rarely, all of it), and
        // the permit must name exactly the ranges the GET below asks for,
        // because the provider redeems a permit only for that exact intent.
        let prepared = match blobs
            .prepare_space_blob_fetch(expected.ciphertext_blob_hash, expected.ciphertext_bytes)
            .await?
        {
            SpaceBlobFetchPreparation::Local(verified) => return Ok((verified, None)),
            SpaceBlobFetchPreparation::Remote(prepared) => prepared,
        };
        let grant = match scoped_room_sessions
            .request_attachment_permit_from_provider(
                room_id,
                provider,
                origin_operation_id,
                prepared.intent().chunk_ranges.clone(),
            )
            .await
        {
            Ok(grant) => grant,
            Err(error) => {
                last_permit_error = Some(error);
                continue;
            }
        };
        any_grant = true;
        if !grant_matches_expected(&grant, expected) {
            last_transfer_error = Some(ScopedAttachmentTransferError::GrantMismatch);
            continue;
        }
        match attempt_scoped_attachment_transfer(
            endpoint,
            blobs,
            grant.provider_endpoint_id,
            prepared,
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
        Err(ScopedCiphertextFetchError::EveryTransferFailed(
            last_transfer_error.expect("any_grant implies at least one transfer was attempted"),
        ))
    } else {
        Err(ScopedCiphertextFetchError::EveryPeerRefused(
            last_permit_error
                .expect("no grant implies every peer's request produced a local error"),
        ))
    }
}

/// Whether `grant`'s own claims agree with `expected` -- the local authority
/// -- on every field that matters: content id, ciphertext hash and
/// ciphertext byte count. See this module's own "The reference is the
/// authority, not the peer" doc.
fn grant_matches_expected(
    grant: &ScopedAttachmentPermitGrant,
    expected: &ExpectedScopedCiphertext,
) -> bool {
    grant.grant.content_id == expected.content_id
        && grant.grant.ciphertext_blob_hash == expected.ciphertext_blob_hash
        && grant.grant.ciphertext_bytes == expected.ciphertext_bytes
}

/// One provider's own transfer attempt: dial `provider_endpoint_id` on
/// [`iroh_blobs::ALPN`] and run exactly the GET `prepared` -- the one whose
/// ranges its permit was requested for, so this GET is what redeems that
/// permit. See this module's own "The GET itself" doc for why a bare-id
/// dial resolves here, and "Trying every connected peer" for how a caller
/// loops this across peers.
async fn attempt_scoped_attachment_transfer(
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    provider_endpoint_id: IrohEndpointId,
    prepared: PreparedSpaceBlobFetch,
) -> Result<VerifiedSpaceBlobDownload, ScopedAttachmentTransferError> {
    let remote = endpoint_addr_from_device_route(provider_endpoint_id, None)?;
    let connection = endpoint
        .connect(remote, iroh_blobs::ALPN)
        .await
        .map_err(|_connect_error| ScopedAttachmentTransferError::Connect)?;
    Ok(blobs.execute_space_blob_fetch(connection, prepared).await?)
}

/// The custody a fetched ciphertext is kept under (test round 1, T38): the
/// local account's own upload, made on another of its devices, stays its own
/// (`PhysicalBlobOwnerKind::ScopedAttachment`); anyone else's -- or one whose
/// author this device cannot name -- is a copy the contribution settings
/// govern and may release (`PhysicalBlobOwnerKind::ScopedAttachmentCopy`).
fn fetched_custody(
    app: &HubApp,
    content_id: ContentId,
    author_account_id: Option<AccountId>,
) -> PhysicalBlobOwner {
    let local_account_id = app
        .store()
        .local_identity()
        .ok()
        .flatten()
        .map(|identity| identity.account_id());
    let kind = if author_account_id.is_some() && author_account_id == local_account_id {
        PhysicalBlobOwnerKind::ScopedAttachment(content_id)
    } else {
        PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id)
    };
    PhysicalBlobOwner { kind }
}

/// See this module's own "Custody: install, then own" doc. Shared by the
/// attachment and Space-avatar fetch entry points (ADR 0055 plan slice
/// S24b): custody is keyed by content id alone, so installing it is
/// identical machinery either way; `owner` is what [`fetched_custody`]
/// chose.
async fn install_scoped_attachment_custody(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    content_id: ContentId,
    owner: PhysicalBlobOwner,
    ciphertext_blob_hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    verified: &VerifiedSpaceBlobDownload,
) -> Result<(), ScopedCiphertextFetchError> {
    let pin = ScopedAttachmentPin {
        content_id,
        hash: ciphertext_blob_hash,
    };
    let pin_install = blobs
        .install_verified_scoped_attachment_pin(verified, pin)
        .await?;
    let now_ms = system_now_ms()?;
    let key = PhysicalBlobKey::from_bytes(*ciphertext_blob_hash.as_bytes());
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

/// The avatar counterpart of [`wake_projection`] (ADR 0055 plan slice S24b):
/// publishes only [`StateInvalidationScope::Space`], since the avatar has no
/// channel of its own to wake.
fn wake_space_projection(app: &Arc<HubApp>, room_id: RoomId) {
    if let Ok(Some(identity)) = app.store().local_identity() {
        let _ = app.publish_state_invalidation(
            identity.account_id(),
            [StateInvalidationScope::Space { room_id }],
        );
    }
}

fn system_now_ms() -> Result<u64, ScopedCiphertextFetchError> {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ScopedCiphertextFetchError::ClockUnavailable)?
        .as_millis();
    u64::try_from(millis).map_err(|_| ScopedCiphertextFetchError::ClockUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test round 1, T38: a fetched attachment the local account uploaded
    /// from another of its devices stays its own; anyone else's, or one whose
    /// author is unknown here, is a copy.
    #[test]
    fn a_fetch_keeps_the_local_accounts_own_upload_as_its_own() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("t38-fetched-custody");
        let outcome = app
            .create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let own = outcome.account().identity().account_id();
        let content_id = ContentId::from_bytes([7; 32]);

        assert_eq!(
            fetched_custody(&app, content_id, Some(own)).kind,
            PhysicalBlobOwnerKind::ScopedAttachment(content_id)
        );
        for author in [Some(AccountId::from_bytes([8; 32])), None] {
            assert_eq!(
                fetched_custody(&app, content_id, author).kind,
                PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id)
            );
        }
    }
}
