//! Recipient-side fetch of a Space attachment's ciphertext (ADR 0055 S23c2b), and of the
//! Space avatar, member photos and Space sound clips the same way. Reached only through
//! [`crate::AccountAttachmentFetcher`], whose runtime owns the one shared
//! [`ScopedAttachmentFetchGuards`] (one fetch per content id at a time).
//!
//! - **Authority.** [`resolve_not_downloaded_reference`] resolves the current message view
//!   and requires the reference to be exactly `NotDownloaded`; its content id, hash and size
//!   are the only values downloaded against. A peer's grant that disagrees is refused before
//!   any GET ([`ScopedAttachmentTransferError::GrantMismatch`]), and the caller's reviewed
//!   metadata must match the admitted origin.
//! - **Holders.** [`fetch_from_a_connected_peer`] asks the live session peers that announced
//!   the file, then the author's devices ([`holder_order`]), keeping four active at once with
//!   spans from [`crate::attachment_swarm`], each span under its own permit. A failing holder
//!   is replaced, and a busy one (its permit book full, or its transfer over a limit) rests for
//!   every download of this device and is asked again later; the typed error says whether no
//!   peer was connected, every peer refused, or every transfer failed.
//! - **Neighbours first.** In a Space of 32 or more members, an automatic fetch that no
//!   connected peer served waits a random half to all of up to 2 s before it dials the
//!   author, polling every 100 ms for a session peer's `ObjectHave`; when one arrives it asks
//!   its connected peers once more and, if that serves it, never dials the author. A fetch a
//!   person clicked starts at once.
//! - **The GET** is the blob store's verified range fetch. A bare endpoint-id dial works even
//!   in `LocalOnly` because iroh reuses the live session's known paths for that id across
//!   ALPNs. Every range a holder serves rides the one connection its first range opened
//!   ([`HolderSwarm::link`]): a provider sheds new handshakes past a small per-second budget,
//!   which a dial per range overran within a second of a large file. A blob already complete
//!   locally is installed with no peer.
//! - **Custody** ([`install_scoped_attachment_custody`]): pin, then owner row, once the file is
//!   found still wanted under the barrier the release of deleted files takes too: a delete
//!   before that check refuses the file, one after it finds the owner to release. Only a fresh
//!   pin is unwound if the file is refused or the owner write fails. A held copy is announced to the channel's
//!   session peers, and [`wake_projection`] re-reads the channel (best effort).
//! - **No holder.** A fetch no holder could serve may wait for one and run again on its own
//!   (`crate::scoped_room`'s attachment retries, through
//!   [`crate::AccountAttachmentFetcher::wait_for_holder`]).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeviceId, IrohEndpointId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    room_scoped_session::RoomScopedAttachmentPermitRefusal,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    BlobFetchInterruption, BlobStoreError, EndpointHintError, FilesystemBlobStore, IrohEndpoint,
    PreparedSpaceBlobRange, ScopedAttachmentPin, SpaceAttachmentPinInstall,
    SpaceBlobFetchPreparation, VerifiedSpaceBlobDownload, endpoint_addr_from_device_route,
};
use hub_store::{
    BlobDownloadReservation, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    PhysicalBlobStoreError,
};

use crate::{
    AttachmentFetchIntent, AttachmentFetchIntentError, AttachmentFetchMetadata,
    AttachmentFetchPhase, AttachmentFetchPurpose, HubApp, ScopedAttachmentPermitGrant,
    ScopedAttachmentPermitRequestError, ScopedAttachmentState, ScopedMessageAttachmentReference,
    ScopedMessageContent, ScopedProjectionError, StateInvalidationScope,
    attachment_fetch_deadline::{CONNECT_DEADLINE, PERSIST_DEADLINE, PLAN_DEADLINE, within},
    scoped_room::{ContentAuthorDevices, ScopedAttachmentProvider, ScopedRoomSessionClient},
};

use crate::attachment_swarm::{
    HolderRests, PlannedSpan, SWARM_BUSY_PATIENCE, SpanDelivered, SwarmFailure, SwarmFuture,
    SwarmOutcome, SwarmPlan, SwarmSource,
};

/// How long a fetch waits for a targeted dial to its holder: the session
/// runtime's own establish deadline (20 s), and a margin for its answer.
pub(crate) const TARGETED_DIAL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(25);

/// The most permit requests one fetch sends to one holder session per second
/// (P7 5.3): one every 83 ms, so a burst cannot spend a provider's bucket.
const PERMIT_REQUESTS_PER_SECOND: u32 = 12;

/// How long a fetch waits on connected holders that only answer busy while the
/// author, which it may still dial, is not among them.
const BUSY_PATIENCE_BEFORE_AUTHOR: Duration = Duration::from_secs(5);

/// Fewest members of a Space whose fetches wait for a neighbour.
const NEIGHBOUR_WAIT_MIN_MEMBERS: usize = 32;
/// The wait grows by this per member, up to [`NEIGHBOUR_WAIT_MAX`].
const NEIGHBOUR_WAIT_PER_MEMBER: Duration = Duration::from_millis(4);
const NEIGHBOUR_WAIT_MAX: Duration = Duration::from_secs(2);
const NEIGHBOUR_POLL: Duration = Duration::from_millis(100);
/// A message posted at least this long ago has already had its viewers.
const NEIGHBOUR_FRESH_MS: u64 = 60_000;

/// Numbers every fetch a person asked for, so a waiting automatic fetch stands
/// aside instead of holding one of the download slots a person waits on.
#[derive(Clone, Debug, Default)]
pub(crate) struct ManualAttachmentFetches(Arc<AtomicU64>);

impl ManualAttachmentFetches {
    /// A person asked for an attachment download.
    pub(crate) fn note(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    /// The number of manual requests so far.
    pub(crate) fn epoch(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
}

/// How long a fetch in a Space of `members` waits for a neighbour's copy: nothing
/// under 32 members, else between half and all of min(2 s, members x 4 ms), by `draw`.
fn neighbour_wait(members: usize, draw: u64) -> Duration {
    if members < NEIGHBOUR_WAIT_MIN_MEMBERS {
        return Duration::ZERO;
    }
    let max = NEIGHBOUR_WAIT_PER_MEMBER
        .saturating_mul(u32::try_from(members).unwrap_or(u32::MAX))
        .min(NEIGHBOUR_WAIT_MAX);
    let half = max / 2;
    half + half * u32::try_from(draw % 1_000).unwrap_or(0) / 1_000
}

/// Whether a message posted at `created_at_ms` is fresh enough that its first
/// viewers may still be waiting for a neighbour.
fn posted_recently(created_at_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(created_at_ms) < NEIGHBOUR_FRESH_MS
}

/// Whether this fetch waits for a neighbour: only an automatic fetch of a
/// fresh message does. A person's click and an old message start at once.
fn waits_for_a_neighbour(intent: &AttachmentFetchIntent, created_at_ms: u64, now_ms: u64) -> bool {
    intent.purpose == AttachmentFetchPurpose::Automatic && posted_recently(created_at_ms, now_ms)
}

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
    /// A risky file from a newcomer on probation, held back for now
    /// ([`crate::ScopedRoomUseCases::newcomer_holds_files`]).
    #[error("a risky file from a newcomer on probation is held back")]
    NewcomerFileHeld,
    /// [`crate::ScopedAttachmentState::Invalid`]: the reference resolves to
    /// something this device has admitted, but not to a usable `ATTACHMENT`
    /// origin in this channel. Terminal -- retrying never helps.
    #[error("this attachment's reference does not resolve to a usable origin")]
    AttachmentInvalid,
    /// This account holds no live scoped session with any peer in this
    /// room at all ([`ScopedRoomSessionClient::connected_peers`] returned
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
    /// A step of the fetch outlived its deadline
    /// (`crate::attachment_fetch_deadline`): the fetch ended instead of
    /// hanging, and may be retried.
    #[error("the fetch's {0} step did not finish in time")]
    Stalled(AttachmentFetchPhase),
    /// The phone's background window expired, so the transfer stopped where it was. It waits
    /// for its holder and starts again from the verified prefix once the app is back.
    #[error("the phone paused this transfer when its background time ran out")]
    Paused,
}

/// Why one holder's own transfer of a range failed, after it was asked for
/// a permit -- see this module's own "Several holders at once" doc. Never
/// itself a reason to stop trying other holders;
/// [`ScopedAttachmentFetchError::EveryTransferFailed`] only surfaces this as
/// the *last* one, once every holder is dropped.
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
    /// Every pooled blob connection this account may hold is in use by
    /// another fetch. The holder is fine; the request waits and is retried.
    #[error("the blob connection pool is full")]
    PoolFull,
    /// The provider refused [`iroh_blobs::ALPN`] in the handshake (D7,
    /// `PeerLacksProtocol`): its build needs to update.
    #[error("the provider's endpoint does not speak iroh-blobs; it needs to update")]
    PeerLacksProtocol,
    #[error(transparent)]
    Blob(#[from] BlobStoreError),
}

/// The Space-avatar counterpart of [`ScopedAttachmentFetchOutcome`] (ADR
/// 0055 plan slice S24b, decision 22): the avatar has no channel or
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
    /// 2026-11-29 covers, [`fetch_scoped_cover_ciphertext`]: the subject
    /// has no cover set.
    #[error("room {0:?} has no cover set there")]
    NoCover(RoomId),
    /// P-PRESENCE-SCALE section 3, [`fetch_scoped_member_photo_ciphertext`]:
    /// the member shows no photo in the Space, or this device holds no card
    /// of it.
    #[error("room {room_id:?} member {account_id:?} shows no photo")]
    NoMemberPhoto {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// [`fetch_scoped_bot_commands_ciphertext`]: the member's card names no command list, or
    /// this device holds no card of it.
    #[error("room {room_id:?} member {account_id:?} names no command list")]
    NoBotCommands {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// Soundboard, [`fetch_space_sound_clip`]: `sound_id` names no live
    /// sound of the Space.
    #[error("room {room_id:?} has no live sound {sound_id:?}")]
    NoSound {
        room_id: RoomId,
        sound_id: RoomOperationId,
    },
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
    /// A step of the fetch outlived its deadline
    /// (`crate::attachment_fetch_deadline`): the fetch ended instead of
    /// hanging, and may be retried.
    #[error("the fetch's {0} step did not finish in time")]
    Stalled(AttachmentFetchPhase),
    /// The phone's background window expired; see [`ScopedAttachmentFetchError::Paused`].
    #[error("the phone paused this transfer when its background time ran out")]
    Paused,
}

/// How the shared holder swarm and custody install fail, once an entry point's own resolution
/// succeeded; each entry point maps it into its own error type (`From` below).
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
    #[error("the fetch's {0} step did not finish in time")]
    Stalled(AttachmentFetchPhase),
    #[error("the phone paused this transfer when its background time ran out")]
    Paused,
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
            ScopedCiphertextFetchError::Stalled(phase) => Self::Stalled(phase),
            ScopedCiphertextFetchError::Paused => Self::Paused,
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
            ScopedCiphertextFetchError::Stalled(phase) => Self::Stalled(phase),
            ScopedCiphertextFetchError::Paused => Self::Paused,
        }
    }
}

/// The ciphertext identity the holder swarm downloads and verifies against, built by each entry
/// point from its own resolution (a message's reference, the Space avatar, a member photo).
#[derive(Clone, Copy)]
struct ExpectedScopedCiphertext {
    content_id: ContentId,
    ciphertext_blob_hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
}

/// One fetch per [`ContentId`] at a time, shared by every fetch of the account (one instance
/// lives on [`crate::AccountNetworkRuntime`]): a second fetch of the same file waits rather
/// than downloading and pinning it twice, then re-resolves, so it ends `AlreadyAvailable` after
/// a success and becomes the next attempt after a failure. An entry is dropped as soon as
/// nothing holds it.
#[derive(Default)]
pub(crate) struct ScopedAttachmentFetchGuards {
    locks: std::sync::Mutex<HashMap<ContentId, Arc<tokio::sync::Mutex<()>>>>,
    /// Test round #14: one DM file fetch at a time refreshes a sender's manifest.
    pub(crate) peer_refresh: tokio::sync::Mutex<()>,
    /// The fetches a person asked for (a download, a preview, an avatar or a photo) running now,
    /// which a Space mirror's own fetches wait out (`crate::scoped_room::MirrorFiles`).
    pub(crate) foreground: Arc<ForegroundFetches>,
}

/// How many fetches a person asked for are running, so background work goes after them: a
/// Space mirror starts none while one runs and drops its own when one starts.
#[derive(Default)]
pub(crate) struct ForegroundFetches {
    active: std::sync::atomic::AtomicUsize,
    changed: tokio::sync::Notify,
}

impl ForegroundFetches {
    /// Marks one foreground fetch running until the returned guard drops.
    pub(crate) fn begin(&self) -> ForegroundFetch<'_> {
        self.active
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.changed.notify_waiters();
        ForegroundFetch(self)
    }

    pub(crate) fn busy(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::Acquire) > 0
    }

    /// Returns once [`Self::busy`] is `busy`.
    pub(crate) async fn until(&self, busy: bool) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.busy() == busy {
                return;
            }
            changed.await;
        }
    }
}

/// One running foreground fetch (see [`ForegroundFetches::begin`]).
pub(crate) struct ForegroundFetch<'a>(&'a ForegroundFetches);

impl Drop for ForegroundFetch<'_> {
    fn drop(&mut self) {
        self.0
            .active
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        self.0.changed.notify_waiters();
    }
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

/// ADR 0055 plan slice S23c2b, decision 21: downloads one attachment
/// this device has not fetched yet. See this module's own doc for the full
/// shape; `pub(crate)` because only [`crate::AccountAttachmentFetcher::fetch_scoped_attachment`]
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
    scoped_room_sessions: &ScopedRoomSessionClient,
    guards: &ScopedAttachmentFetchGuards,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    origin_operation_id: RoomOperationId,
    intent: &AttachmentFetchIntent,
) -> Result<ScopedAttachmentFetchOutcome, ScopedAttachmentFetchError> {
    let reference = crate::run_store_work(|| {
        resolve_not_downloaded_reference(
            &app,
            device,
            room_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
            intent,
        )
    })?;
    let content_id = reference.content_id;
    let _guard = guards.acquire(content_id).await;
    // Re-resolve after the wait: see `ScopedAttachmentFetchGuards`'s own
    // doc -- a sibling fetch for this exact content id may have already
    // finished, successfully or not, while this call was waiting for it.
    let reference = crate::run_store_work(|| {
        resolve_not_downloaded_reference(
            &app,
            device,
            room_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
            intent,
        )
    })?;

    let expected = ExpectedScopedCiphertext {
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
    };
    let now_ms = hub_core::time::unix_now_ms().unwrap_or(u64::MAX);
    let created_at_ms = crate::run_store_work(|| {
        app.scoped_rooms()
            .scoped_message_view(device, room_id, channel_id, create_operation_id)
            .ok()
            .flatten()
            .map(|view| view.created_at_ms)
    });
    let wait_for_neighbour =
        created_at_ms.is_some_and(|created| waits_for_a_neighbour(intent, created, now_ms));
    let _progress = app
        .attachment_downloads
        .track(crate::RunningAttachmentDownload {
            file: crate::AttachmentDownloadFile::Space(origin_operation_id),
            ciphertext_blob_hash: reference.ciphertext_blob_hash,
            ciphertext_bytes: reference.ciphertext_bytes,
        });
    let started = std::time::Instant::now();
    tracing::info!(
        bytes = reference.ciphertext_bytes,
        "scoped attachment fetch: started"
    );
    let fetched = fetch_and_keep(
        &app,
        endpoint,
        blobs,
        scoped_room_sessions,
        room_id,
        origin_operation_id,
        &expected,
        reference.origin_account_id,
        // SW-4b: the device that uploaded it, asked first; only an order, so an unreadable
        // one asks in the ordinary order.
        || {
            crate::run_store_work(|| {
                app.scoped_rooms()
                    .attachment_origin_device(origin_operation_id)
            })
            .ok()
            .flatten()
        },
        wait_for_neighbour,
        || {
            require_still_referenced(
                &app,
                device,
                room_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
                intent,
            )
        },
    )
    .await;
    let (custody, provider_account_id) = match fetched {
        Ok(fetched) => fetched,
        Err(error) => {
            tracing::info!(
                bytes = reference.ciphertext_bytes,
                elapsed = ?started.elapsed(),
                ?error,
                "scoped attachment fetch: failed"
            );
            return Err(error);
        }
    };
    tracing::info!(
        bytes = reference.ciphertext_bytes,
        elapsed = ?started.elapsed(),
        "scoped attachment fetch: finished"
    );
    let own = matches!(
        custody,
        PhysicalBlobOwnerKind::ScopedAttachment(_)
            | PhysicalBlobOwnerKind::ScopedAttachmentMirror(_)
    );
    // A mirror serves every file of its Space whatever the contribution settings say
    // (`crate::content_serve`), so it says it holds this one (test 0.0.1 #211).
    if provider_account_id.is_some()
        && (own || reshares_copies(&app) || app.scoped_rooms().is_mirrored(room_id))
    {
        app.scoped_rooms()
            .announce_attachment_held(room_id, channel_id, content_id);
    }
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
    #[cfg(any(test, feature = "swarm-hooks"))]
    let _timer = crate::scoped_room::metrics::Timer::start(
        crate::scoped_room::metrics::Phase::AttachmentFetch,
    );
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
    // The newcomer rule: a risky file a newcomer on probation sent is not
    // downloaded, judged by its declared name and type (its bytes are judged
    // again by the desktop's preview and save of a file already held).
    if crate::newcomer_risky_file(&reference.file_name, &reference.media_type, None) {
        let scoped = app.scoped_rooms();
        let view = scoped
            .scoped_message_view(device, room_id, channel_id, create_operation_id)?
            .ok_or(ScopedAttachmentFetchError::MessageNotFound)?;
        if scoped
            .newcomer_holds_files(room_id, &view)
            .map_err(ScopedProjectionError::from)?
        {
            return Err(ScopedAttachmentFetchError::NewcomerFileHeld);
        }
    }
    Ok(reference)
}

/// Whether the file a transfer brought in is still wanted here, just before it is kept: its
/// message, or another shown one, still references it, and this account still reads the channel.
/// A message whose newest revision is not derived yet keeps its files, which an edit never changes.
fn require_still_referenced(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    origin_operation_id: RoomOperationId,
    intent: &AttachmentFetchIntent,
) -> Result<(), ScopedAttachmentFetchError> {
    match resolve_reviewed_reference(
        app,
        device,
        room_id,
        channel_id,
        create_operation_id,
        origin_operation_id,
        intent,
    ) {
        Ok(_) | Err(ScopedAttachmentFetchError::ReferenceUnresolved) => Ok(()),
        Err(_)
            if app
                .scoped_rooms()
                .attachment_still_shown(room_id, channel_id, origin_operation_id)
                .unwrap_or(false) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Whether the Space image, command list or sound a transfer brought in is still wanted here:
/// `current`, resolved afresh, still names `fetched`. `gone` is the error when it names another.
fn require_still_current(
    current: Result<ContentId, ScopedSpaceAvatarFetchError>,
    fetched: ContentId,
    gone: ScopedSpaceAvatarFetchError,
) -> Result<(), ScopedSpaceAvatarFetchError> {
    match current {
        Ok(content_id) if content_id == fetched => Ok(()),
        Err(ScopedSpaceAvatarFetchError::AlreadyAvailable) => Ok(()),
        Ok(_) => Err(gone),
        Err(error) => Err(error),
    }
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
pub(crate) fn resolve_reviewed_reference(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    origin_operation_id: RoomOperationId,
    intent: &AttachmentFetchIntent,
) -> Result<ScopedMessageAttachmentReference, ScopedAttachmentFetchError> {
    let reference = current_reference(
        app,
        device,
        room_id,
        channel_id,
        create_operation_id,
        origin_operation_id,
    )?;
    intent.validate(&AttachmentFetchMetadata::from(&reference))?;
    match reference.state {
        ScopedAttachmentState::Pending => {
            return Err(ScopedAttachmentFetchError::AttachmentPending);
        }
        ScopedAttachmentState::Invalid => {
            return Err(ScopedAttachmentFetchError::AttachmentInvalid);
        }
        ScopedAttachmentState::Available
        | ScopedAttachmentState::NotDownloaded
        | ScopedAttachmentState::Waiting(_) => {}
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

/// The reference `create_operation_id`'s current content names for
/// `origin_operation_id`, as this device resolves it now, before any intent
/// is checked: what a fetch no person reviewed -- a Space mirror's -- takes
/// its intent from.
pub(crate) fn current_reference(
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
        | ScopedMessageContent::Malformed
        | ScopedMessageContent::NeedsNewerVersion => {
            return Err(ScopedAttachmentFetchError::ReferenceUnresolved);
        }
        ScopedMessageContent::Available { attachments, .. } => attachments,
    };
    attachments
        .into_iter()
        .find(|attachment| attachment.origin_operation_id == origin_operation_id)
        .ok_or(ScopedAttachmentFetchError::AttachmentNotReferenced)
}

/// ADR 0055 plan slice S24b, decision 22: downloads `room_id`'s
/// current Space avatar ciphertext, the same shape
/// [`fetch_scoped_attachment_ciphertext`] already uses -- per-content-id
/// guard, "try every connected peer", the GET itself, custody install -- but
/// resolving the ciphertext identity to fetch from
/// [`crate::scoped_room::ScopedRoomUseCases::current_space_avatar_reference`]
/// (the avatar's own local-authority resolution, no referencing message to
/// decrypt) rather than a message's own attachment reference. `pub(crate)`
/// for the identical reason [`fetch_scoped_attachment_ciphertext`] is: only
/// [`crate::AccountAttachmentFetcher::fetch_scoped_space_avatar`] shares
/// `guards` correctly across every fetch this account ever runs.
pub(crate) async fn fetch_scoped_space_avatar_ciphertext(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionClient,
    guards: &ScopedAttachmentFetchGuards,
    room_id: RoomId,
) -> Result<ScopedSpaceAvatarFetchOutcome, ScopedSpaceAvatarFetchError> {
    let reference = crate::run_store_work(|| resolve_undownloaded_space_avatar(&app, room_id))?;
    let content_id = reference.content_id;
    let _guard = guards.acquire(content_id).await;
    // Re-resolve after the wait: see `ScopedAttachmentFetchGuards`'s own
    // doc -- a sibling fetch for this exact content id may have already
    // finished, successfully or not, while this call was waiting for it.
    let reference = crate::run_store_work(|| resolve_undownloaded_space_avatar(&app, room_id))?;

    let expected = ExpectedScopedCiphertext {
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
    };
    let (_, provider_account_id) = fetch_and_keep(
        &app,
        endpoint,
        blobs,
        scoped_room_sessions,
        room_id,
        reference.avatar_operation_id,
        &expected,
        reference.author_account_id,
        || None,
        false,
        || {
            require_still_current(
                resolve_undownloaded_space_avatar(&app, room_id).map(|current| current.content_id),
                expected.content_id,
                ScopedSpaceAvatarFetchError::NoAvatar(room_id),
            )
        },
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

/// P-PRESENCE-SCALE section 3: downloads the photo the member `account_id`
/// shows in `room_id`, as [`fetch_scoped_space_avatar_ciphertext`] downloads
/// the Space avatar: resolved from the member's card in local state alone,
/// asked of the member's own devices first, its bytes verified against the
/// hash the card names, and kept as a copy this device serves in turn
/// (`crate::scoped_room`'s member profiles, "Photos"). The errors are the
/// avatar's, [`ScopedSpaceAvatarFetchError::NoMemberPhoto`] standing for
/// its `NoAvatar`.
pub(crate) async fn fetch_scoped_member_photo_ciphertext(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionClient,
    guards: &ScopedAttachmentFetchGuards,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<(), ScopedSpaceAvatarFetchError> {
    let reference =
        crate::run_store_work(|| resolve_undownloaded_member_photo(&app, room_id, account_id))?;
    let _guard = guards.acquire(reference.content_id).await;
    // Re-resolved after the wait, as for the Space avatar.
    let reference =
        crate::run_store_work(|| resolve_undownloaded_member_photo(&app, room_id, account_id))?;
    let expected = ExpectedScopedCiphertext {
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.photo.hash,
        ciphertext_bytes: u64::from(reference.photo.bytes),
    };
    fetch_and_keep(
        &app,
        endpoint,
        blobs,
        scoped_room_sessions,
        room_id,
        reference.origin_operation_id(),
        &expected,
        Some(account_id),
        || None,
        false,
        || {
            require_still_current(
                resolve_undownloaded_member_photo(&app, room_id, account_id)
                    .map(|current| current.content_id),
                expected.content_id,
                ScopedSpaceAvatarFetchError::NoMemberPhoto {
                    room_id,
                    account_id,
                },
            )
        },
    )
    .await?;
    if let Ok(Some(identity)) = app.store().local_identity() {
        let _ = app.publish_state_invalidation(
            identity.account_id(),
            [StateInvalidationScope::SpaceMemberProfile {
                room_id,
                account_id,
            }],
        );
    }
    Ok(())
}

/// Soundboard (2026-11-18 design, 2.4): downloads the clip of live sound
/// `sound_id` of `room_id`, as [`fetch_scoped_space_avatar_ciphertext`]
/// downloads the avatar: resolved from the sound's signed record alone,
/// asked of the session peers that announced it in `SoundHave` first, then
/// of the uploader's devices, its bytes verified against the record's hash
/// and byte count, and kept as a copy this device serves in turn. The clip
/// is then decoded once before it is announced
/// (`crate::scoped_room::ScopedRoomUseCases::accept_fetched_space_sound`);
/// one that does not decode is released and refused as
/// [`crate::ScopedRoomError::SoundClip`]. The errors are the avatar's,
/// [`ScopedSpaceAvatarFetchError::NoSound`] standing for its `NoAvatar`.
pub(crate) async fn fetch_space_sound_clip(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionClient,
    guards: &ScopedAttachmentFetchGuards,
    room_id: RoomId,
    sound_id: RoomOperationId,
) -> Result<(), ScopedSpaceAvatarFetchError> {
    let reference =
        crate::run_store_work(|| resolve_undownloaded_space_sound(&app, room_id, sound_id))?;
    let _guard = guards.acquire(reference.content_id).await;
    // Re-resolved after the wait, as for the Space avatar.
    let reference =
        crate::run_store_work(|| resolve_undownloaded_space_sound(&app, room_id, sound_id))?;
    let expected = ExpectedScopedCiphertext {
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.blob_hash,
        ciphertext_bytes: reference.bytes,
    };
    fetch_and_keep(
        &app,
        endpoint,
        blobs,
        scoped_room_sessions,
        room_id,
        sound_id,
        &expected,
        Some(reference.uploader_account_id),
        || None,
        false,
        || {
            require_still_current(
                resolve_undownloaded_space_sound(&app, room_id, sound_id)
                    .map(|current| current.content_id),
                expected.content_id,
                ScopedSpaceAvatarFetchError::NoSound { room_id, sound_id },
            )
        },
    )
    .await?;
    let now_ms = system_now_ms()?;
    app.scoped_rooms()
        .accept_fetched_space_sound(blobs, room_id, sound_id, now_ms)
        .await?;
    wake_space_projection(&app, room_id);
    Ok(())
}

/// The Space sound counterpart of [`resolve_undownloaded_space_avatar`].
fn resolve_undownloaded_space_sound(
    app: &Arc<HubApp>,
    room_id: RoomId,
    sound_id: RoomOperationId,
) -> Result<crate::scoped_room::ScopedSpaceSoundReference, ScopedSpaceAvatarFetchError> {
    let reference = app
        .scoped_rooms()
        .space_sound_reference(room_id, sound_id)?
        .ok_or(ScopedSpaceAvatarFetchError::NoSound { room_id, sound_id })?;
    if reference.available {
        return Err(ScopedSpaceAvatarFetchError::AlreadyAvailable);
    }
    Ok(reference)
}

/// The member photo counterpart of [`resolve_undownloaded_space_avatar`].
/// Downloads the command list the member `account_id`'s card in `room_id` names
/// (docs/design/bot-accounts.md), as [`fetch_scoped_member_photo_ciphertext`] downloads its
/// photo: resolved from local state alone, asked of the member's own devices first, its bytes
/// verified against the hash the card names, and kept as a copy this device serves in turn.
pub(crate) async fn fetch_scoped_bot_commands_ciphertext(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionClient,
    guards: &ScopedAttachmentFetchGuards,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<(), ScopedSpaceAvatarFetchError> {
    let reference =
        crate::run_store_work(|| resolve_undownloaded_bot_commands(&app, room_id, account_id))?;
    let _guard = guards.acquire(reference.content_id).await;
    // Re-resolved after the wait, as for the Space avatar.
    let reference =
        crate::run_store_work(|| resolve_undownloaded_bot_commands(&app, room_id, account_id))?;
    let expected = ExpectedScopedCiphertext {
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.commands.hash,
        ciphertext_bytes: u64::from(reference.commands.bytes),
    };
    fetch_and_keep(
        &app,
        endpoint,
        blobs,
        scoped_room_sessions,
        room_id,
        reference.origin_operation_id(),
        &expected,
        Some(account_id),
        || None,
        false,
        || {
            require_still_current(
                resolve_undownloaded_bot_commands(&app, room_id, account_id)
                    .map(|current| current.content_id),
                expected.content_id,
                ScopedSpaceAvatarFetchError::NoBotCommands {
                    room_id,
                    account_id,
                },
            )
        },
    )
    .await?;
    if let Ok(Some(identity)) = app.store().local_identity() {
        let _ = app.publish_state_invalidation(
            identity.account_id(),
            [StateInvalidationScope::SpaceMemberProfile {
                room_id,
                account_id,
            }],
        );
    }
    Ok(())
}

/// The command list counterpart of [`resolve_undownloaded_member_photo`].
fn resolve_undownloaded_bot_commands(
    app: &Arc<HubApp>,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<crate::scoped_room::ScopedBotCommandsReference, ScopedSpaceAvatarFetchError> {
    let reference = app
        .scoped_rooms()
        .bot_commands_reference(room_id, account_id)?
        .ok_or(ScopedSpaceAvatarFetchError::NoBotCommands {
            room_id,
            account_id,
        })?;
    if reference.available {
        return Err(ScopedSpaceAvatarFetchError::AlreadyAvailable);
    }
    Ok(reference)
}

fn resolve_undownloaded_member_photo(
    app: &Arc<HubApp>,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<crate::scoped_room::ScopedMemberPhotoReference, ScopedSpaceAvatarFetchError> {
    let reference = app
        .scoped_rooms()
        .member_photo_reference(room_id, account_id)?
        .ok_or(ScopedSpaceAvatarFetchError::NoMemberPhoto {
            room_id,
            account_id,
        })?;
    if reference.available {
        return Err(ScopedSpaceAvatarFetchError::AlreadyAvailable);
    }
    Ok(reference)
}

/// The avatar counterpart of [`resolve_not_downloaded_reference`]: resolves
/// `room_id`'s current avatar from local state alone (never the network)
/// through
/// [`crate::scoped_room::ScopedRoomUseCases::current_space_avatar_reference`],
/// and requires it to exist and be not-yet-downloaded -- the same "local
/// state is the authority" discipline, and the same "resolve fresh on every
/// call, including after the concurrency guard" pattern
/// [`fetch_scoped_space_avatar_ciphertext`] uses it for.
/// 2026-11-29 covers: downloads `slot`'s current cover ciphertext in
/// `room_id`, as [`fetch_scoped_space_avatar_ciphertext`] downloads the
/// avatar: resolved from the record that set it, asked of the connected
/// peers and then of its author, verified against the record and kept as a
/// copy this device serves in turn. The errors are the avatar's,
/// [`ScopedSpaceAvatarFetchError::NoCover`] standing for its `NoAvatar`.
pub(crate) async fn fetch_scoped_cover_ciphertext(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionClient,
    guards: &ScopedAttachmentFetchGuards,
    room_id: RoomId,
    slot: hub_crypto::CoverSlot,
) -> Result<(), ScopedSpaceAvatarFetchError> {
    let reference = crate::run_store_work(|| resolve_undownloaded_cover(&app, room_id, slot))?;
    let _guard = guards.acquire(reference.content_id).await;
    // Re-resolved after the wait, as for the Space avatar.
    let reference = crate::run_store_work(|| resolve_undownloaded_cover(&app, room_id, slot))?;
    let expected = ExpectedScopedCiphertext {
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
    };
    fetch_and_keep(
        &app,
        endpoint,
        blobs,
        scoped_room_sessions,
        room_id,
        reference.operation_id,
        &expected,
        reference.author_account_id,
        || None,
        false,
        || {
            require_still_current(
                resolve_undownloaded_cover(&app, room_id, slot).map(|current| current.content_id),
                expected.content_id,
                ScopedSpaceAvatarFetchError::NoCover(room_id),
            )
        },
    )
    .await?;
    wake_space_projection(&app, room_id);
    Ok(())
}

fn resolve_undownloaded_cover(
    app: &Arc<HubApp>,
    room_id: RoomId,
    slot: hub_crypto::CoverSlot,
) -> Result<crate::scoped_room::ScopedCoverReference, ScopedSpaceAvatarFetchError> {
    let reference = app
        .scoped_rooms()
        .current_cover_reference(room_id, slot)?
        .ok_or(ScopedSpaceAvatarFetchError::NoCover(room_id))?;
    if reference.available {
        return Err(ScopedSpaceAvatarFetchError::AlreadyAvailable);
    }
    Ok(reference)
}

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

/// Runs [`fetch_from_a_connected_peer`]; when no connected holder delivered it
/// (`NoConnectedPeer`, `EveryPeerRefused`, or `EveryTransferFailed`: a cached copy's holder may
/// pause its transfer mid-way), dials the holder and asks it first in one more swarm (ADR 0055
/// S27). Verified ranges already here stay, so the retry asks only for what is missing. A file lives only on the device that uploaded it
/// (SW-4b), so the holder account is dialed by device: `uploader_device_id` first, then its
/// other active devices in manifest order, each asked once, all within
/// [`TARGETED_DIAL_DEADLINE`]; with no device known, the account itself. No device is asked
/// twice, so a source that failed verification is never asked again. Without a holder, or when
/// no retry gets further, the original error is returned unchanged; otherwise the error of the
/// attempt that got furthest ([`holder_reach`]).
// Every parameter is a distinct piece the fetch threads through.
#[allow(clippy::too_many_arguments)]
async fn fetch_with_targeted_retry(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionClient,
    room_id: RoomId,
    origin_operation_id: RoomOperationId,
    expected: &ExpectedScopedCiphertext,
    holder_account_id: Option<AccountId>,
    uploader_device_id: Option<DeviceId>,
    wait_for_neighbour: bool,
    reservation: &Arc<BlobDownloadReservation>,
) -> Result<(VerifiedSpaceBlobDownload, Option<AccountId>), ScopedCiphertextFetchError> {
    let swarm = ConnectedHolders {
        app,
        endpoint,
        blobs,
        sessions: scoped_room_sessions,
        room_id,
        origin_operation_id,
        expected,
        author_account_id: holder_account_id,
        reservation,
    };
    let mut asked = BTreeSet::new();
    let mut first_attempt =
        fetch_from_a_connected_peer(&swarm, uploader_device_id, &mut asked).await;
    let Some(holder_account_id) =
        holder_account_id.filter(|_| holder_reach(&first_attempt).is_some())
    else {
        return first_attempt;
    };
    let author = app
        .scoped_rooms()
        .content_author_devices(room_id, holder_account_id, uploader_device_id)
        .unwrap_or_else(|error| {
            tracing::debug!(
                room = ?room_id,
                holder = ?holder_account_id,
                ?error,
                "scoped attachment fetch: the holder's devices could not be read"
            );
            ContentAuthorDevices::default()
        });
    if wait_for_neighbour && !author.own_account {
        match wait_for_a_neighbour(
            app,
            &swarm,
            room_id,
            expected,
            uploader_device_id,
            &mut asked,
            first_attempt,
        )
        .await
        {
            NeighbourOutcome::Settled(result) => return result,
            NeighbourOutcome::Continue(attempt) => first_attempt = attempt,
        }
    }
    // The service pin owns the whole asynchronous handoff, including a caller
    // paused between ensure and the permit retry. It remains bounded and is
    // released on success, refusal, error or cancellation of this future.
    // The dial is bounded by the session runtime's own establish deadline;
    // these bound the asks too, should that runtime not answer. A sibling's
    // session is held by the hold its dial answers with, then by each permit
    // request's own pin.
    let _service = if author.own_account {
        None
    } else {
        let Ok(Some(service)) = tokio::time::timeout(
            CONNECT_DEADLINE,
            scoped_room_sessions.acquire_service_demand(room_id, holder_account_id),
        )
        .await
        else {
            tracing::info!(
                room = ?room_id,
                holder = ?holder_account_id,
                "scoped attachment fetch: no session could be asked for to reach the holder"
            );
            return first_attempt;
        };
        Some(service)
    };
    let devices = author.devices;
    if devices.is_empty() {
        if author.own_account {
            return first_attempt;
        }
        if tokio::time::timeout(
            TARGETED_DIAL_DEADLINE,
            scoped_room_sessions.ensure_session_with(room_id, holder_account_id),
        )
        .await
        .is_err()
        {
            return first_attempt;
        }
        let retry = fetch_from_a_connected_peer(&swarm, uploader_device_id, &mut asked).await;
        return further(first_attempt, retry);
    }
    let mut left: Vec<DeviceId> = devices
        .into_iter()
        .filter(|device_id| !asked.contains(&(holder_account_id, *device_id)))
        .collect();
    let dial_deadline = tokio::time::Instant::now() + TARGETED_DIAL_DEADLINE;
    let mut furthest = first_attempt;
    while !left.is_empty() {
        let device_id = left.remove(0);
        if asked.contains(&(holder_account_id, device_id)) {
            continue;
        }
        let now = tokio::time::Instant::now();
        let devices_left = u32::try_from(left.len()).unwrap_or(u32::MAX);
        let share = dial_deadline.saturating_duration_since(now) / devices_left.saturating_add(1);
        let ensured = tokio::time::timeout(
            share,
            scoped_room_sessions.ensure_session_with_device(room_id, holder_account_id, device_id),
        )
        .await;
        if tokio::time::Instant::now() >= dial_deadline && ensured.is_err() {
            break;
        }
        if ensured != Ok(true) {
            continue;
        }
        let retry = fetch_from_a_connected_peer(&swarm, Some(device_id), &mut asked).await;
        if holder_reach(&retry).is_none() {
            return retry;
        }
        furthest = further(furthest, retry);
    }
    furthest
}

/// How far a fetch that every holder asked failed got, when dialing another holder may cure
/// it: none was connected (0), every one asked refused (1), or every granted transfer failed
/// (2). `None` for a success or a local fault, which another holder cannot change.
fn holder_reach<T>(attempt: &Result<T, ScopedCiphertextFetchError>) -> Option<u8> {
    match attempt {
        Err(ScopedCiphertextFetchError::NoConnectedPeer) => Some(0),
        Err(ScopedCiphertextFetchError::EveryPeerRefused(_)) => Some(1),
        Err(ScopedCiphertextFetchError::EveryTransferFailed(_)) => Some(2),
        _ => None,
    }
}

/// What waiting for a neighbour left the fetch doing.
enum NeighbourOutcome {
    /// The neighbour's announcement led to an answer the fetch ends with.
    Settled(Result<(VerifiedSpaceBlobDownload, Option<AccountId>), ScopedCiphertextFetchError>),
    /// No neighbour served it, so the fetch goes on to dial the author with this attempt.
    Continue(Result<(VerifiedSpaceBlobDownload, Option<AccountId>), ScopedCiphertextFetchError>),
}

/// Waits for a session peer to announce the file, then asks the connected peers once more
/// (see the module doc's "Neighbours first"). The first attempt is handed back unchanged
/// when no announcement comes.
async fn wait_for_a_neighbour(
    app: &Arc<HubApp>,
    swarm: &ConnectedHolders<'_>,
    room_id: RoomId,
    expected: &ExpectedScopedCiphertext,
    uploader_device_id: Option<DeviceId>,
    asked: &mut BTreeSet<(AccountId, DeviceId)>,
    first_attempt: Result<
        (VerifiedSpaceBlobDownload, Option<AccountId>),
        ScopedCiphertextFetchError,
    >,
) -> NeighbourOutcome {
    let wait = neighbour_wait(
        app.scoped_rooms().space_member_count(room_id),
        random_draw(),
    );
    if wait.is_zero() {
        return NeighbourOutcome::Continue(first_attempt);
    }
    let deadline = tokio::time::Instant::now() + wait;
    let manual_epoch = app.manual_attachment_fetch_epoch();
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(NEIGHBOUR_POLL).await;
        if app.manual_attachment_fetch_epoch() != manual_epoch {
            // A person wants a download now: give the slot back instead of
            // finishing this wait.
            return NeighbourOutcome::Continue(first_attempt);
        }
        let holders = app
            .scoped_rooms()
            .announced_attachment_holders(room_id, expected.content_id);
        if holders.is_empty() {
            continue;
        }
        asked.retain(|(account, _)| !holders.contains(account));
        let retry = fetch_from_a_connected_peer(swarm, uploader_device_id, asked).await;
        return match holder_reach(&retry) {
            None => NeighbourOutcome::Settled(retry),
            Some(_) => NeighbourOutcome::Continue(further(first_attempt, retry)),
        };
    }
    NeighbourOutcome::Continue(first_attempt)
}

/// Eight random bytes as a draw for [`neighbour_wait`] or a busy holder's rest, zero when
/// entropy fails.
fn random_draw() -> u64 {
    let mut bytes = [0_u8; 8];
    let mut entropy = OsEntropy;
    if entropy.fill(&mut bytes).is_err() {
        return 0;
    }
    u64::from_le_bytes(bytes)
}

/// `retry` unless it is curable and got no further than `earlier`, which then stands.
fn further<T>(
    earlier: Result<T, ScopedCiphertextFetchError>,
    retry: Result<T, ScopedCiphertextFetchError>,
) -> Result<T, ScopedCiphertextFetchError> {
    match (holder_reach(&earlier), holder_reach(&retry)) {
        (Some(before), Some(now)) if now <= before => earlier,
        _ => retry,
    }
}

/// What one swarm over the connected holders fetches, and from whom.
struct ConnectedHolders<'a> {
    app: &'a Arc<HubApp>,
    endpoint: &'a IrohEndpoint,
    blobs: &'a FilesystemBlobStore,
    sessions: &'a ScopedRoomSessionClient,
    room_id: RoomId,
    origin_operation_id: RoomOperationId,
    expected: &'a ExpectedScopedCiphertext,
    author_account_id: Option<AccountId>,
    reservation: &'a Arc<BlobDownloadReservation>,
}

/// See this module's own "Several holders at once" doc. Shared by the
/// attachment and Space-avatar fetch entry points (ADR 0055 plan slice
/// S24b): `expected` is the local authority either resolved for itself
/// before calling in, never a peer's own claim (see this module's own "The
/// reference is the authority, not the peer" doc, which applies identically
/// to an avatar's own resolved ciphertext identity). The peers that
/// announced the ciphertext are asked first, then the author's devices --
/// `first_device_id` before the others (SW-4b). Every holder in
/// `asked`, by account and device, is left out -- one a previous swarm of
/// this fetch already asked -- and every holder this swarm lists is added
/// to it: a swarm that ends without the ciphertext has asked each.
async fn fetch_from_a_connected_peer(
    holders: &ConnectedHolders<'_>,
    first_device_id: Option<DeviceId>,
    asked: &mut BTreeSet<(AccountId, DeviceId)>,
) -> Result<(VerifiedSpaceBlobDownload, Option<AccountId>), ScopedCiphertextFetchError> {
    let ConnectedHolders {
        app,
        endpoint,
        blobs,
        sessions,
        room_id,
        origin_operation_id,
        expected,
        author_account_id,
        reservation,
    } = *holders;
    let providers = within(
        AttachmentFetchPhase::Connect,
        CONNECT_DEADLINE,
        async { Ok(sessions.connected_attachment_providers(room_id).await) },
        ScopedCiphertextFetchError::Stalled,
    )
    .await?;
    let providers: Vec<ScopedAttachmentProvider> = providers
        .into_iter()
        .filter(|provider| !asked.contains(&(provider.account_id(), provider.device_id())))
        .collect();
    if providers.is_empty() {
        return Err(ScopedCiphertextFetchError::NoConnectedPeer);
    }
    let author_connected = author_account_id.is_none_or(|author| {
        providers
            .iter()
            .any(|provider| provider.account_id() == author)
    });
    let source = Arc::new(HolderSwarm {
        endpoint: endpoint.clone(),
        blobs: blobs.clone(),
        sessions: sessions.clone(),
        room_id,
        origin_operation_id,
        expected: *expected,
        connections: app.blob_connection_pool().clone(),
        permit_pacing: PermitPacing::shared(),
        rests: shared_holder_rests(),
        busy_patience: if author_connected {
            SWARM_BUSY_PATIENCE
        } else {
            BUSY_PATIENCE_BEFORE_AUTHOR
        },
        reservation: Arc::clone(reservation),
        stats: Mutex::default(),
        asked: Mutex::default(),
    });
    let announced = app
        .scoped_rooms()
        .announced_attachment_holders(room_id, expected.content_id);
    let mirrors = app.scoped_rooms().mirrored_peers(room_id);
    let mut ordered = holder_order_with_mirrors(
        providers,
        ScopedAttachmentProvider::account_id,
        &announced,
        author_account_id,
        &mirrors,
    );
    // SW-4b: the device that authored it goes before the author's other
    // devices, never before the peers that announced a copy.
    if let (Some(author), Some(first)) = (author_account_id, first_device_id)
        && let Some(position) = ordered
            .iter()
            .position(|provider| provider.account_id() == author && provider.device_id() == first)
        && let Some(group) = ordered
            .iter()
            .position(|provider| provider.account_id() == author)
    {
        ordered[group..=position].rotate_right(1);
    }
    let started = std::time::Instant::now();
    let held_before = blobs
        .space_blob_local_bytes(expected.ciphertext_blob_hash)
        .await
        .unwrap_or(0);
    let outcome = crate::attachment_swarm::fetch_from_holders(Arc::clone(&source), ordered).await;
    asked.extend(source.asked_holders());
    let whole = matches!(outcome, Ok(SwarmOutcome::Whole { .. }));
    let held_after = blobs
        .space_blob_local_bytes(expected.ciphertext_blob_hash)
        .await
        .unwrap_or(held_before);
    source.record(
        app,
        held_after.saturating_sub(held_before),
        started.elapsed(),
        whole,
    );
    match outcome? {
        SwarmOutcome::Whole { done, served_by } => {
            Ok((done, served_by.map(ScopedAttachmentProvider::account_id)))
        }
        SwarmOutcome::Exhausted(failures) => Err(exhausted_error(failures)),
    }
}

/// What the store already holds of `expected`, within the plan deadline
/// (`crate::attachment_fetch_deadline`).
/// What every entry point does once its own resolution succeeded: takes `expected` from the
/// blob store when it is complete here, else from the holders (`holder_account_id` and its
/// devices, `uploader` first), then keeps it. Returns the custody kept and the account that
/// served it, `None` when it was already here. `still_wanted` decides, under the physical-blob
/// barrier just before the owner is committed, whether the file is kept at all.
#[allow(clippy::too_many_arguments)]
async fn fetch_and_keep<E: From<ScopedCiphertextFetchError>>(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionClient,
    room_id: RoomId,
    origin_operation_id: RoomOperationId,
    expected: &ExpectedScopedCiphertext,
    holder_account_id: Option<AccountId>,
    uploader: impl FnOnce() -> Option<DeviceId>,
    wait_for_neighbour: bool,
    still_wanted: impl Fn() -> Result<(), E>,
) -> Result<(PhysicalBlobOwnerKind, Option<AccountId>), E> {
    // FT-08: the transfer holds the phone's background window, and a system expiry
    // drops it; the download stays due for its own resume path.
    let _transfer = app.begin_attachment_transfer();
    tokio::select! {
        biased;
        () = app.background_transfers().wait_paused() => {
            Err(ScopedCiphertextFetchError::Paused.into())
        }
        result = fetch_and_keep_inner(
            app,
            endpoint,
            blobs,
            scoped_room_sessions,
            room_id,
            origin_operation_id,
            expected,
            holder_account_id,
            uploader,
            wait_for_neighbour,
            still_wanted,
        ) => result,
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_and_keep_inner<E: From<ScopedCiphertextFetchError>>(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    scoped_room_sessions: &ScopedRoomSessionClient,
    room_id: RoomId,
    origin_operation_id: RoomOperationId,
    expected: &ExpectedScopedCiphertext,
    holder_account_id: Option<AccountId>,
    uploader: impl FnOnce() -> Option<DeviceId>,
    wait_for_neighbour: bool,
    still_wanted: impl Fn() -> Result<(), E>,
) -> Result<(PhysicalBlobOwnerKind, Option<AccountId>), E> {
    let custody = fetched_custody(app, expected.content_id, holder_account_id);
    let cache = matches!(
        &custody.kind,
        PhysicalBlobOwnerKind::ScopedAttachmentCopy(_)
    );
    let key = PhysicalBlobKey::from_bytes(*expected.ciphertext_blob_hash.as_bytes());
    let prepared = prepare_within_deadline(blobs, expected).await?;
    let reservation = Arc::new(match &prepared {
        SpaceBlobFetchPreparation::Local(_) => app
            .store()
            .reserve_present_blob(key, expected.ciphertext_bytes),
        SpaceBlobFetchPreparation::Remote(_) => {
            // A download that goes on charges the disk only for what is still to come.
            let held = blobs
                .resume_space_blob(expected.ciphertext_blob_hash, expected.ciphertext_bytes)
                .await;
            crate::run_store_work(|| {
                app.store()
                    .reserve_blob_download(key, expected.ciphertext_bytes, held, cache)
            })
            .map_err(ScopedCiphertextFetchError::from)?
        }
    });
    let (verified, provider_account_id) = match prepared {
        SpaceBlobFetchPreparation::Local(verified) => (verified, None),
        SpaceBlobFetchPreparation::Remote(_) => {
            fetch_with_targeted_retry(
                app,
                endpoint,
                blobs,
                scoped_room_sessions,
                room_id,
                origin_operation_id,
                expected,
                holder_account_id,
                uploader(),
                wait_for_neighbour,
                &reservation,
            )
            .await?
        }
    };
    let kind = custody.kind.clone();
    install_scoped_attachment_custody(
        app,
        blobs,
        expected.content_id,
        custody,
        expected.ciphertext_blob_hash,
        expected.ciphertext_bytes,
        &verified,
        &reservation,
        still_wanted,
    )
    .await?;
    Ok((kind, provider_account_id))
}

async fn prepare_within_deadline(
    blobs: &FilesystemBlobStore,
    expected: &ExpectedScopedCiphertext,
) -> Result<SpaceBlobFetchPreparation, ScopedCiphertextFetchError> {
    within(
        AttachmentFetchPhase::Plan,
        PLAN_DEADLINE,
        async {
            blobs
                .prepare_space_blob_fetch(expected.ciphertext_blob_hash, expected.ciphertext_bytes)
                .await
                .map_err(ScopedCiphertextFetchError::from)
        },
        ScopedCiphertextFetchError::Stalled,
    )
    .await
}

/// The order holders are asked in (P-ATTACHMENT-SWARM): the peers that
/// `announced` the ciphertext, then the author's devices, since an author
/// always keeps its own upload, then every other connected peer, each group
/// as listed.
#[cfg(test)]
fn holder_order<P: Copy>(
    providers: Vec<P>,
    account_of: impl Fn(P) -> AccountId,
    announced: &BTreeSet<AccountId>,
    author_account_id: Option<AccountId>,
) -> Vec<P> {
    holder_order_with_mirrors(
        providers,
        account_of,
        announced,
        author_account_id,
        &BTreeSet::new(),
    )
}

fn holder_order_with_mirrors<P: Copy>(
    mut providers: Vec<P>,
    account_of: impl Fn(P) -> AccountId,
    announced: &BTreeSet<AccountId>,
    author_account_id: Option<AccountId>,
    mirrors: &BTreeSet<AccountId>,
) -> Vec<P> {
    providers.sort_by_key(|provider| {
        let account_id = account_of(*provider);
        let rank = if announced.contains(&account_id) {
            0
        } else if Some(account_id) == author_account_id {
            1
        } else {
            2
        };
        (rank, !mirrors.contains(&account_id))
    });
    providers
}

/// Whether this device serves the copies it keeps of others' attachments
/// now, by its contribution settings (test round 1, T38): what an
/// announcement of a fetched copy promises.
fn reshares_copies(app: &HubApp) -> bool {
    app.store()
        .content_resource_policy()
        .get()
        .is_ok_and(|current| {
            let policy = current.policy;
            policy.enabled && !policy.paused && policy.max_upload_bytes_per_second > 0
        })
}

/// Why one holder could not deliver a range.
enum HolderFailure {
    /// Its permit request failed or was refused: no transfer was attempted.
    Refused(ScopedAttachmentPermitRequestError),
    Transfer(ScopedAttachmentTransferError),
}

/// What a fetch whose holders were all dropped reports (see this module's
/// own "Several holders at once" doc): the last transfer failure when any
/// transfer was attempted, otherwise the last refusal.
fn exhausted_error(failures: Vec<SwarmFailure<HolderFailure>>) -> ScopedCiphertextFetchError {
    let mut last_refusal = None;
    let mut last_transfer = None;
    for failure in failures {
        match failure {
            SwarmFailure::Source(HolderFailure::Refused(error)) => last_refusal = Some(error),
            SwarmFailure::Source(HolderFailure::Transfer(error)) => last_transfer = Some(error),
        }
    }
    match (last_transfer, last_refusal) {
        (Some(error), _) => ScopedCiphertextFetchError::EveryTransferFailed(error),
        (None, Some(error)) => ScopedCiphertextFetchError::EveryPeerRefused(error),
        // Ranges kept arriving, yet the ciphertext never came whole.
        (None, None) => ScopedCiphertextFetchError::EveryTransferFailed(
            ScopedAttachmentTransferError::Blob(BlobStoreError::IncompleteDownload),
        ),
    }
}

/// One ciphertext's connected holders, for [`swarm::fetch_from_holders`].
struct HolderSwarm {
    endpoint: IrohEndpoint,
    blobs: FilesystemBlobStore,
    sessions: ScopedRoomSessionClient,
    room_id: RoomId,
    origin_operation_id: RoomOperationId,
    expected: ExpectedScopedCiphertext,
    /// The account's blob connections, one per holder endpoint, which every fetch reuses
    /// (P7 5.4).
    connections: hub_net::BlobConnectionPool,
    /// When each holder session may answer its next permit request (P7 5.3),
    /// the one pacer every fetch shares.
    permit_pacing: &'static PermitPacing,
    /// The busy holders' rests, the one book every fetch shares.
    rests: &'static HolderRests<(AccountId, DeviceId)>,
    /// How long this swarm goes on while its holders only answer busy.
    busy_patience: Duration,
    /// What the download still reserves on disk, less each range it stored.
    reservation: Arc<BlobDownloadReservation>,
    /// What its delivered spans took (#213).
    stats: Mutex<SwarmStats>,
    /// The holders an attempt was actually spawned for, so a later attempt
    /// only skips holders that were asked.
    asked: Mutex<BTreeSet<(AccountId, DeviceId)>>,
}

/// The next permit request each holder session may receive (P7 5.3): one
/// every 83 ms, at most [`PERMIT_REQUESTS_PER_SECOND`] in any second. One
/// pacer is shared by every fetch in the process, keyed by holder, so thirty
/// concurrent fetches cannot together send thirty times the limit.
#[derive(Default)]
struct PermitPacing(Mutex<BTreeMap<(AccountId, DeviceId), tokio::time::Instant>>);

impl PermitPacing {
    /// The one pacer every fetch shares.
    fn shared() -> &'static Self {
        static SHARED: OnceLock<PermitPacing> = OnceLock::new();
        SHARED.get_or_init(PermitPacing::default)
    }

    /// When a permit request to `key` may go, booking the next slot. A
    /// holder whose booked slot has passed is forgotten first: a request for
    /// it would start at `now` anyway, and the map then holds only the
    /// holders asked in the last interval.
    fn schedule(&self, key: (AccountId, DeviceId)) -> tokio::time::Instant {
        let interval =
            Duration::from_nanos(u64::from(1_000_000_000_u32 / PERMIT_REQUESTS_PER_SECOND));
        let now = tokio::time::Instant::now();
        let mut pacing = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        pacing.retain(|_, slot| *slot > now);
        let next = pacing.entry(key).or_insert(now);
        let at = (*next).max(now);
        *next = at + interval;
        at
    }

    /// Waits for this holder session's permit slot.
    async fn wait(&self, key: (AccountId, DeviceId)) {
        tokio::time::sleep_until(self.schedule(key)).await;
    }
}

/// The rests of the holders that answered busy, which every fetch in the process shares.
fn shared_holder_rests() -> &'static HolderRests<(AccountId, DeviceId)> {
    static SHARED: OnceLock<HolderRests<(AccountId, DeviceId)>> = OnceLock::new();
    SHARED.get_or_init(HolderRests::default)
}

/// What one swarm's delivered ranges took, for [`crate::AttachmentTransferStats`].
#[derive(Default)]
struct SwarmStats {
    spans: u32,
    /// Their time, each from its permit request to its last byte.
    span_time: std::time::Duration,
    holders: BTreeSet<(AccountId, DeviceId)>,
    direct: bool,
    relay: bool,
    rtt: Option<std::time::Duration>,
    /// Attempts that ended without delivering and were planned again.
    retries: u32,
    /// Attempts that stopped making progress.
    stalls: u32,
}

impl HolderSwarm {
    /// `holder` delivered a range in `took` over `connection`: counts it, with the transport
    /// and round trip of the connection's selected path.
    fn note_range(
        &self,
        holder: ScopedAttachmentProvider,
        connection: &iroh::endpoint::Connection,
        took: std::time::Duration,
    ) {
        let paths = connection.paths();
        let selected = paths.iter().find(|path| path.is_selected());
        let rtt = selected.as_ref().and_then(|path| connection.rtt(path.id()));
        let mut stats = self.stats.lock().unwrap_or_else(PoisonError::into_inner);
        stats.spans = stats.spans.saturating_add(1);
        stats.span_time = stats.span_time.saturating_add(took);
        stats
            .holders
            .insert((holder.account_id(), holder.device_id()));
        match &selected {
            Some(path) if path.is_ip() => stats.direct = true,
            Some(path) if path.is_relay() => stats.relay = true,
            _ => {}
        }
        stats.rtt = match (stats.rtt, rtt) {
            (Some(known), Some(new)) => Some(known.min(new)),
            (known, new) => known.or(new),
        };
    }

    /// Waits until `holder`'s session may answer its next permit request: at
    /// most [`PERMIT_REQUESTS_PER_SECOND`] in any second (P7 5.3).
    async fn pace_permit(&self, holder: ScopedAttachmentProvider) {
        self.permit_pacing
            .wait((holder.account_id(), holder.device_id()))
            .await;
    }

    /// Whether `connection`'s selected path runs through a relay.
    fn relayed(&self, connection: &iroh::endpoint::Connection) -> bool {
        connection
            .paths()
            .iter()
            .find(|path| path.is_selected())
            .is_some_and(|path| path.is_relay())
    }

    /// Keeps what this swarm did as one of the app's latest transfers (#213), and logs it:
    /// `bytes` it brought in over `elapsed`, `whole` when the file is complete now. A swarm
    /// whose holders delivered nothing is no transfer.
    fn record(&self, app: &HubApp, bytes: u64, elapsed: std::time::Duration, whole: bool) {
        let stats = self.stats.lock().unwrap_or_else(PoisonError::into_inner);
        if stats.spans == 0 {
            return;
        }
        let millis =
            |duration: std::time::Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        let transfer = crate::AttachmentTransferStats {
            bytes,
            elapsed_ms: millis(elapsed),
            ranges: stats.spans,
            holders: u16::try_from(stats.holders.len()).unwrap_or(u16::MAX),
            transport: match (stats.direct, stats.relay) {
                (true, false) => crate::AttachmentTransferTransport::Direct,
                (false, true) => crate::AttachmentTransferTransport::Relay,
                (true, true) => crate::AttachmentTransferTransport::Mixed,
                (false, false) => crate::AttachmentTransferTransport::Unknown,
            },
            rtt_ms: stats
                .rtt
                .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX)),
            mean_range_ms: u32::try_from(millis(stats.span_time) / u64::from(stats.spans))
                .unwrap_or(u32::MAX),
            retries: stats.retries,
            stalls: stats.stalls,
            complete: whole,
        };
        drop(stats);
        tracing::debug!(
            bytes = transfer.bytes,
            elapsed_ms = transfer.elapsed_ms,
            bytes_per_second = transfer.bytes_per_second(),
            spans = transfer.ranges,
            holders = transfer.holders,
            transport = ?transfer.transport,
            direct_or_relayed = ?transfer.transport,
            rtt_ms = ?transfer.rtt_ms,
            mean_span_ms = transfer.mean_range_ms,
            retries = transfer.retries,
            stalls = transfer.stalls,
            whole,
            "scoped attachment transfer"
        );
        app.attachment_downloads.record_transfer(transfer);
    }

    /// The holders an attempt was actually spawned for.
    fn asked_holders(&self) -> Vec<(AccountId, DeviceId)> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .copied()
            .collect()
    }

    /// The pooled connection `provider_endpoint_id`'s next range rides, dialed on
    /// [`iroh_blobs::ALPN`] with the fetch transport config when the pool holds none.
    /// See this module's own "The GET" doc for why a bare-id dial resolves here.
    async fn link(
        &self,
        provider_endpoint_id: IrohEndpointId,
    ) -> Result<hub_net::PooledBlobConnection, ScopedAttachmentTransferError> {
        let remote = endpoint_addr_from_device_route(provider_endpoint_id, None)?;
        self.connections
            .connection(
                &self.endpoint,
                remote,
                Some(hub_net::blob_fetch_transport_config()),
            )
            .await
            .map_err(|error| match error {
                hub_net::AlpnConnectError::PeerLacksProtocol(_) => {
                    ScopedAttachmentTransferError::PeerLacksProtocol
                }
                hub_net::AlpnConnectError::Connect(_) => ScopedAttachmentTransferError::Connect,
                hub_net::AlpnConnectError::PoolFull => ScopedAttachmentTransferError::PoolFull,
            })
    }
}

impl SwarmSource for HolderSwarm {
    type Holder = ScopedAttachmentProvider;
    type Span = PreparedSpaceBlobRange;
    type Done = VerifiedSpaceBlobDownload;
    type Failure = HolderFailure;
    type Error = ScopedCiphertextFetchError;

    fn file_bytes(&self) -> u64 {
        self.expected.ciphertext_bytes
    }

    fn plan<'a>(
        &'a self,
        max_bytes: u64,
        in_flight: &'a [std::ops::Range<u64>],
    ) -> SwarmFuture<'a, Result<SwarmPlan<Self::Done, Self::Span>, ScopedCiphertextFetchError>>
    {
        Box::pin(async move {
            let prepared = within(
                AttachmentFetchPhase::Plan,
                PLAN_DEADLINE,
                async {
                    self.blobs
                        .prepare_space_blob_span(
                            self.expected.ciphertext_blob_hash,
                            self.expected.ciphertext_bytes,
                            max_bytes,
                            in_flight,
                        )
                        .await
                        .map_err(ScopedCiphertextFetchError::from)
                },
                ScopedCiphertextFetchError::Stalled,
            )
            .await?;
            Ok(match prepared {
                hub_net::SpaceBlobSpanPreparation::Local(verified) => SwarmPlan::Whole(verified),
                hub_net::SpaceBlobSpanPreparation::Waiting => SwarmPlan::Missing(None),
                hub_net::SpaceBlobSpanPreparation::Remote(planned) => {
                    let bytes = planned
                        .ranges
                        .iter()
                        .map(|range| range.end - range.start)
                        .sum();
                    SwarmPlan::Missing(Some(PlannedSpan {
                        span: planned.range,
                        ranges: planned.ranges,
                        bytes,
                    }))
                }
            })
        })
    }

    fn fetch(
        self: Arc<Self>,
        holder: ScopedAttachmentProvider,
        planned: PlannedSpan<PreparedSpaceBlobRange>,
        progress: Arc<crate::attachment_swarm::SpanProgress>,
    ) -> SwarmFuture<'static, Result<SpanDelivered, HolderFailure>> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            // The session names its peer endpoint, so dial and take a stream
            // slot before asking for a permit: the permit's 15 s life must
            // not run out behind the provider's eight-stream limit.
            let connection = self
                .link(holder.endpoint_id())
                .await
                .map_err(HolderFailure::Transfer)?;
            let _stream_slot = connection.stream_slot().await;
            self.pace_permit(holder).await;
            let grant = self
                .sessions
                .request_attachment_permit_from_provider(
                    self.room_id,
                    holder,
                    self.origin_operation_id,
                    planned.span.intent().chunk_ranges.clone(),
                )
                .await
                .map_err(HolderFailure::Refused)?;
            if !grant_matches_expected(&grant, &self.expected, holder.endpoint_id()) {
                return Err(HolderFailure::Transfer(
                    ScopedAttachmentTransferError::GrantMismatch,
                ));
            }
            let get_started = std::time::Instant::now();
            // A failed GET stops its own stream only; the pooled connection stays for the
            // holder's next span.
            self.blobs
                .execute_space_blob_range_with_progress(
                    connection.connection(),
                    planned.span,
                    |bytes| progress.delivered(bytes),
                )
                .await
                .map_err(|error| HolderFailure::Transfer(error.into()))?;
            let took = get_started.elapsed();
            self.reservation.note_written(planned.bytes);
            self.note_range(holder, &connection, started.elapsed());
            Ok(SpanDelivered {
                bytes: planned.bytes,
                took,
                relayed: self.relayed(&connection),
            })
        })
    }

    fn busy(failure: &HolderFailure) -> bool {
        matches!(
            failure,
            HolderFailure::Refused(ScopedAttachmentPermitRequestError::Refused(
                RoomScopedAttachmentPermitRefusal::BUSY
            )) | HolderFailure::Transfer(ScopedAttachmentTransferError::Blob(
                BlobStoreError::SpaceBlobFetchInterrupted(BlobFetchInterruption::Busy)
            ))
        )
    }

    fn resting_until(
        &self,
        holder: ScopedAttachmentProvider,
        now: tokio::time::Instant,
    ) -> Option<tokio::time::Instant> {
        self.rests
            .until((holder.account_id(), holder.device_id()), now)
    }

    fn note_busy(&self, holder: ScopedAttachmentProvider, now: tokio::time::Instant) {
        self.rests.note_busy(
            (holder.account_id(), holder.device_id()),
            now,
            random_draw(),
        );
    }

    fn note_served(&self, holder: ScopedAttachmentProvider) {
        self.rests
            .note_served((holder.account_id(), holder.device_id()));
    }

    fn busy_patience(&self) -> Duration {
        self.busy_patience
    }

    fn waits_for_local_slot(failure: &HolderFailure) -> bool {
        matches!(
            failure,
            HolderFailure::Transfer(ScopedAttachmentTransferError::PoolFull)
        )
    }

    fn cut(failure: &HolderFailure) -> bool {
        matches!(
            failure,
            HolderFailure::Transfer(ScopedAttachmentTransferError::Blob(
                BlobStoreError::SpaceBlobFetchInterrupted(BlobFetchInterruption::Broken)
            ))
        )
    }

    fn stalled(failure: &HolderFailure) -> bool {
        matches!(
            failure,
            HolderFailure::Transfer(ScopedAttachmentTransferError::Blob(
                BlobStoreError::SpaceBlobFetchIdleTimeout
                    | BlobStoreError::SpaceBlobFetchInterrupted(BlobFetchInterruption::Broken)
            ))
        )
    }

    fn note_retry(&self) {
        let mut stats = self.stats.lock().unwrap_or_else(PoisonError::into_inner);
        stats.retries = stats.retries.saturating_add(1);
    }

    fn note_stall(&self) {
        let mut stats = self.stats.lock().unwrap_or_else(PoisonError::into_inner);
        stats.stalls = stats.stalls.saturating_add(1);
    }

    fn note_asked(&self, holder: ScopedAttachmentProvider) {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((holder.account_id(), holder.device_id()));
    }
}

/// Whether `grant`'s own claims agree with `expected` -- the local authority
/// -- on every field that matters: content id, ciphertext hash, ciphertext
/// byte count, and the provider endpoint the session actually reached. See
/// this module's own "The reference is the authority, not the peer" doc.
fn grant_matches_expected(
    grant: &ScopedAttachmentPermitGrant,
    expected: &ExpectedScopedCiphertext,
    provider_endpoint_id: IrohEndpointId,
) -> bool {
    grant.grant.content_id == expected.content_id
        && grant.grant.ciphertext_blob_hash == expected.ciphertext_blob_hash
        && grant.grant.ciphertext_bytes == expected.ciphertext_bytes
        && grant.provider_endpoint_id == provider_endpoint_id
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
#[allow(clippy::too_many_arguments)]
async fn install_scoped_attachment_custody<E: From<ScopedCiphertextFetchError>>(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    content_id: ContentId,
    owner: PhysicalBlobOwner,
    ciphertext_blob_hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    verified: &VerifiedSpaceBlobDownload,
    reservation: &BlobDownloadReservation,
    still_wanted: impl Fn() -> Result<(), E>,
) -> Result<(), E> {
    // Cancelled part way, this is a crash before the owner commit: at most an
    // orphan pin, which the collection's generic sweep reclaims.
    within(
        AttachmentFetchPhase::Persist,
        PERSIST_DEADLINE,
        install_custody(
            app,
            blobs,
            content_id,
            owner,
            ciphertext_blob_hash,
            ciphertext_bytes,
            verified,
            reservation,
            still_wanted,
        ),
        |phase| ScopedCiphertextFetchError::Stalled(phase).into(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn install_custody<E: From<ScopedCiphertextFetchError>>(
    app: &Arc<HubApp>,
    blobs: &FilesystemBlobStore,
    content_id: ContentId,
    owner: PhysicalBlobOwner,
    ciphertext_blob_hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    verified: &VerifiedSpaceBlobDownload,
    reservation: &BlobDownloadReservation,
    still_wanted: impl Fn() -> Result<(), E>,
) -> Result<(), E> {
    let pin = ScopedAttachmentPin {
        content_id,
        hash: ciphertext_blob_hash,
    };
    let key = PhysicalBlobKey::from_bytes(*ciphertext_blob_hash.as_bytes());
    // Test 0.0.1 #27: the physical-blob barrier is held from the pin until
    // the owner is committed, and the clock is read under it. A copy already
    // complete here has no download lease holding content reconciliation
    // off; naming its pin wakes the worker, which records a held blob with no
    // record as an unowned orphan stamped with its own clock, and an owner
    // stamped earlier than that is refused as a time regression.
    let blob_operation = app.acquire_physical_blob_operation().await;
    // E1/G-08: durability and the journal record belong to persist, not the
    // plan that found the copy complete.
    blobs
        .finish_verified_space_blob(verified)
        .await
        .map_err(ScopedCiphertextFetchError::from)?;
    let pin_install = blobs
        .install_verified_scoped_attachment_pin(verified, pin)
        .await
        .map_err(ScopedCiphertextFetchError::from)?;
    #[cfg(test)]
    crate::custody_hook::run(app, key, ciphertext_bytes);
    let now_ms = system_now_ms()?;
    // Store work (R-DESK-1): the check reads and the owner commit writes, never inline on a
    // worker. The barrier is held from the check to the commit, so a file deleted meanwhile is
    // released only once its owner is there to go.
    let kept: Result<(), E> = crate::run_store_work(|| {
        still_wanted()?;
        app.store()
            .physical_blobs()
            .add_owner_reserved(key, ciphertext_bytes, owner, now_ms, reservation)
            .map_err(ScopedCiphertextFetchError::from)?;
        Ok(())
    });
    if kept.is_err() {
        if pin_install == SpaceAttachmentPinInstall::Inserted {
            let _ = blobs.remove_scoped_attachment_pin_if_hash(pin).await;
        }
        return kept;
    }
    drop(blob_operation);
    crate::content_resource_policy::note_copy_arrived(app, ciphertext_bytes);
    Ok(())
}

/// What a cancelled fetch leaves of `hash`: a dropped transfer keeps its
/// partial ciphertext for an hour to resume. Under the physical-blob barrier,
/// a blob no owner or collection record names yet is a partial nothing keeps,
/// so it goes now (`FilesystemBlobStore::discard_partial_space_blob`,
/// which never touches a complete blob). Best effort.
pub(crate) async fn discard_partial_ciphertext(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    hash: CiphertextBlobHash,
) {
    let _operation = app.acquire_physical_blob_operation().await;
    let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
    match crate::run_store_work(|| app.store().physical_blobs().get(key)) {
        Ok(None) => {}
        Ok(Some(_)) => return,
        Err(error) => {
            tracing::warn!(?error, "cancelled download cleanup could not read custody");
            return;
        }
    }
    if let Err(error) = blobs.discard_partial_space_blob(hash).await {
        tracing::warn!(?error, "cancelled download cleanup deferred");
    }
}

/// See this module's own "Waking the projection" doc.
pub(crate) fn wake_projection(app: &Arc<HubApp>, room_id: RoomId, channel_id: RoomChannelId) {
    app.scoped_room_runtime
        .notify_cached_mirror_changed(room_id);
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
    hub_core::time::unix_now_ms().map_err(|_| ScopedCiphertextFetchError::ClockUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    /// P7 5.3: one holder session gets at most twelve permit requests in any
    /// second; the thirteenth waits for the next second.
    #[tokio::test(start_paused = true)]
    async fn permit_requests_to_one_holder_are_paced() {
        let pacing = PermitPacing::default();
        let key = (account(1), DeviceId::from_bytes([2; 32]));
        let started = tokio::time::Instant::now();
        let mut times = Vec::new();
        for _ in 0..13 {
            pacing.wait(key).await;
            times.push(started.elapsed());
        }
        assert_eq!(times[0], Duration::ZERO);
        for window in times.windows(12) {
            assert!(
                window[11] - window[0] < Duration::from_secs(1),
                "twelve requests fit in one second"
            );
        }
        assert!(
            times[12] - times[0] >= Duration::from_secs(1),
            "the thirteenth request waits for the next second"
        );
    }

    /// P7 5.3: the pacer forgets a holder once its booked slot has passed,
    /// so the one process-wide map does not grow with every holder ever
    /// asked.
    #[tokio::test(start_paused = true)]
    async fn permit_pacing_forgets_holders_whose_slot_has_passed() {
        let pacing = PermitPacing::default();
        for byte in 0..=u8::MAX {
            pacing.schedule((account(byte), DeviceId::from_bytes([byte; 32])));
        }
        assert_eq!(pacing.0.lock().unwrap().len(), 256);
        tokio::time::advance(Duration::from_millis(100)).await;
        pacing.schedule((account(0), DeviceId::from_bytes([0; 32])));
        assert_eq!(
            pacing.0.lock().unwrap().len(),
            1,
            "only the holder just asked still has a future slot"
        );
    }

    /// A full blob connection pool is this device's own temporary limit, not
    /// a broken or busy holder: the swarm waits for a local slot and asks
    /// again without spending the holder's busy budget. A real connection
    /// failure still drops it.
    #[test]
    fn a_full_connection_pool_waits_instead_of_spending_the_busy_budget() {
        let pool_full = HolderFailure::Transfer(ScopedAttachmentTransferError::PoolFull);
        assert!(<HolderSwarm as SwarmSource>::waits_for_local_slot(
            &pool_full
        ));
        assert!(!<HolderSwarm as SwarmSource>::busy(&pool_full));
        assert!(!<HolderSwarm as SwarmSource>::cut(&pool_full));
        assert!(!<HolderSwarm as SwarmSource>::busy(
            &HolderFailure::Transfer(ScopedAttachmentTransferError::Connect)
        ));
    }

    /// A holder over a limit answers busy whether its permit book or its blob transfer says so,
    /// and rests; a broken stream is cut; a refused transfer is neither, so it drops the holder.
    #[test]
    fn a_blob_level_busy_answer_rests_its_holder_like_a_busy_permit() {
        let ended = |how| {
            HolderFailure::Transfer(ScopedAttachmentTransferError::Blob(
                BlobStoreError::SpaceBlobFetchInterrupted(how),
            ))
        };
        let classes = |failure: &HolderFailure| {
            (
                <HolderSwarm as SwarmSource>::busy(failure),
                <HolderSwarm as SwarmSource>::cut(failure),
                <HolderSwarm as SwarmSource>::stalled(failure),
            )
        };
        let permit = HolderFailure::Refused(ScopedAttachmentPermitRequestError::Refused(
            RoomScopedAttachmentPermitRefusal::BUSY,
        ));
        assert_eq!(classes(&permit), (true, false, false));
        assert_eq!(
            classes(&ended(BlobFetchInterruption::Busy)),
            (true, false, false)
        );
        assert_eq!(
            classes(&ended(BlobFetchInterruption::Broken)),
            (false, true, true)
        );
        assert_eq!(
            classes(&ended(BlobFetchInterruption::Refused)),
            (false, false, false)
        );
    }

    /// P7 5.3: the pacer is shared by every fetch, so a second fetch cannot
    /// send another twelve requests in the same second to one holder.
    #[tokio::test(start_paused = true)]
    async fn permit_pacing_is_shared_across_fetches() {
        let first = PermitPacing::shared();
        let second = PermitPacing::shared();
        let key = (account(0x5a), DeviceId::from_bytes([0x5b; 32]));
        for _ in 0..PERMIT_REQUESTS_PER_SECOND {
            first.wait(key).await;
        }
        let started = tokio::time::Instant::now();
        second.wait(key).await;
        assert!(
            started.elapsed() >= Duration::from_millis(80),
            "a second fetch's thirteenth request to the same holder waited {:?}",
            started.elapsed()
        );
    }

    /// P-ATTACHMENT-SWARM `download_uses_peers_that_announced_the_object_first`:
    /// a peer that announced the attachment is asked before every other
    /// connected peer, the author included, whatever order the sessions
    /// list them in.
    #[test]
    fn download_uses_peers_that_announced_the_object_first() {
        let connected = vec![account(5), account(3), account(9), account(7)];
        let announced = BTreeSet::from([account(9), account(7)]);
        assert_eq!(
            holder_order(connected, |account| account, &announced, Some(account(3))),
            [account(9), account(7), account(3), account(5)]
        );
    }

    /// The announced-first variant of
    /// `author_is_dialed_when_no_connected_peer_holds_the_object`: with no
    /// announcement the author's devices go first; an announcing peer goes
    /// before the author, so a connected author is not the one asked first
    /// once another viewer announced a copy.
    #[test]
    fn the_author_goes_first_until_another_peer_announces_the_object() {
        let connected = vec![account(5), account(3), account(3), account(8)];
        assert_eq!(
            holder_order(
                connected.clone(),
                |account| account,
                &BTreeSet::new(),
                Some(account(3))
            ),
            [account(3), account(3), account(5), account(8)]
        );
        assert_eq!(
            holder_order(
                connected,
                |account| account,
                &BTreeSet::from([account(8)]),
                Some(account(3)),
            ),
            [account(8), account(3), account(3), account(5)]
        );
    }

    /// G5-02: a cached copy's failed transfer still lets the fetch dial the uploader, and a
    /// retry's error stands only when it got further than the attempt before it.
    #[test]
    fn a_failed_transfer_still_falls_back_to_the_uploader() {
        type Attempt = Result<(), ScopedCiphertextFetchError>;
        let none = || -> Attempt { Err(ScopedCiphertextFetchError::NoConnectedPeer) };
        let refused = || -> Attempt {
            Err(ScopedCiphertextFetchError::EveryPeerRefused(
                ScopedAttachmentPermitRequestError::TimedOut,
            ))
        };
        let failed = || -> Attempt {
            Err(ScopedCiphertextFetchError::EveryTransferFailed(
                ScopedAttachmentTransferError::Connect,
            ))
        };
        let local = || -> Attempt { Err(ScopedCiphertextFetchError::ClockUnavailable) };

        assert_eq!(holder_reach(&none()), Some(0));
        assert_eq!(holder_reach(&refused()), Some(1));
        assert_eq!(holder_reach(&failed()), Some(2));
        assert_eq!(holder_reach(&local()), None);
        assert_eq!(holder_reach(&Ok::<(), _>(())), None);

        assert!(matches!(
            further(failed(), none()),
            Err(ScopedCiphertextFetchError::EveryTransferFailed(_))
        ));
        assert!(matches!(
            further(failed(), refused()),
            Err(ScopedCiphertextFetchError::EveryTransferFailed(_))
        ));
        assert!(matches!(
            further(none(), failed()),
            Err(ScopedCiphertextFetchError::EveryTransferFailed(_))
        ));
        assert!(matches!(
            further(failed(), local()),
            Err(ScopedCiphertextFetchError::ClockUnavailable)
        ));
        assert!(further(failed(), Ok(())).is_ok());
    }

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

    /// Test 0.0.1 #27: a copy already complete here has no download lease
    /// holding content reconciliation off, and naming its pin wakes the
    /// worker, which records a held blob with no record as an unowned orphan,
    /// under the physical-blob barrier and with its own clock. The hook does
    /// that between the pin and the owner's commit whenever the barrier is
    /// free, as the worker does, stamped later than the keep's clock. Keeping
    /// the copy holds the barrier there, so the worker waits and the copy is
    /// kept at once. Without the barrier the orphan lands first and the owner
    /// is refused as a time regression.
    #[tokio::test]
    async fn keeping_a_local_copy_waits_out_reconciliation() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let blobs = FilesystemBlobStore::load(directory.path().join("blobs"))
            .await
            .unwrap();
        let ciphertext = vec![0x5c_u8; 4_096];
        let source = directory.path().join("copy.ciphertext");
        std::fs::write(&source, &ciphertext).unwrap();
        let hash = CiphertextBlobHash::from_bytes(*blake3::hash(&ciphertext).as_bytes());
        let bytes = ciphertext.len() as u64;
        let content_id = ContentId::from_bytes([9; 32]);
        let staged = blobs
            .import_staged_scoped_attachment_ciphertext(&source, content_id, hash, bytes)
            .await
            .unwrap();
        let SpaceBlobFetchPreparation::Local(verified) =
            blobs.prepare_space_blob_fetch(hash, bytes).await.unwrap()
        else {
            panic!("the copy is complete here");
        };
        drop(staged);
        let key = PhysicalBlobKey::from_bytes(*hash.as_bytes());
        let reservation = app.store().reserve_present_blob(key, bytes);
        let later = hub_core::time::unix_now_ms().unwrap() + 3_600_000;
        let (_hook, ran) = crate::custody_hook::reconciliation_admits_at(later);

        install_scoped_attachment_custody(
            &app,
            &blobs,
            content_id,
            PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(content_id),
            },
            hash,
            bytes,
            &verified,
            &reservation,
            || Ok::<(), ScopedCiphertextFetchError>(()),
        )
        .await
        .expect("the copy is kept");

        assert!(ran.get(), "the custody hook ran");
        assert_eq!(
            app.store().physical_blobs().owners(key, 1).unwrap().len(),
            1
        );
        drop(verified);
        blobs.shutdown().await.unwrap();
    }
}

#[cfg(test)]
mod neighbour_wait_tests {
    use super::*;

    fn intent(purpose: AttachmentFetchPurpose) -> AttachmentFetchIntent {
        AttachmentFetchIntent {
            purpose,
            expected_metadata: AttachmentFetchMetadata {
                file_name: "file.bin".to_owned(),
                media_type: "application/octet-stream".to_owned(),
                plaintext_bytes: 1,
            },
        }
    }

    #[test]
    fn waits_between_half_and_all_of_the_bounded_per_member_time() {
        assert_eq!(neighbour_wait(31, 0), Duration::ZERO);
        assert_eq!(neighbour_wait(31, 999), Duration::ZERO);

        assert_eq!(neighbour_wait(32, 0), Duration::from_millis(64));
        assert!(neighbour_wait(32, 999) >= Duration::from_millis(64));
        assert!(neighbour_wait(32, 999) < Duration::from_millis(128));

        assert_eq!(neighbour_wait(5_000, 0), Duration::from_secs(1));
        assert!(neighbour_wait(5_000, 999) >= Duration::from_secs(1));
        assert!(neighbour_wait(5_000, 999) < Duration::from_secs(2));

        assert_eq!(neighbour_wait(50_000, 0), Duration::from_secs(1));
        assert!(neighbour_wait(50_000, 999) < Duration::from_secs(2));
    }

    #[test]
    fn an_old_message_fetches_with_no_neighbour_wait() {
        let automatic = intent(AttachmentFetchPurpose::Automatic);
        let now = 10_000_000;
        assert!(waits_for_a_neighbour(&automatic, now - 59_999, now));
        assert!(!waits_for_a_neighbour(&automatic, now - 60_000, now));
        assert!(!waits_for_a_neighbour(&automatic, now - 3_600_000, now));
        assert!(!waits_for_a_neighbour(
            &intent(AttachmentFetchPurpose::Manual),
            now - 1_000,
            now
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn a_manual_fetch_ends_an_automatic_wait() {
        let manual = ManualAttachmentFetches::default();
        let epoch = manual.epoch();
        let waiting = async {
            for _ in 0..20 {
                tokio::time::sleep(NEIGHBOUR_POLL).await;
                if manual.epoch() != epoch {
                    return true;
                }
            }
            false
        };
        let request = async {
            tokio::time::sleep(NEIGHBOUR_POLL * 2).await;
            manual.note();
        };
        let (ended, ()) = tokio::join!(waiting, request);
        assert!(
            ended,
            "the automatic wait did not yield to the manual fetch"
        );
    }
}
