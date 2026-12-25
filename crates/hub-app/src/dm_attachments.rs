//! Files in direct messages (test round 1, T29h): staging a DM's files before it is sent,
//! fetching one a friend sent, and reading one this device holds.
//!
//! - **The DM is the authority.** A DM with files is one friend packet,
//!   [`hub_core::direct_message::DirectMessageAttachments`], archived sealed on both ends. A file
//!   is always resolved from the archived DM by delivery id and content id, never from a caller
//!   or a peer; a fetch verifies the ciphertext against the archived hash and size, and a read
//!   checks the container it opens is the one the DM names.
//! - **Sending and serving.** [`stage_direct_message_attachments`] encrypts each file under a
//!   fresh key, imports and pins it (`OutgoingTransfer`) before the DM is queued. Every device
//!   that holds a DM file serves it (`crate::content_serve`), whatever the contribution
//!   settings say, but only to the DM's two accounts (`crate::dm_attachment_audience`).
//! - **Every device of both accounts** gets the files (decision 2026-10-05). A fetch
//!   asks, at most [`MAX_FETCH_SOURCES`]: the providing device the DM names, this account's
//!   other devices, then the peer's other devices, the peer's only while it is an accepted
//!   contact; those known to be reachable go first, in the same order, and an offline one holds
//!   up the next for a moment only ([`dial_order`]). A later try of a fetch that failed resumes
//!   with the first device it did not ask ([`FetchRotations`]), so every device is asked in
//!   turn. A fetched copy is pinned in its DM's direction and served like the original.
//! - **Offline peers.** The DM travels like text (direct or mailbox); its ciphertext never goes
//!   through the mailbox, so a fetch while every holder is offline fails as
//!   [`DirectMessageAttachmentFetchError::ProviderUnreachable`], waits and is fetched again
//!   without anyone asking (`crate::dm_attachment_retries`), from the bytes already here.
//! - **Refusals.** A received file is refused while its sender is not an accepted contact,
//!   checked before the transfer and again before the copy is kept; the serving device must
//!   still be active then.
//! - **Sticker dedupe.** A sticker's shared plaintext answers a read before its message
//!   attachment, so a serving peer can infer that the receiver already had the sticker from the
//!   missing fetch. Nothing on the wire announces it; the owner accepted this local-render
//!   trade-off.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicBool},
    time::Duration,
};

mod dial_order;

use dial_order::{Reach, StaggeredDials, ask_order};
use hub_core::time::unix_now_ms_saturating as system_now_ms;
use hub_core::{
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS, DirectMessageAttachment, DirectMessageContentKey,
    },
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId, IrohEndpointId},
    wire::ContentType,
};
use hub_crypto::{
    ContentCryptoError, ContentKey, DeviceKeyBundle, LocalMessageDirection, OsEntropy,
    VerifiedContent, decrypt_content_container_to_staging_cancellable,
    encrypt_content_container_stream, plaintext_content_hash,
};
use hub_net::{
    BlobStoreError, CiphertextBlobReader, CiphertextSink, ContentPin, EndpointHintError,
    FilesystemBlobStore, IrohEndpoint, IrohEndpointAddr, PreparedSpaceBlobFetch,
    SpaceBlobFetchPreparation, VerifiedSpaceBlobDownload, endpoint_addr_from_device_route,
};
use hub_store::{
    ContentPinOwnerId, ContentPinReason, ContentPinReference, ContentPinStoreError,
    ContentSourceFile, ContentStagingError, DeviceRouteSelector,
};
use tokio_util::io::SyncIoBridge;
use zeroize::Zeroizing;

use crate::{
    AttachmentFetchIntent, AttachmentFetchIntentError, AttachmentFetchMetadata,
    AttachmentFetchPhase, AttachmentFetchPurpose, AttachmentUploadProgress, ContentContactError,
    ConversationAttachment, HubApp, MessageHistoryError, StateInvalidationScope,
    attachment_fetch_deadline::{PERSIST_DEADLINE, PLAN_DEADLINE, transfer_deadline, within},
    attachment_upload_progress::UploadProgressReader,
    content_blocking::BlockingContentTask,
    content_contact::require_accepted_contact,
    message_history::{conversation_attachment, open_archived},
    scoped_attachment_fetch::ScopedAttachmentFetchGuards,
    sticker_reuse::ReusableDmSticker,
};

/// How long a fetch waits to reach one device that may hold the file.
const PROVIDER_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// The most devices one fetch asks (see this module's doc, "Every device of
/// both accounts"), so a fetch with every holder offline ends one stagger per
/// device after a connect timeout. A device without a known address
/// or contact standing is passed over without counting.
const MAX_FETCH_SOURCES: usize = 6;

/// The most files whose next fetch [`FetchRotations`] remembers.
const MAX_FETCH_ROTATIONS: usize = 1_024;

// Per test thread (a tokio test runs on its own thread), so tests running side by side never
// count each other's index loads.
#[cfg(test)]
thread_local! {
    static REUSE_INDEX_PAGE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static REUSE_INDEX_PAGE_COUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn begin_reuse_index_page_count() {
    REUSE_INDEX_PAGE_READS.with(|reads| reads.set(0));
    REUSE_INDEX_PAGE_COUNTING.with(|counting| counting.set(true));
}

#[cfg(test)]
pub(crate) fn take_reuse_index_page_reads() -> usize {
    REUSE_INDEX_PAGE_COUNTING.with(|counting| counting.set(false));
    REUSE_INDEX_PAGE_READS.with(|reads| reads.replace(0))
}

#[cfg(test)]
fn note_reuse_index_page_read() {
    if REUSE_INDEX_PAGE_COUNTING.with(std::cell::Cell::get) {
        REUSE_INDEX_PAGE_READS.with(|reads| reads.set(reads.get() + 1));
    }
}

/// Pass-3 D2-02: where each file's next fetch resumes among the devices after
/// the provider, so the ones a failed fetch's [`MAX_FETCH_SOURCES`] budget
/// left out are asked next, rather than the same first few forever. A
/// successful fetch forgets its file; past [`MAX_FETCH_ROTATIONS`] files the
/// lowest content id is forgotten, which only restarts its rotation.
#[derive(Default)]
pub(crate) struct FetchRotations(Mutex<BTreeMap<ContentId, usize>>);

impl FetchRotations {
    /// Where the next fetch of `content_id` starts among its `others` devices.
    fn start(&self, content_id: ContentId, others: usize) -> usize {
        match others {
            0 => 0,
            others => self
                .lock()
                .get(&content_id)
                .map_or(0, |start| start % others),
        }
    }

    /// A fetch of `content_id` failed: the next one starts at `next`.
    fn advance(&self, content_id: ContentId, next: usize) {
        let mut rotations = self.lock();
        if !rotations.contains_key(&content_id) && rotations.len() >= MAX_FETCH_ROTATIONS {
            rotations.pop_first();
        }
        rotations.insert(content_id, next);
    }

    fn forget(&self, content_id: ContentId) {
        self.lock().remove(&content_id);
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<ContentId, usize>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where one staged DM file's plaintext is read from: a picked file, or
/// bytes already in memory (a sticker never touches a temporary file).
#[derive(Clone)]
enum DmStagingSource {
    File(PathBuf),
    Memory(Arc<[u8]>),
}

/// One DM sticker ready to frame (review M4): its one file, staged now or
/// reused from an earlier sticker DM this account sent in the same
/// conversation. Every staged sticker ends in
/// [`finish_direct_message_sticker_send`], which alone decides whether the
/// file's outgoing pin is released; one dropped unfinished (a send cancelled
/// or panicked) ends as a failed send.
#[derive(Debug)]
pub struct StagedDirectMessageSticker {
    pub attachment: DirectMessageAttachment,
    pub reused: bool,
    /// The sticker's id (the BLAKE3 of its canonical bytes).
    pub sticker_id: [u8; 32],
    claim: DmStickerSendClaim,
}

/// One send's hold on a sticker file in the conversation's reuse index, as a
/// guard: it ends once, by [`finish_direct_message_sticker_send`], by a refusal
/// while staging, or as a failed send when it is dropped unfinished, so a
/// cancelled or panicked send never keeps the file's count (and its pin) up.
struct DmStickerSendClaim {
    index: Arc<crate::sticker_reuse::DmStickerReuseIndex>,
    store: Arc<hub_store::Store>,
    local_account: AccountId,
    peer_account_id: AccountId,
    sticker_id: [u8; 32],
    attachment: DirectMessageAttachment,
    ended: std::sync::atomic::AtomicBool,
}

impl DmStickerSendClaim {
    fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account_id: AccountId,
        sticker_id: [u8; 32],
        attachment: DirectMessageAttachment,
    ) -> Self {
        Self {
            index: Arc::clone(&app.dm_sticker_reuse),
            store: app.shared_store(),
            local_account,
            peer_account_id,
            sticker_id,
            attachment,
            ended: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Ends the hold as the send went: `delivered` names its DM, `None` a failure.
    fn finish(&self, delivered: Option<DeliveryId>, now_ms: u64) {
        if self.ended.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        if self.index.finish(
            self.local_account,
            self.peer_account_id,
            &self.sticker_id,
            self.attachment.content_id,
            delivered,
        ) {
            release_outgoing_pins(&self.store, std::slice::from_ref(&self.attachment), now_ms);
        }
    }

    /// Ends the hold of a claimed file this send cannot use: it is forgotten
    /// once no live send holds it, and its pin released if no DM went out with it.
    fn refuse(self) {
        if self.ended.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return;
        }
        if self.index.refuse(
            self.local_account,
            self.peer_account_id,
            &self.sticker_id,
            self.attachment.content_id,
        ) {
            release_outgoing_pins(
                &self.store,
                std::slice::from_ref(&self.attachment),
                system_now_ms(),
            );
        }
    }
}

impl Drop for DmStickerSendClaim {
    fn drop(&mut self) {
        self.finish(None, system_now_ms());
    }
}

impl std::fmt::Debug for DmStickerSendClaim {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DmStickerSendClaim")
            .field("content_id", &self.attachment.content_id)
            .finish_non_exhaustive()
    }
}

/// One file a DM is about to carry: the picked file, its name, and the media
/// type it claims.
#[derive(Clone, Debug)]
pub struct DirectMessageOutgoingAttachment {
    pub source_path: PathBuf,
    pub file_name: ContentFileName,
    pub media_type: ContentType,
}

/// A successful [`fetch_direct_message_attachment`]: the ciphertext this
/// device now holds, in the conversation with `peer_account_id`, and the
/// endpoint of the device that served it -- `None` when the blob store
/// already held the complete ciphertext and nothing was transferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectMessageAttachmentFetchOutcome {
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub peer_account_id: AccountId,
    pub provider_endpoint_id: Option<IrohEndpointId>,
}

/// Result of [`export_direct_message_attachment`]: `destination` is exactly
/// the path passed in, and `file_bytes` the file's own size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectMessageAttachmentExportOutcome {
    pub destination: PathBuf,
    pub file_bytes: u64,
}

/// Every way staging, resolving or reading a DM file can fail.
#[derive(Debug, thiserror::Error)]
pub enum DirectMessageAttachmentError {
    #[error("a DM carries between one and eight files")]
    InvalidSelection,
    /// The DM's peer is no accepted contact: unfriended, blocked, or never
    /// a friend.
    #[error("the DM's peer is not an accepted contact")]
    ContactUnavailable,
    /// No DM of this conversation is archived under the delivery id:
    /// never received here, removed by retention or clearing, or another
    /// conversation's.
    #[error("no DM of this conversation is archived under this delivery id")]
    MessageNotFound,
    #[error("the DM carries no file with this content id")]
    AttachmentNotFound,
    /// This device holds no copy of the file yet: fetch it first.
    #[error("this device holds no copy of the file yet")]
    NotDownloaded,
    /// The file's plaintext is larger than the read may return.
    #[error("the file is larger than the {max_bytes} bytes a preview reads")]
    PreviewTooLarge { max_bytes: u64 },
    /// The container opened, but is not the one the DM names, or not of the
    /// size it claims.
    #[error("the file does not match what its DM claims")]
    ContentMismatch,
    #[error("the imported ciphertext does not match its encrypted container")]
    CiphertextSizeMismatch,
    /// The file changed between the plaintext hash pass and the encrypt pass,
    /// so the container would never open for the recipient. The send is
    /// refused before the DM is queued.
    #[error("the file changed between hashing and encryption")]
    SourceChanged,
    #[error("the export destination has no parent directory")]
    ExportDestinationInvalid,
    #[error(transparent)]
    History(#[from] MessageHistoryError),
    #[error(transparent)]
    ContentStaging(#[from] ContentStagingError),
    #[error(transparent)]
    LocalAuthority(#[from] ContentContactError),
    #[error(transparent)]
    BlobStore(#[from] BlobStoreError),
    #[error(transparent)]
    ContentPin(#[from] ContentPinStoreError),
    #[error(transparent)]
    ContentCrypto(#[from] hub_crypto::ContentCryptoError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("DM attachment task failed: {0}")]
    Join(#[from] tokio::task::JoinError),
}

/// Every way [`fetch_direct_message_attachment`] can end without a copy of
/// the file on this device.
#[derive(Debug, thiserror::Error)]
pub enum DirectMessageAttachmentFetchError {
    #[error(transparent)]
    Intent(#[from] AttachmentFetchIntentError),
    /// This account's content runtime is not active, so it holds no blob
    /// store to fetch into.
    #[error("this account's content runtime is not active")]
    ContentUnavailable,
    /// Resolving the file from its archived DM failed, or its sender is no
    /// accepted contact ([`DirectMessageAttachmentError::ContactUnavailable`]).
    #[error(transparent)]
    Attachment(Box<DirectMessageAttachmentError>),
    /// This device already holds the file: nothing to fetch.
    #[error("this device already holds the file")]
    AlreadyAvailable,
    /// The peer's archived files reached the automatic-download budget. The reader may still
    /// download this file explicitly.
    #[error("this sender's automatic download budget is used up")]
    AutomaticDownloadBudget,
    /// This device sent the file, holds no copy of it any more, and knows no
    /// other device that may hold it.
    #[error("this device sent the file but no longer holds it")]
    OwnCopyMissing,
    /// No route to any device that may hold the file is known.
    #[error("the sender's route is unknown")]
    ProviderUnknown,
    /// The sender's device that holds the file is no longer one of its
    /// account's active devices, and no other device that may hold it is
    /// known. Also: the device that served the file was revoked before the
    /// copy was kept.
    #[error("the sender's device that holds the file is no longer active")]
    ProviderDeviceGone,
    /// No device that may hold the file could be reached: each was offline,
    /// or did not answer within 15 seconds. The first such failure is the
    /// sending device's.
    #[error("the sender's device cannot be reached")]
    ProviderUnreachable,
    /// The device asked runs a build that does not speak the file protocol
    /// (D7, `PeerLacksProtocol`): it needs to update.
    #[error("the sender's device needs to update to provide the file")]
    ProviderNeedsUpdate,
    /// A device was reached, but the transfer failed: refused (it does not
    /// hold the file) or cut off.
    #[error("the transfer from the sender's device failed: {0}")]
    Transfer(BlobStoreError),
    /// A step of the fetch outlived its deadline
    /// (`crate::attachment_fetch_deadline`): the fetch ended instead of
    /// hanging, and may be retried.
    #[error("the fetch's {0} step did not finish in time")]
    Stalled(AttachmentFetchPhase),
    #[error(transparent)]
    Endpoint(#[from] EndpointHintError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    BlobStore(#[from] BlobStoreError),
    #[error(transparent)]
    ContentPin(#[from] ContentPinStoreError),
}

/// Encrypts, imports and pins every one of `files` for a DM from `device` to
/// `peer_account_id` (see this module's doc), returning each file's
/// reference, key included, for
/// `crate::MessageHistoryUseCases::direct_message_with_attachments` to frame.
/// Refused before any work when the selection is empty or too large, or the
/// peer is no accepted contact. `progress` receives the plaintext bytes read
/// as deltas; `None` reports no progress. A failure part way releases what was
/// already staged; a DM that is then never sent should be released the same
/// way ([`release_direct_message_attachments`]).
#[allow(clippy::too_many_arguments)]
pub async fn stage_direct_message_attachments(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    files: Vec<DirectMessageOutgoingAttachment>,
    now_ms: u64,
    progress: Option<AttachmentUploadProgress>,
) -> Result<Vec<DirectMessageAttachment>, DirectMessageAttachmentError> {
    if files.is_empty() || files.len() > DIRECT_MESSAGE_ATTACHMENTS {
        return Err(DirectMessageAttachmentError::InvalidSelection);
    }
    require_contact(app, local_account, peer_account_id)?;
    let mut staged = Vec::with_capacity(files.len());
    for file in files {
        let source = DmStagingSource::File(file.source_path);
        match stage_one(
            app,
            blobs,
            device,
            source,
            file.file_name,
            file.media_type,
            now_ms,
            progress.clone(),
        )
        .await
        {
            Ok(attachment) => staged.push(attachment),
            Err(error) => {
                release_direct_message_attachments(app, &staged, now_ms);
                return Err(error);
            }
        }
    }
    Ok(staged)
}

/// Encrypts one file straight into the blob store's import stream (P7 5.6):
/// no staging file, no fsync and no second ciphertext hash pass. The plaintext
/// is hashed once ahead of the stream because the container manifest precedes
/// the chunks and the import cannot seek back.
#[allow(clippy::too_many_arguments)]
async fn stage_one(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    device: &DeviceKeyBundle,
    source: DmStagingSource,
    file_name: ContentFileName,
    media_type: ContentType,
    now_ms: u64,
    progress: Option<AttachmentUploadProgress>,
) -> Result<DirectMessageAttachment, DirectMessageAttachmentError> {
    let (sink, import) = blobs.stream_ciphertext_import()?;
    let task: BlockingContentTask<StreamedDirectMessageContent, DirectMessageAttachmentError> =
        BlockingContentTask::spawn(move |_cancelled| {
            encrypt_direct_message_attachment_to_stream(&source, sink, progress)
        });
    let StreamedDirectMessageContent {
        encrypted,
        plaintext_bytes,
    } = task.wait().await??;
    let content_id = encrypted.content_id();
    let imported = import.complete().await?;
    if imported.ciphertext_size != encrypted.ciphertext_bytes {
        return Err(DirectMessageAttachmentError::CiphertextSizeMismatch);
    }
    // The import and its durable pin record land together under the blob
    // barrier, so reconciliation never sees the pin alone.
    let _blob_operation = app.acquire_physical_blob_operation().await;
    let stored = blobs
        .record_streamed_ciphertext(imported, content_id)
        .await?;
    let pin = ContentPin {
        content_id,
        hash: stored.hash,
    };
    let reference = pin_reference(LocalMessageDirection::Outgoing, content_id, now_ms);
    if let Err(error) = app.store().content_pins().add_reference(
        content_id,
        stored.hash,
        stored.ciphertext_size,
        reference,
        now_ms,
    ) {
        let _ = blobs.remove_content_pin_if_hash(pin).await;
        return Err(error.into());
    }
    if !crate::content_reconcile::confirm_content_pin(
        app,
        blobs,
        content_id,
        stored.hash,
        stored.ciphertext_size,
        now_ms,
    )
    .await?
    {
        return Err(hub_store::ContentPinStoreError::ReferenceConflict.into());
    }
    let key = encrypted.content_key().to_secret_bytes();
    Ok(DirectMessageAttachment {
        content_id,
        ciphertext_blob_hash: stored.hash,
        ciphertext_bytes: stored.ciphertext_size,
        plaintext_bytes,
        content_key: DirectMessageContentKey::from_bytes(*key),
        file_name,
        media_type,
        provider_device_id: device.device_id(),
        provider_device_generation: device.generation(),
        ext: Default::default(),
    })
}

/// One file's off-executor streaming encryption result: the container's own
/// identity and ciphertext size, and its plain file byte count.
struct StreamedDirectMessageContent {
    encrypted: hub_crypto::EncryptedContent,
    plaintext_bytes: u64,
}

/// Runs on a blocking thread: opens `source`, hashes its plaintext once,
/// then stream-encrypts it under a fresh content key straight into `sink`.
fn encrypt_direct_message_attachment_to_stream(
    source: &DmStagingSource,
    sink: CiphertextSink,
    progress: Option<AttachmentUploadProgress>,
) -> Result<StreamedDirectMessageContent, DirectMessageAttachmentError> {
    match source {
        DmStagingSource::File(path) => {
            let mut file = ContentSourceFile::open(path)?;
            let plaintext_bytes = file.byte_len();
            encrypt_dm_reader_to_stream(file.reader(), plaintext_bytes, sink, progress)
        }
        DmStagingSource::Memory(bytes) => encrypt_dm_reader_to_stream(
            &mut io::Cursor::new(&bytes[..]),
            bytes.len() as u64,
            sink,
            progress,
        ),
    }
}

/// [`encrypt_direct_message_attachment_to_stream`] over one opened source.
fn encrypt_dm_reader_to_stream(
    reader: &mut (impl io::Read + Seek),
    plaintext_bytes: u64,
    mut sink: CiphertextSink,
    progress: Option<AttachmentUploadProgress>,
) -> Result<StreamedDirectMessageContent, DirectMessageAttachmentError> {
    let plaintext_blake3 = plaintext_content_hash(reader, plaintext_bytes)?;
    reader.seek(SeekFrom::Start(0))?;
    let mut entropy = OsEntropy;
    let encrypted = encrypt_content_container_stream(
        &mut UploadProgressReader::new(reader, progress.as_ref()),
        plaintext_bytes,
        &mut sink,
        plaintext_blake3,
        &mut entropy,
    )
    .map_err(streamed_content_error)?;
    Ok(StreamedDirectMessageContent {
        encrypted,
        plaintext_bytes,
    })
}

/// Maps the stream cipher's failure: a source that changed between the hash
/// and encrypt passes -- a different hash or a different size -- is a source
/// change the person can fix by selecting the file again; anything else is a
/// content-crypto fault.
fn streamed_content_error(error: ContentCryptoError) -> DirectMessageAttachmentError {
    match error {
        ContentCryptoError::PlaintextHashMismatch | ContentCryptoError::PlaintextSizeMismatch => {
            DirectMessageAttachmentError::SourceChanged
        }
        error => DirectMessageAttachmentError::ContentCrypto(error),
    }
}

/// Stages one sticker's canonical `bytes` for a DM to `peer_account_id`
/// (review M4). An earlier sticker DM this account itself sent in the same
/// conversation, whose one file this device holds and decrypts to exactly
/// `bytes`, is reused as it is: one encrypted copy per sticker and
/// conversation. A peer's sticker is never reused. Otherwise the bytes are
/// encrypted from memory like any file. Refused when the peer is no accepted
/// contact.
pub async fn stage_direct_message_sticker(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    bytes: Vec<u8>,
    now_ms: u64,
) -> Result<StagedDirectMessageSticker, DirectMessageAttachmentError> {
    require_contact(app, local_account, peer_account_id)?;
    let sticker_id = *blake3::hash(&bytes).as_bytes();
    if let Some(claim) =
        reusable_dm_sticker(app, blobs, device, local_account, peer_account_id, &bytes).await?
    {
        return Ok(StagedDirectMessageSticker {
            attachment: claim.attachment.clone(),
            reused: true,
            sticker_id,
            claim,
        });
    }
    let attachment = stage_one(
        app,
        blobs,
        device,
        DmStagingSource::Memory(Arc::from(bytes)),
        ContentFileName::new("sticker.webp".to_owned())
            .map_err(|_| DirectMessageAttachmentError::InvalidSelection)?,
        ContentType::new("image/webp".to_owned())
            .map_err(|_| DirectMessageAttachmentError::InvalidSelection)?,
        now_ms,
        None,
    )
    .await?;
    app.dm_sticker_reuse.remember(
        local_account,
        peer_account_id,
        sticker_id,
        ReusableDmSticker {
            delivery_id: None,
            attachment: attachment.clone(),
            users: 1,
        },
    );
    Ok(StagedDirectMessageSticker {
        claim: DmStickerSendClaim::new(
            app,
            local_account,
            peer_account_id,
            sticker_id,
            attachment.clone(),
        ),
        attachment,
        reused: false,
        sticker_id,
    })
}

/// Ends one send of a sticker [`stage_direct_message_sticker`] staged or
/// reused: `delivered` names the DM it went out in, `None` when the send
/// failed. A failure forgets only this sticker's staged file, and releases
/// its outgoing pin only when no other live send holds it and no DM was
/// delivered with it -- the pin is one per file, shared by every DM that
/// reuses it. The conversation's other stickers stay indexed.
pub fn finish_direct_message_sticker_send(
    staged: &StagedDirectMessageSticker,
    delivered: Option<DeliveryId>,
    now_ms: u64,
) {
    staged.claim.finish(delivered, now_ms);
}

/// The one file of this account's own sticker DM to `peer_account_id` that
/// names `bytes`' id, is held here and decrypts to exactly `bytes`, from the
/// conversation's sticker index, claimed for this send.
async fn reusable_dm_sticker(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    bytes: &[u8],
) -> Result<Option<DmStickerSendClaim>, DirectMessageAttachmentError> {
    let sticker_id = *blake3::hash(bytes).as_bytes();
    if app
        .dm_sticker_reuse
        .needs_load(local_account, peer_account_id)
    {
        let entries = load_reusable_dm_stickers(app, device, local_account, peer_account_id)?;
        app.dm_sticker_reuse
            .install(local_account, peer_account_id, entries);
    }
    let Some(candidate) = app
        .dm_sticker_reuse
        .claim(local_account, peer_account_id, &sticker_id)
    else {
        return Ok(None);
    };
    // Held from here as a guard: a cancelled check below still lets it go.
    let claim = DmStickerSendClaim::new(
        app,
        local_account,
        peer_account_id,
        sticker_id,
        candidate.attachment.clone(),
    );
    // Its pin must still be held; a delivered file must also still be the
    // one its DM names (the DM is still archived and decrypts to `bytes`).
    if !direct_message_attachment_is_local(app, &candidate.attachment) {
        claim.refuse();
        return Ok(None);
    }
    if let Some(delivery_id) = candidate.delivery_id {
        let held = preview_direct_message_attachment(
            app,
            device,
            blobs,
            local_account,
            peer_account_id,
            delivery_id,
            candidate.attachment.content_id,
            hub_core::sticker::STICKER_MAX_BYTES,
        )
        .await;
        if !held.is_ok_and(|held| held == bytes) {
            claim.refuse();
            return Ok(None);
        }
    }
    Ok(Some(claim))
}

/// Reads every archived DM of the conversation once and maps each of this
/// account's own sticker messages by its marker's id.
fn load_reusable_dm_stickers(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
) -> Result<BTreeMap<[u8; 32], ReusableDmSticker>, DirectMessageAttachmentError> {
    let mut entries = BTreeMap::new();
    let mut before = None;
    loop {
        let page = app
            .store()
            .message_archive()
            .page(
                local_account,
                peer_account_id,
                before,
                hub_store::MAX_MESSAGE_ARCHIVE_PAGE,
            )
            .map_err(MessageHistoryError::from)?;
        #[cfg(test)]
        note_reuse_index_page_read();
        for message in &page.messages {
            if message.direction() != LocalMessageDirection::Outgoing
                || message.body() != hub_store::ArchivedMessageBody::Attachments
            {
                continue;
            }
            let Ok(opened) = open_archived(device, message) else {
                continue;
            };
            let (Some(marker), [attachment]) = (&opened.sticker, opened.attachments.as_slice())
            else {
                continue;
            };
            entries.insert(
                marker.sticker_id,
                ReusableDmSticker {
                    delivery_id: Some(message.delivery_id()),
                    attachment: attachment.clone(),
                    users: 0,
                },
            );
        }
        let Some(next) = page.next_before else {
            break;
        };
        before = Some(next);
    }
    Ok(entries)
}

/// A received sticker DM's one file, for a fetch before its bytes are read
/// (review M4): what to fetch and whether this device already holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectMessageStickerAttachment {
    pub content_id: ContentId,
    /// The file's metadata as its DM declares it, which a fetch intent binds.
    pub expected: AttachmentFetchMetadata,
    /// Whether this device holds the file's ciphertext.
    pub held: bool,
}

/// The one file of the sticker DM delivered as `delivery_id` in the
/// conversation with `peer_account_id` (review M4). A DM that carries no
/// sticker marker or other than one file is
/// [`DirectMessageAttachmentError::ContentMismatch`], and one whose file is
/// over [`hub_core::sticker::STICKER_MAX_BYTES`] is
/// [`DirectMessageAttachmentError::PreviewTooLarge`], so neither is fetched.
pub fn direct_message_sticker_attachment(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<DirectMessageStickerAttachment, DirectMessageAttachmentError> {
    let (_, attachment, _) =
        sticker_message_parts(app, device, local_account, peer_account_id, delivery_id)?;
    Ok(DirectMessageStickerAttachment {
        content_id: attachment.content_id,
        expected: AttachmentFetchMetadata {
            file_name: attachment.file_name.as_str().to_owned(),
            media_type: attachment.media_type.as_str().to_owned(),
            plaintext_bytes: attachment.plaintext_bytes,
        },
        held: direct_message_attachment_is_local(app, &attachment),
    })
}

/// The sticker marker and the one file of a sticker DM, the file within the
/// sticker bound.
fn sticker_message_parts(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<
    (
        hub_core::sticker::StickerMarker,
        DirectMessageAttachment,
        LocalMessageDirection,
    ),
    DirectMessageAttachmentError,
> {
    let message = app
        .store()
        .message_archive()
        .message(local_account, delivery_id)
        .map_err(MessageHistoryError::from)?
        .filter(|message| message.peer_account_id() == peer_account_id)
        .ok_or(DirectMessageAttachmentError::MessageNotFound)?;
    let direction = message.direction();
    let opened = open_archived(device, &message)?;
    let (Some(marker), [attachment]) = (opened.sticker, opened.attachments.as_slice()) else {
        return Err(DirectMessageAttachmentError::ContentMismatch);
    };
    let max_bytes = hub_core::sticker::STICKER_MAX_BYTES;
    if attachment.plaintext_bytes > max_bytes {
        return Err(DirectMessageAttachmentError::PreviewTooLarge { max_bytes });
    }
    Ok((marker, attachment.clone(), direction))
}

/// Whether the DM delivered as `delivery_id` is a sticker within its bound, whose file is fetched
/// whatever the reader chose for photos.
pub(crate) fn is_sticker_message(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
) -> bool {
    crate::run_store_work(|| {
        sticker_message_parts(app, device, local_account, peer_account_id, delivery_id).is_ok()
    })
}

/// The canonical WebP of the sticker DM delivered as `delivery_id` in the
/// conversation with `peer_account_id` (review M4). The account's shared
/// sticker store answers first, so an installed pack, a personal sticker or
/// an earlier chat's copy renders without this message's attachment. Otherwise
/// the attachment must be held ([`DirectMessageAttachmentError::NotDownloaded`]
/// before), its bytes hash to the marker's id and decode to the marker's
/// dimensions; anything else is [`DirectMessageAttachmentError::ContentMismatch`]
/// and the conversation shows the ordinary file card. A checked received copy
/// joins the shared store and its per-message ciphertext reference is released.
pub async fn direct_message_sticker_bytes(
    app: &HubApp,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<Vec<u8>, DirectMessageAttachmentError> {
    let (marker, attachment, direction) =
        sticker_message_parts(app, device, local_account, peer_account_id, delivery_id)?;
    if let Some(bytes) = crate::local_sticker_bytes(app, &marker.sticker_id)
        && sticker_bytes_match_marker(&bytes, &marker)
    {
        // The file is another holder's (a pack, a personal sticker, an earlier message): this
        // message needs it too while it is kept, without making it the messages' own.
        if direction == LocalMessageDirection::Incoming
            && let Err(error) =
                crate::sticker_store::note_received_sticker(app, &marker.sticker_id, delivery_id)
        {
            tracing::warn!(?error, "a received DM sticker's mark was not kept");
        }
        return Ok(bytes);
    }
    let bytes = preview_direct_message_attachment(
        app,
        device,
        blobs,
        local_account,
        peer_account_id,
        delivery_id,
        attachment.content_id,
        hub_core::sticker::STICKER_MAX_BYTES,
    )
    .await?;
    if !sticker_bytes_match_marker(&bytes, &marker) {
        return Err(DirectMessageAttachmentError::ContentMismatch);
    }
    let stored = if direction == LocalMessageDirection::Incoming {
        crate::sticker_store::store_received_sticker(app, &bytes, delivery_id)
    } else {
        crate::store_local_sticker(app, &bytes)
    };
    match stored {
        Ok(_) => {
            if direction == LocalMessageDirection::Incoming {
                release_dm_sticker_ciphertext(app, attachment.content_id, system_now_ms());
            }
        }
        Err(error) => {
            tracing::warn!(?error, "a checked DM sticker was not kept locally");
        }
    }
    Ok(bytes)
}

fn sticker_bytes_match_marker(bytes: &[u8], marker: &hub_core::sticker::StickerMarker) -> bool {
    *blake3::hash(bytes).as_bytes() == marker.sticker_id
        && crate::validate_sticker_bytes(bytes).ok() == Some((marker.width, marker.height))
}

/// The shared store's checked plaintext of the sticker DM delivered as
/// `delivery_id`, when that message is a sticker and this device already has
/// its canonical bytes. `Ok(None)` for an ordinary file message.
pub fn direct_message_sticker_local_bytes(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<Option<Vec<u8>>, DirectMessageAttachmentError> {
    match sticker_message_parts(app, device, local_account, peer_account_id, delivery_id) {
        Ok((marker, _, _)) => Ok(crate::local_sticker_bytes(app, &marker.sticker_id)
            .filter(|bytes| sticker_bytes_match_marker(bytes, &marker))),
        Err(
            DirectMessageAttachmentError::ContentMismatch
            | DirectMessageAttachmentError::PreviewTooLarge { .. },
        ) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Drops a received sticker's per-message ciphertext reference once its
/// plaintext is in the shared store; the message itself no longer needs its
/// own copy. Best effort: a pin left behind is only kept longer.
fn release_dm_sticker_ciphertext(app: &HubApp, content_id: ContentId, now_ms: u64) {
    let Ok(Some(record)) = app.store().content_pins().get(content_id) else {
        return;
    };
    let owner_id = pin_owner(LocalMessageDirection::Incoming, content_id);
    if let Some(reference) = record
        .references
        .iter()
        .find(|reference| reference.owner_id == owner_id)
    {
        let _ = app.store().content_pins().remove_reference(
            content_id,
            reference,
            now_ms.max(record.last_used_at_ms),
        );
    }
}

/// Stages one link preview thumbnail (`hub_core::link_preview`), a JPEG the sender
/// re-encoded, from memory as the one file of a DM to `peer_account_id`: it travels as any DM
/// file does, encrypted under its own key, and the DM's preview names it by index. Released
/// with [`release_direct_message_attachments`] when the DM does not go out.
pub async fn stage_direct_message_link_thumbnail(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    bytes: Vec<u8>,
    now_ms: u64,
) -> Result<DirectMessageAttachment, DirectMessageAttachmentError> {
    use hub_core::link_preview::{
        LINK_PREVIEW_THUMBNAIL_BYTES, LINK_PREVIEW_THUMBNAIL_FILE_NAME,
        LINK_PREVIEW_THUMBNAIL_MEDIA_TYPE,
    };
    if bytes.is_empty() || bytes.len() > LINK_PREVIEW_THUMBNAIL_BYTES {
        return Err(DirectMessageAttachmentError::InvalidSelection);
    }
    require_contact(app, local_account, peer_account_id)?;
    stage_one(
        app,
        blobs,
        device,
        DmStagingSource::Memory(Arc::from(bytes)),
        ContentFileName::new(LINK_PREVIEW_THUMBNAIL_FILE_NAME.to_owned())
            .map_err(|_| DirectMessageAttachmentError::InvalidSelection)?,
        ContentType::new(LINK_PREVIEW_THUMBNAIL_MEDIA_TYPE.to_owned())
            .map_err(|_| DirectMessageAttachmentError::InvalidSelection)?,
        now_ms,
        None,
    )
    .await
}

/// Drops the outgoing pins [`stage_direct_message_attachments`] took for
/// `attachments`, for a DM that was never sent. Best effort: a pin left
/// behind is only kept longer. A released file is collected with the rest of
/// the account's unreferenced content, after its grace period.
pub fn release_direct_message_attachments(
    app: &HubApp,
    attachments: &[DirectMessageAttachment],
    now_ms: u64,
) {
    release_outgoing_pins(app.store(), attachments, now_ms);
}

/// [`release_direct_message_attachments`] on the store alone.
fn release_outgoing_pins(
    store: &hub_store::Store,
    attachments: &[DirectMessageAttachment],
    now_ms: u64,
) {
    for attachment in attachments {
        let Ok(Some(record)) = store.content_pins().get(attachment.content_id) else {
            continue;
        };
        let owner_id = pin_owner(LocalMessageDirection::Outgoing, attachment.content_id);
        if let Some(reference) = record
            .references
            .iter()
            .find(|reference| reference.owner_id == owner_id)
        {
            let _ = store.content_pins().remove_reference(
                attachment.content_id,
                reference,
                now_ms.max(record.last_used_at_ms),
            );
        }
    }
}

/// Whether this device holds `attachment`'s exact ciphertext under a live
/// pin: the sender's own copy, or a download.
pub(crate) fn direct_message_attachment_is_local(
    app: &HubApp,
    attachment: &DirectMessageAttachment,
) -> bool {
    let Ok(Some(record)) = app.store().content_pins().get(attachment.content_id) else {
        return false;
    };
    app.store()
        .content_pins()
        .content_pin_verified(&record)
        .unwrap_or(false)
        && record.hash == attachment.ciphertext_blob_hash
        && record.ciphertext_bytes == attachment.ciphertext_bytes
        && record.has_live_reference(system_now_ms())
}

/// One file of the DM archived under `delivery_id` in the conversation with
/// `peer_account_id`, as its conversation message shows it: what its sender
/// claims, and whether this device holds it.
pub fn direct_message_attachment(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
) -> Result<ConversationAttachment, DirectMessageAttachmentError> {
    let resolved = resolve_attachment(
        app,
        device,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )?;
    Ok(conversation_attachment(app, &resolved.attachment))
}

/// Downloads one file of a DM this device holds no copy of (see this
/// module's doc): `content_id` of the DM archived under `delivery_id` in the
/// conversation with `peer_account_id`, received or sent by this account,
/// from the first device that may hold it and serves it. `pub(crate)`
/// because only `crate::AccountAttachmentFetcher::fetch_direct_message_attachment`
/// shares `guards` -- one fetch per content id at a time -- across every
/// fetch the account runs.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_direct_message_attachment(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    guards: &ScopedAttachmentFetchGuards,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
    intent: &AttachmentFetchIntent,
) -> Result<DirectMessageAttachmentFetchOutcome, DirectMessageAttachmentFetchError> {
    let _content_operation = app
        .begin_content_operation()
        .map_err(|_| DirectMessageAttachmentFetchError::ContentUnavailable)?;
    // FT-08: hold the phone's background window while the file crosses; a system expiry only
    // suspends a first fetch, which carries on after resume while the process survives.
    let _transfer = app.begin_attachment_transfer();
    let local_endpoint = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
    // The archived DM is opened and decrypted, and the contact and local device checked, off
    // the async worker (R-DESK-1).
    let resolve = || {
        crate::run_store_work(|| {
            let resolved = resolve_attachment(
                app,
                device,
                local_account,
                peer_account_id,
                delivery_id,
                content_id,
            )?;
            validate_fetch_attachment(app, local_account, peer_account_id, &resolved, intent)?;
            require_fetch_local_device(app, device, local_account, local_endpoint)?;
            if direct_message_attachment_is_local(app, &resolved.attachment) {
                return Err(DirectMessageAttachmentFetchError::AlreadyAvailable);
            }
            Ok(resolved)
        })
    };
    resolve()?;
    let _guard = guards.acquire(content_id).await;
    // Archive retention/clearing or current contact authority may have changed
    // while another fetch held the real per-content guard.
    let resolved = resolve()?;
    let direction = resolved.direction;
    let attachment = resolved.attachment;
    let _progress = app
        .attachment_downloads
        .track(crate::RunningAttachmentDownload {
            file: crate::AttachmentDownloadFile::DirectMessage(content_id),
            ciphertext_blob_hash: attachment.ciphertext_blob_hash,
            ciphertext_bytes: attachment.ciphertext_bytes,
        });
    let fetched = fetch_from_sources(
        app,
        endpoint,
        blobs,
        device,
        local_account,
        peer_account_id,
        direction,
        &attachment,
    )
    .await;
    // Test round #14: a provider this device does not know yet (the peer's new device) gets one
    // refresh of the peer's manifest, then one more try.
    let (verified, served_by) = match fetched {
        Err(
            error @ (DirectMessageAttachmentFetchError::ProviderUnknown
            | DirectMessageAttachmentFetchError::ProviderDeviceGone),
        ) if direction == LocalMessageDirection::Incoming => {
            if !refresh_peer_manifest(
                app,
                endpoint,
                guards,
                device,
                local_account,
                peer_account_id,
            )
            .await
            {
                return Err(error);
            }
            fetch_from_sources(
                app,
                endpoint,
                blobs,
                device,
                local_account,
                peer_account_id,
                direction,
                &attachment,
            )
            .await?
        }
        fetched => fetched?,
    };
    let captured = CapturedFetch {
        delivery_id,
        content_id,
        direction,
        attachment: &attachment,
        served_by,
        local_endpoint,
    };
    let now_ms = system_now_ms();
    // Persist: a cancelled persist is a crash before its commit, which leaves at
    // most an orphan pin the reconciliation reclaims.
    let persist = async {
        let _blob_operation = app.acquire_physical_blob_operation().await;
        // E1/G-08: durability and the journal record belong to persist, not the
        // plan that found the copy complete.
        blobs.finish_verified_space_blob(&verified).await?;
        // Re-resolve after all transport waits; no changed archive, serving device,
        // block, known loss or local device can acquire the downloaded-copy reference.
        crate::run_store_work(|| {
            revalidate_fetch_before_keep(
                app,
                device,
                local_account,
                peer_account_id,
                intent,
                &captured,
            )
        })?;
        let inserted = blobs
            .install_verified_content_pin(&verified, content_id)
            .await?;
        // Installation may await filesystem work. Recheck before the synchronous
        // reference commit, then retire only a physical pin inserted by this fetch.
        // Store work (R-DESK-1): the commit writes, never inline on a worker.
        let commit = crate::run_store_work(|| {
            revalidate_fetch_before_keep(
                app,
                device,
                local_account,
                peer_account_id,
                intent,
                &captured,
            )
            .and_then(|()| {
                // The copy is pinned in its DM's own direction, so pin
                // reconciliation keeps it for as long as that DM, and a sent
                // file's copy is served like the sending device's.
                app.store()
                    .content_pins()
                    .add_reference(
                        content_id,
                        attachment.ciphertext_blob_hash,
                        attachment.ciphertext_bytes,
                        pin_reference(direction, content_id, now_ms),
                        now_ms,
                    )
                    .map(|_| ())
                    .map_err(DirectMessageAttachmentFetchError::from)
            })
        });
        if let Err(error) = commit {
            if inserted {
                let _ = blobs
                    .remove_content_pin_if_hash(ContentPin {
                        content_id,
                        hash: attachment.ciphertext_blob_hash,
                    })
                    .await;
            }
            return Err(error);
        }
        if !crate::content_reconcile::confirm_content_pin(
            app,
            blobs,
            content_id,
            attachment.ciphertext_blob_hash,
            attachment.ciphertext_bytes,
            now_ms,
        )
        .await?
        {
            return Err(hub_store::ContentPinStoreError::ReferenceConflict.into());
        }
        Ok::<(), DirectMessageAttachmentFetchError>(())
    };
    within(
        AttachmentFetchPhase::Persist,
        PERSIST_DEADLINE,
        persist,
        DirectMessageAttachmentFetchError::Stalled,
    )
    .await?;
    let _ = app.publish_state_invalidation(
        local_account,
        [StateInvalidationScope::Conversation { peer_account_id }],
    );
    Ok(DirectMessageAttachmentFetchOutcome {
        content_id,
        ciphertext_blob_hash: attachment.ciphertext_blob_hash,
        ciphertext_bytes: attachment.ciphertext_bytes,
        peer_account_id,
        provider_endpoint_id: served_by.map(|served| served.endpoint),
    })
}

/// One refresh of `peer`'s manifest for a fetch whose provider is unknown here. Fetches that wait
/// for it skip their own when the peer's card changed meanwhile. True when the card changed.
async fn refresh_peer_manifest(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    guards: &ScopedAttachmentFetchGuards,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer: AccountId,
) -> bool {
    let card_manifest = || {
        app.store()
            .hub_cards()
            .current(peer)
            .ok()
            .flatten()
            .map(|card| card.manifest_id())
    };
    let before = card_manifest();
    let _turn = guards.peer_refresh.lock().await;
    if card_manifest() == before {
        let refreshed = app
            .manifest_refresh()
            .refresh_accepted_contact_any_device(
                endpoint,
                local_account,
                device,
                peer,
                None,
                &mut hub_crypto::OsEntropy,
            )
            .await;
        if let Err(error) = refreshed {
            tracing::info!(?error, "DM file: the sender's manifest refresh failed");
        }
    }
    card_manifest() != before
}

/// A device a fetch may take a file from (see this module's doc, "Every
/// device of both accounts").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FetchSource {
    /// One of this account's other current devices.
    Sibling {
        device_id: DeviceId,
        device_generation: u32,
    },
    /// One of the conversation peer's current devices.
    Peer {
        device_id: DeviceId,
        device_generation: u32,
    },
}

impl FetchSource {
    fn device(self) -> (DeviceId, u32) {
        match self {
            Self::Sibling {
                device_id,
                device_generation,
            }
            | Self::Peer {
                device_id,
                device_generation,
            } => (device_id, device_generation),
        }
    }
}

/// The device that served a fetched file, and the endpoint it answered on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ServedBy {
    source: FetchSource,
    endpoint: IrohEndpointId,
}

/// What is known of `source`, which answers on `endpoint`, before it is dialed: a connection
/// with it (`live`), an answer or an online state of its own lately, or a dial that just failed.
fn source_reach(
    app: &HubApp,
    local_account: AccountId,
    peer_account_id: AccountId,
    source: FetchSource,
    endpoint: IrohEndpointId,
    live: &BTreeSet<IrohEndpointId>,
) -> Reach {
    let device = source.device();
    let account = match source {
        FetchSource::Sibling { .. } => local_account,
        FetchSource::Peer { .. } => peer_account_id,
    };
    if live.contains(&endpoint)
        || app.direct_contacts.device_answered(device, system_now_ms())
        || crate::scoped_room::device_shows_online(app, account, device.0)
    {
        Reach::Reachable
    } else if app.unreachable_devices.is_waiting(endpoint.as_bytes()) {
        Reach::Unreachable
    } else {
        Reach::Unknown
    }
}

/// Everything a fetch captured before its transfer, which must still hold
/// when the downloaded copy is kept.
struct CapturedFetch<'a> {
    delivery_id: DeliveryId,
    content_id: ContentId,
    direction: LocalMessageDirection,
    attachment: &'a DirectMessageAttachment,
    served_by: Option<ServedBy>,
    local_endpoint: IrohEndpointId,
}

/// The devices a fetch may ask, in order (this module's doc, "Every device of
/// both accounts"): the provider the DM names, this account's other current
/// devices, then the peer's. Also returns why
/// the provider itself is not among them, when it is not: this very device
/// ([`DirectMessageAttachmentFetchError::OwnCopyMissing`]), no longer active
/// ([`DirectMessageAttachmentFetchError::ProviderDeviceGone`]), or a peer
/// whose current devices are unknown
/// ([`DirectMessageAttachmentFetchError::ProviderUnknown`]).
fn fetch_sources(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    attachment: &DirectMessageAttachment,
) -> (Vec<FetchSource>, Option<DirectMessageAttachmentFetchError>) {
    let is_self = |device_id, device_generation| {
        device_id == device.device_id() && device_generation == device.generation()
    };
    let is_provider = |device_id, device_generation| {
        device_id == attachment.provider_device_id
            && device_generation == attachment.provider_device_generation
    };
    let siblings: Vec<FetchSource> = app
        .current_manifest_authority(local_account)
        .map(|current| {
            current
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .filter(|entry| !is_self(entry.device_id, entry.device_generation))
                .map(|entry| FetchSource::Sibling {
                    device_id: entry.device_id,
                    device_generation: entry.device_generation,
                })
                .collect()
        })
        .unwrap_or_default();
    let peers: Option<Vec<FetchSource>> = app
        .store()
        .peer_governance()
        .snapshot_with_guard(local_account, peer_account_id)
        .ok()
        .and_then(|(known, guard)| {
            if known.is_none_or(|known| known.frontier.refresh_required) {
                return None;
            }
            let manifest = guard.current_manifest()?;
            (manifest.id_body.account_id == peer_account_id).then(|| {
                manifest
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .map(|entry| FetchSource::Peer {
                        device_id: entry.device_id,
                        device_generation: entry.device_generation,
                    })
                    .collect()
            })
        });
    let source_is_provider = |source: &FetchSource| match *source {
        FetchSource::Sibling {
            device_id,
            device_generation,
        }
        | FetchSource::Peer {
            device_id,
            device_generation,
        } => is_provider(device_id, device_generation),
    };
    let (provider, provider_error) = match direction {
        // A file this account sent: the provider is one of its own devices.
        LocalMessageDirection::Outgoing => {
            if is_self(
                attachment.provider_device_id,
                attachment.provider_device_generation,
            ) {
                (
                    None,
                    Some(DirectMessageAttachmentFetchError::OwnCopyMissing),
                )
            } else {
                match siblings.iter().find(|source| source_is_provider(source)) {
                    Some(source) => (Some(*source), None),
                    None => (
                        None,
                        Some(DirectMessageAttachmentFetchError::ProviderDeviceGone),
                    ),
                }
            }
        }
        LocalMessageDirection::Incoming => match &peers {
            None => (
                None,
                Some(DirectMessageAttachmentFetchError::ProviderUnknown),
            ),
            Some(peers) => match peers.iter().find(|source| source_is_provider(source)) {
                Some(source) => (Some(*source), None),
                None => (
                    None,
                    Some(DirectMessageAttachmentFetchError::ProviderDeviceGone),
                ),
            },
        },
    };
    let sources = provider
        .into_iter()
        .chain(
            siblings
                .into_iter()
                .chain(peers.into_iter().flatten())
                .filter(|source| !source_is_provider(source)),
        )
        .collect();
    (sources, provider_error)
}

/// `sources` with the `named` ones first, then the others from `start` on,
/// wrapping around: the order one fetch asks them in ([`FetchRotations`]).
fn fetch_order<T>(mut sources: Vec<T>, named: usize, start: usize) -> Vec<T> {
    let others = &mut sources[named..];
    if !others.is_empty() {
        let start = start % others.len();
        others.rotate_left(start);
    }
    sources
}

/// Of two failed attempts' errors, the one the fetch ends with: a fault of this device's own (a
/// full disk) meets every other device's bytes too, so it stands; a transfer that broke or a busy
/// device says more about when to try again than a refusal, that more than a device out of
/// reach, and any of them more than one that needs to update. The earlier one stands among equals.
fn telling_error(
    held: Option<DirectMessageAttachmentFetchError>,
    next: DirectMessageAttachmentFetchError,
) -> DirectMessageAttachmentFetchError {
    use crate::dm_attachment_retries::{interrupted, waits_for_holder};
    let rank = |error: &DirectMessageAttachmentFetchError| {
        let transfer = matches!(error, DirectMessageAttachmentFetchError::Transfer(_));
        match (waits_for_holder(error), transfer) {
            (false, true) => 4,
            (true, _) if interrupted(error) => 3,
            (true, true) => 2,
            (true, false) => 1,
            (false, false) => 0,
        }
    };
    match held {
        Some(held) if rank(&held) >= rank(&next) => held,
        _ => next,
    }
}

/// Plans what the blob store still lacks of `attachment`.
async fn plan_missing(
    blobs: &FilesystemBlobStore,
    attachment: &DirectMessageAttachment,
) -> Result<SpaceBlobFetchPreparation, DirectMessageAttachmentFetchError> {
    within(
        AttachmentFetchPhase::Plan,
        PLAN_DEADLINE,
        async {
            blobs
                .prepare_space_blob_fetch(
                    attachment.ciphertext_blob_hash,
                    attachment.ciphertext_bytes,
                )
                .await
                .map_err(DirectMessageAttachmentFetchError::from)
        },
        DirectMessageAttachmentFetchError::Stalled,
    )
    .await
}

/// Runs the fetch against [`fetch_sources`] until one device serves the whole verified
/// ciphertext or [`MAX_FETCH_SOURCES`] were asked, dialing them as [`dial_order`] says; a failed
/// fetch's next try resumes with the first device this one did not ask ([`FetchRotations`]).
/// One device at a time is asked for the file, and each time only for what the
/// blob store still lacks, so a transfer cut off half way resumes from the
/// next device. A peer's device is asked only while the peer is an accepted
/// contact. When every device fails, the error is the most telling transfer or
/// connection failure ([`telling_error`]), else why the provider could not be asked.
#[allow(clippy::too_many_arguments)]
async fn fetch_from_sources(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    blobs: &FilesystemBlobStore,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    direction: LocalMessageDirection,
    attachment: &DirectMessageAttachment,
) -> Result<(VerifiedSpaceBlobDownload, Option<ServedBy>), DirectMessageAttachmentFetchError> {
    let rotations = &app.dm_fetch_rotations;
    // Complete already, whoever brought it: no device is asked.
    if let SpaceBlobFetchPreparation::Local(verified) = plan_missing(blobs, attachment).await? {
        rotations.forget(attachment.content_id);
        return Ok((verified, None));
    }
    let live = hub_net::live_peers(endpoint.id());
    let provider = (
        attachment.provider_device_id,
        attachment.provider_device_generation,
    );
    // `fetch_sources` validates this account's governance and every address reads its device's
    // current route: store work.
    let (candidates, start, named, provider_error) = crate::run_store_work(|| {
        let (sources, provider_error) = fetch_sources(
            app,
            device,
            local_account,
            peer_account_id,
            direction,
            attachment,
        );
        let named = usize::from(
            sources
                .first()
                .is_some_and(|source| source.device() == provider),
        );
        let start = rotations.start(attachment.content_id, sources.len() - named);
        let candidates: Vec<_> = fetch_order(sources, named, start)
            .into_iter()
            .map(|source| {
                (
                    source,
                    source_address(app, local_account, peer_account_id, source, system_now_ms()),
                )
            })
            .collect();
        (candidates, start, named, provider_error)
    });
    let reach: Vec<Reach> = candidates
        .iter()
        .map(|(source, address)| {
            address.as_ref().map_or(Reach::Unknown, |address| {
                let endpoint = IrohEndpointId::from_bytes(*address.id.as_bytes());
                source_reach(
                    app,
                    local_account,
                    peer_account_id,
                    *source,
                    endpoint,
                    &live,
                )
            })
        })
        .collect();
    let mut passed = vec![false; candidates.len()];
    let mut candidates: Vec<_> = candidates.into_iter().map(Some).collect();
    let mut order = ask_order(&reach).into_iter();
    let mut transfer_error = None;
    let mut resolution_error = provider_error;
    let mut contact_error = None;
    let mut asked = 0;
    let mut dials = StaggeredDials::new();
    while let Some((source, address, dialed)) = dials
        .next(|| {
            while asked < MAX_FETCH_SOURCES {
                let place = order.next()?;
                passed[place] = true;
                let (source, address) = candidates[place].take()?;
                if matches!(source, FetchSource::Peer { .. })
                    && let Err(error) = crate::run_store_work(|| {
                        require_contact(app, local_account, peer_account_id)
                    })
                {
                    contact_error.get_or_insert(DirectMessageAttachmentFetchError::from(error));
                    continue;
                }
                match address {
                    Ok(address) => {
                        asked += 1;
                        return Some(async move {
                            let dialed =
                                dial_device(endpoint, app.blob_connection_pool(), address.clone())
                                    .await;
                            (source, address, dialed)
                        });
                    }
                    Err(error) => {
                        resolution_error.get_or_insert(error);
                    }
                }
            }
            None
        })
        .await
    {
        let served = ServedBy {
            source,
            endpoint: IrohEndpointId::from_bytes(*address.id.as_bytes()),
        };
        let fetched = match dialed {
            Ok(connection) => match plan_missing(blobs, attachment).await? {
                SpaceBlobFetchPreparation::Local(verified) => {
                    rotations.forget(attachment.content_id);
                    return Ok((verified, None));
                }
                SpaceBlobFetchPreparation::Remote(prepared) => {
                    get_from_device(blobs, &connection, prepared, attachment.ciphertext_bytes).await
                }
            },
            Err(error) => Err(error),
        };
        match fetched {
            Ok(verified) => {
                rotations.forget(attachment.content_id);
                return Ok((verified, Some(served)));
            }
            Err(error) => {
                // Says whether the device refused, was busy or broke off, as far as the
                // protocol tells (`hub_net::BlobFetchInterruption`), or was not reached.
                tracing::info!(
                    ?source,
                    ?error,
                    "DM file: a device that may hold it did not serve it"
                );
                transfer_error = Some(telling_error(transfer_error.take(), error));
            }
        }
    }
    // The next try starts with the first device this one had no place for.
    let others = &passed[named..];
    let next = others
        .iter()
        .position(|passed| !passed)
        .unwrap_or(others.len());
    rotations.advance(attachment.content_id, start + next);
    Err(transfer_error
        .or(resolution_error)
        .or(contact_error)
        .unwrap_or(DirectMessageAttachmentFetchError::ProviderUnknown))
}

/// The pooled connection to `address`, dialed within [`PROVIDER_CONNECT_TIMEOUT`].
async fn dial_device(
    endpoint: &IrohEndpoint,
    connections: &hub_net::BlobConnectionPool,
    address: IrohEndpointAddr,
) -> Result<hub_net::PooledBlobConnection, DirectMessageAttachmentFetchError> {
    tokio::time::timeout(
        PROVIDER_CONNECT_TIMEOUT,
        connections.connection(
            endpoint,
            address,
            Some(hub_net::blob_fetch_transport_config()),
        ),
    )
    .await
    .map_err(|_| DirectMessageAttachmentFetchError::ProviderUnreachable)?
    .map_err(|error| match error {
        hub_net::AlpnConnectError::PeerLacksProtocol(_) => {
            DirectMessageAttachmentFetchError::ProviderNeedsUpdate
        }
        hub_net::AlpnConnectError::Connect(_) | hub_net::AlpnConnectError::PoolFull => {
            DirectMessageAttachmentFetchError::ProviderUnreachable
        }
    })
}

/// Runs the prepared GET on `connection`.
async fn get_from_device(
    blobs: &FilesystemBlobStore,
    connection: &hub_net::PooledBlobConnection,
    prepared: PreparedSpaceBlobFetch,
    ciphertext_bytes: u64,
) -> Result<VerifiedSpaceBlobDownload, DirectMessageAttachmentFetchError> {
    let _stream_slot = connection.stream_slot().await;
    let result = within(
        AttachmentFetchPhase::Transfer,
        transfer_deadline(ciphertext_bytes),
        async {
            blobs
                .execute_space_blob_fetch(connection.connection(), prepared)
                .await
                .map_err(DirectMessageAttachmentFetchError::Transfer)
        },
        DirectMessageAttachmentFetchError::Stalled,
    )
    .await;
    #[cfg(feature = "swarm-hooks")]
    if result.is_ok() {
        crate::swarm_hooks::note_dm_transfer(&connection.connection());
    }
    result
}

/// Checks the fresh archived descriptor and current contact authority before
/// any network/runtime work. Local availability never bypasses fetch policy.
#[allow(clippy::too_many_arguments)]
pub fn preflight_direct_message_attachment_fetch(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
    intent: &AttachmentFetchIntent,
) -> Result<bool, DirectMessageAttachmentFetchError> {
    let resolved = resolve_attachment(
        app,
        device,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )?;
    validate_fetch_attachment(app, local_account, peer_account_id, &resolved, intent)?;
    Ok(direct_message_attachment_is_local(
        app,
        &resolved.attachment,
    ))
}

/// Whether `window_bytes`, what this peer's incoming files declared within the rolling window
/// ([`window_start_ms`]), have used up the automatic-download budget. The reader may still
/// download a file explicitly; the budget only stops silent growth, and it frees up as the window
/// moves on.
pub(crate) fn automatic_download_budget_exhausted(window_bytes: u64) -> bool {
    window_bytes >= hub_store::MAX_AUTOMATIC_DM_DOWNLOAD_BYTES
}

/// The start of the window the automatic-download budget counts over, at `now_ms`.
pub(crate) fn window_start_ms(now_ms: u64) -> u64 {
    now_ms.saturating_sub(hub_store::AUTOMATIC_DM_DOWNLOAD_WINDOW_MS)
}

fn validate_fetch_attachment(
    app: &HubApp,
    local_account: AccountId,
    peer_account_id: AccountId,
    resolved: &ResolvedAttachment,
    intent: &AttachmentFetchIntent,
) -> Result<(), DirectMessageAttachmentFetchError> {
    let attachment = &resolved.attachment;
    intent.validate(&AttachmentFetchMetadata {
        file_name: attachment.file_name.as_str().to_owned(),
        media_type: attachment.media_type.as_str().to_owned(),
        plaintext_bytes: attachment.plaintext_bytes,
    })?;
    if intent.purpose == AttachmentFetchPurpose::Automatic
        && resolved.direction == LocalMessageDirection::Incoming
    {
        let window_bytes = app
            .store()
            .message_archive()
            .incoming_attachment_bytes_since(
                local_account,
                peer_account_id,
                window_start_ms(hub_core::time::unix_now_ms_saturating()),
            )
            .map_err(|_| DirectMessageAttachmentFetchError::ContentUnavailable)?;
        if automatic_download_budget_exhausted(window_bytes) {
            return Err(DirectMessageAttachmentFetchError::AutomaticDownloadBudget);
        }
    }
    // The fetch transfers `ciphertext_bytes`, which the DM declares apart from
    // its plaintext. Container length is strictly increasing with plaintext
    // length, every chunk's tag included, so requiring the exact framing binds
    // the bytes fetched to the size the intent's limit just bounded.
    let framed = hub_core::content::ContentContainerHeader::new(
        attachment.content_id,
        [0; 16],
        attachment.plaintext_bytes,
    )
    .and_then(|header| header.ciphertext_bytes())
    .map_err(|_| AttachmentFetchIntentError::ReferenceMismatch)?;
    if framed != attachment.ciphertext_bytes {
        return Err(AttachmentFetchIntentError::ReferenceMismatch.into());
    }
    // A received file is fetched only while its sender is a contact. A sent
    // one may come from this account's own devices whatever the peer's
    // standing; `fetch_from_sources` asks the peer's devices only while it is
    // a contact.
    if resolved.direction == LocalMessageDirection::Incoming
        && !direct_message_attachment_is_local(app, attachment)
    {
        require_contact(app, local_account, peer_account_id)?;
    }
    Ok(())
}

/// Reads one file of a DM this device holds into memory, for the in-app
/// viewer: [`DirectMessageAttachmentError::NotDownloaded`] until it is
/// fetched, and [`DirectMessageAttachmentError::PreviewTooLarge`] when its
/// plaintext passes `max_bytes` -- refused up front when the DM claims more,
/// and stopped there when the container holds more than it claims. The
/// bytes are returned only once the whole container authenticated.
#[allow(clippy::too_many_arguments)]
pub async fn preview_direct_message_attachment(
    app: &HubApp,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
    max_bytes: u64,
) -> Result<Vec<u8>, DirectMessageAttachmentError> {
    let opened = open_local_attachment(
        app,
        device,
        blobs,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )
    .await?;
    if opened.attachment.plaintext_bytes > max_bytes {
        return Err(DirectMessageAttachmentError::PreviewTooLarge { max_bytes });
    }
    let capacity = usize::try_from(opened.attachment.plaintext_bytes).unwrap_or_default();
    let task: BlockingContentTask<Vec<u8>, DirectMessageAttachmentError> =
        BlockingContentTask::spawn(move |cancelled| {
            decrypt_to_memory(opened, capacity, max_bytes, &cancelled)
        });
    task.wait().await?
}

/// Writes one file of a DM this device holds to `destination`, which must
/// not exist yet: decrypted into hidden staging beside it and moved into
/// place, without replacing anything, only once the whole container
/// authenticated and matched its DM.
#[allow(clippy::too_many_arguments)]
pub async fn export_direct_message_attachment(
    app: &HubApp,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
    destination: &Path,
) -> Result<DirectMessageAttachmentExportOutcome, DirectMessageAttachmentError> {
    export_direct_message_attachment_with_protection(
        app,
        device,
        blobs,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
        destination,
        Box::new(|_, _| Ok(())),
    )
    .await
}

/// Desktop received-file export: protection runs on authenticated staging,
/// before its non-overwriting publication. Existing core callers keep their API.
#[allow(clippy::too_many_arguments)]
pub async fn export_direct_message_attachment_with_protection(
    app: &HubApp,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
    destination: &Path,
    protect: crate::AttachmentExportProtection,
) -> Result<DirectMessageAttachmentExportOutcome, DirectMessageAttachmentError> {
    let parent = destination
        .parent()
        .ok_or(DirectMessageAttachmentError::ExportDestinationInvalid)?
        .to_path_buf();
    // A received sticker's per-message ciphertext may have been released
    // after its plaintext joined the shared store; export the checked sticker
    // bytes instead of asking for the missing container.
    if let Ok((marker, attachment, _)) =
        sticker_message_parts(app, device, local_account, peer_account_id, delivery_id)
        && attachment.content_id == content_id
        && let Some(bytes) = crate::local_sticker_bytes(app, &marker.sticker_id)
            .filter(|bytes| sticker_bytes_match_marker(bytes, &marker))
    {
        let task_destination = destination.to_path_buf();
        let task: BlockingContentTask<u64, DirectMessageAttachmentError> =
            BlockingContentTask::spawn(move |cancelled| {
                publish_plaintext_bytes(bytes, &parent, &task_destination, &cancelled, protect)
            });
        let file_bytes = task.wait().await??;
        return Ok(DirectMessageAttachmentExportOutcome {
            destination: destination.to_path_buf(),
            file_bytes,
        });
    }
    let opened = open_local_attachment(
        app,
        device,
        blobs,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )
    .await?;
    let task_destination = destination.to_path_buf();
    let task: BlockingContentTask<u64, DirectMessageAttachmentError> =
        BlockingContentTask::spawn(move |cancelled| {
            decrypt_and_publish(opened, &parent, &task_destination, &cancelled, protect)
        });
    let file_bytes = task.wait().await??;
    Ok(DirectMessageAttachmentExportOutcome {
        destination: destination.to_path_buf(),
        file_bytes,
    })
}

/// Reads one file of a DM this device holds into memory, decrypted, at most
/// `max_bytes`: the mini app runner's bundle read (note 33, S3). The container
/// authenticates and matches its DM before any byte is returned.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn read_direct_message_attachment_bytes(
    app: &HubApp,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
    max_bytes: u64,
) -> Result<Vec<u8>, DirectMessageAttachmentError> {
    let opened = open_local_attachment(
        app,
        device,
        blobs,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )
    .await?;
    let capacity = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let task: BlockingContentTask<Vec<u8>, DirectMessageAttachmentError> =
        BlockingContentTask::spawn(move |cancelled| {
            decrypt_to_memory(opened, capacity, max_bytes, &cancelled)
        });
    task.wait().await?
}

/// The bounded prefix an inspection keeps, and whether the file is a
/// zip-family archive listing risky entries (G10).
pub struct DirectMessageAttachmentInspection {
    pub prefix: Vec<u8>,
    pub archive_risky: bool,
}

/// Retains at most 64 KiB (and an archive's directory tail) while
/// authenticating the complete local container.
#[allow(clippy::too_many_arguments)]
pub async fn inspect_direct_message_attachment_prefix(
    app: &HubApp,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
) -> Result<DirectMessageAttachmentInspection, DirectMessageAttachmentError> {
    let opened = open_local_attachment(
        app,
        device,
        blobs,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )
    .await?;
    let task: BlockingContentTask<DirectMessageAttachmentInspection, DirectMessageAttachmentError> =
        BlockingContentTask::spawn(move |cancelled| {
            let OpenedAttachment {
                attachment,
                mut ciphertext,
            } = opened;
            let mut sink =
                crate::attachment_safety::AttachmentPrefixSink::new(Arc::clone(&cancelled));
            let verified = decrypt_content_container_to_staging_cancellable(
                &mut ciphertext,
                &mut sink,
                &content_key(&attachment),
                &cancelled,
            )?;
            require_named_content(&attachment, &verified)?;
            Ok(DirectMessageAttachmentInspection {
                archive_risky: sink.archive_risky(),
                prefix: sink.bytes,
            })
        });
    task.wait().await?
}

/// One file resolved from its archived DM.
pub(crate) struct ResolvedAttachment {
    pub(crate) direction: LocalMessageDirection,
    pub(crate) attachment: DirectMessageAttachment,
}

/// One file this device holds, resolved and ready to decrypt.
struct OpenedAttachment {
    attachment: DirectMessageAttachment,
    ciphertext: SyncIoBridge<CiphertextBlobReader>,
}

pub(crate) fn resolve_attachment(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
) -> Result<ResolvedAttachment, DirectMessageAttachmentError> {
    let archived = app
        .store()
        .message_archive()
        .message(local_account, delivery_id)
        .map_err(MessageHistoryError::from)?
        .filter(|archived| archived.peer_account_id() == peer_account_id)
        .ok_or(DirectMessageAttachmentError::MessageNotFound)?;
    let attachment = open_archived(device, &archived)?
        .attachments
        .into_iter()
        .find(|attachment| attachment.content_id == content_id)
        .ok_or(DirectMessageAttachmentError::AttachmentNotFound)?;
    Ok(ResolvedAttachment {
        direction: archived.direction(),
        attachment,
    })
}

async fn open_local_attachment(
    app: &HubApp,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
) -> Result<OpenedAttachment, DirectMessageAttachmentError> {
    let resolved = resolve_attachment(
        app,
        device,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )?;
    let attachment = resolved.attachment;
    if !direct_message_attachment_is_local(app, &attachment) {
        return Err(DirectMessageAttachmentError::NotDownloaded);
    }
    let (stored, reader) = blobs
        .open_verified_ciphertext(attachment.ciphertext_blob_hash)
        .await?;
    if stored.ciphertext_size != attachment.ciphertext_bytes {
        return Err(DirectMessageAttachmentError::CiphertextSizeMismatch);
    }
    // Test round 1, T38: opening a received file is a use, the recency the
    // contribution settings release copies by.
    crate::content_resource_policy::note_content_use(app, attachment.ciphertext_blob_hash);
    Ok(OpenedAttachment {
        attachment,
        ciphertext: SyncIoBridge::new(reader),
    })
}

/// Runs on a blocking thread: decrypts into a [`CappedBuffer`] of at most
/// `max_bytes` and returns its bytes only once the container authenticated
/// and matched its DM.
fn decrypt_to_memory(
    opened: OpenedAttachment,
    capacity: usize,
    max_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, DirectMessageAttachmentError> {
    let OpenedAttachment {
        attachment,
        mut ciphertext,
    } = opened;
    let mut buffer = CappedBuffer {
        bytes: Vec::with_capacity(capacity),
        limit: max_bytes,
        exceeded: false,
    };
    let verified = decrypt_content_container_to_staging_cancellable(
        &mut ciphertext,
        &mut buffer,
        &content_key(&attachment),
        cancelled,
    );
    if buffer.exceeded {
        return Err(DirectMessageAttachmentError::PreviewTooLarge { max_bytes });
    }
    require_named_content(&attachment, &verified?)?;
    Ok(buffer.bytes)
}

/// Runs on a blocking thread: writes already-checked plaintext into a
/// [`tempfile::NamedTempFile`] beside `destination` and publishes it with the
/// same no-replace protection as a decrypted export.
fn publish_plaintext_bytes(
    bytes: Vec<u8>,
    parent: &Path,
    destination: &Path,
    cancelled: &AtomicBool,
    protect: crate::AttachmentExportProtection,
) -> Result<u64, DirectMessageAttachmentError> {
    let file_bytes = bytes.len() as u64;
    let mut staging = tempfile::NamedTempFile::new_in(parent)?;
    staging.write_all(&bytes)?;
    crate::attachment_safety::publish_attachment(staging, destination, protect, cancelled)?;
    Ok(file_bytes)
}

/// Runs on a blocking thread: decrypts into a [`tempfile::NamedTempFile`]
/// beside `destination` and moves it there with a no-replace rename, only
/// once the container authenticated and matched its DM.
fn decrypt_and_publish(
    opened: OpenedAttachment,
    parent: &Path,
    destination: &Path,
    cancelled: &AtomicBool,
    protect: crate::AttachmentExportProtection,
) -> Result<u64, DirectMessageAttachmentError> {
    let OpenedAttachment {
        attachment,
        mut ciphertext,
    } = opened;
    let mut staging = tempfile::NamedTempFile::new_in(parent)?;
    let verified = decrypt_content_container_to_staging_cancellable(
        &mut ciphertext,
        staging.as_file_mut(),
        &content_key(&attachment),
        cancelled,
    )?;
    require_named_content(&attachment, &verified)?;
    crate::attachment_safety::publish_attachment(staging, destination, protect, cancelled)?;
    Ok(verified.plaintext_bytes())
}

fn require_named_content(
    attachment: &DirectMessageAttachment,
    verified: &VerifiedContent,
) -> Result<(), DirectMessageAttachmentError> {
    if verified.content_id() != attachment.content_id
        || verified.plaintext_bytes() != attachment.plaintext_bytes
    {
        return Err(DirectMessageAttachmentError::ContentMismatch);
    }
    Ok(())
}

fn content_key(attachment: &DirectMessageAttachment) -> ContentKey {
    ContentKey::from_secret_bytes(Zeroizing::new(*attachment.content_key.as_bytes()))
}

/// Where `source` answers (see [`sibling_address`] and [`peer_address`]).
fn source_address(
    app: &HubApp,
    local_account: AccountId,
    peer_account_id: AccountId,
    source: FetchSource,
    now_ms: u64,
) -> Result<IrohEndpointAddr, DirectMessageAttachmentFetchError> {
    match source {
        FetchSource::Sibling {
            device_id,
            device_generation,
        } => sibling_address(app, local_account, device_id, device_generation, now_ms),
        FetchSource::Peer {
            device_id,
            device_generation,
        } => peer_address(
            app,
            local_account,
            peer_account_id,
            device_id,
            device_generation,
            now_ms,
        ),
    }
}

/// Where this account's device `device_id` answers: its endpoint from the
/// account's current manifest, with its current signed route when this
/// device holds one, exactly as the DM history and device sync dial it.
fn sibling_address(
    app: &HubApp,
    local_account: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    now_ms: u64,
) -> Result<IrohEndpointAddr, DirectMessageAttachmentFetchError> {
    let current = app
        .current_manifest_authority(local_account)
        .map_err(|_| DirectMessageAttachmentFetchError::ProviderUnknown)?;
    let entry = current
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
        .ok_or(DirectMessageAttachmentFetchError::ProviderDeviceGone)?;
    let authority = current
        .governance()
        .authority_snapshot()
        .map_err(|_| DirectMessageAttachmentFetchError::ProviderUnknown)?;
    // Own-account signed route rows are checked against the exact current
    // authority; without one the endpoint id alone is dialed.
    let route = app
        .store()
        .device_routes()
        .selected_for_dial(
            &authority,
            DeviceRouteSelector {
                account_id: local_account,
                device_id,
                device_generation,
            },
            now_ms,
        )
        .ok()
        .map(|selected| selected.route().clone());
    Ok(endpoint_addr_from_device_route(
        entry.iroh_endpoint_id,
        route.as_ref(),
    )?)
}

/// Where the peer's device `device_id` answers: its endpoint from the peer's
/// current manifest, with the freshest signed route this device holds for it
/// when one has not expired.
fn peer_address(
    app: &HubApp,
    local_account: AccountId,
    peer_account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    now_ms: u64,
) -> Result<IrohEndpointAddr, DirectMessageAttachmentFetchError> {
    let peer = app
        .store()
        .hub_cards()
        .current(peer_account_id)?
        .ok_or(DirectMessageAttachmentFetchError::ProviderUnknown)?;
    let is_provider = |candidate_id, candidate_generation| {
        candidate_id == device_id && candidate_generation == device_generation
    };
    let (known, guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(local_account, peer_account_id)
        .map_err(|_| DirectMessageAttachmentFetchError::ProviderUnknown)?;
    if known.is_none_or(|known| known.frontier.refresh_required) {
        return Err(DirectMessageAttachmentFetchError::ProviderUnknown);
    }
    let current = guard
        .current_manifest()
        .ok_or(DirectMessageAttachmentFetchError::ProviderUnknown)?;
    // Test round #14: a packet from the peer's new device moves its governance ahead of the
    // stored card until the refresh lands. The device list is the governance one; the card
    // only lends that device's signed routes, and the file is checked by its hash anyway.
    if current.id_body.account_id != peer_account_id {
        return Err(DirectMessageAttachmentFetchError::ProviderUnknown);
    }
    let device = current
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| is_provider(entry.device_id, entry.device_generation))
        .ok_or(DirectMessageAttachmentFetchError::ProviderDeviceGone)?;
    let route = peer
        .device_routes()
        .iter()
        .chain(
            peer.cards()
                .iter()
                .filter_map(|card| card.unsigned.route.as_ref()),
        )
        .filter(|route| {
            is_provider(route.unsigned.device_id, route.unsigned.device_generation)
                && route.unsigned.expires_at_ms > now_ms
        })
        .max_by_key(|route| route.unsigned.route_generation);
    Ok(endpoint_addr_from_device_route(
        device.iroh_endpoint_id,
        route,
    )?)
}

fn require_fetch_local_device(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    endpoint: hub_core::ids::IrohEndpointId,
) -> Result<(), DirectMessageAttachmentFetchError> {
    let identity = app
        .store()
        .local_identity()
        .map_err(|_| DirectMessageAttachmentFetchError::ContentUnavailable)?
        .ok_or(DirectMessageAttachmentFetchError::ContentUnavailable)?;
    if identity.account_id() != account
        || identity.device_id() != device.device_id()
        || identity.device_generation() != device.generation()
        || identity.iroh_endpoint_id() != endpoint
    {
        return Err(DirectMessageAttachmentFetchError::ContentUnavailable);
    }
    let authority = app
        .current_manifest_authority(account)
        .map_err(|_| DirectMessageAttachmentFetchError::ContentUnavailable)?;
    if !authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == device.device_id()
                && entry.device_generation == device.generation()
                && entry.iroh_endpoint_id == endpoint
                && entry.signing_public_key == device.signing_key().public_key()
                && entry.encryption_public_key == device.encryption_key().public_key()
        })
    {
        return Err(DirectMessageAttachmentFetchError::ContentUnavailable);
    }
    Ok(())
}

/// The captured DM/fetch binding must still hold: this device, the archived
/// DM in the same direction naming the same file, the fetch policy, and the
/// device that served it -- still current in its account, and for a peer's
/// device, the peer still a contact.
fn revalidate_fetch_before_keep(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local: AccountId,
    peer: AccountId,
    intent: &AttachmentFetchIntent,
    captured: &CapturedFetch<'_>,
) -> Result<(), DirectMessageAttachmentFetchError> {
    require_fetch_local_device(app, device, local, captured.local_endpoint)?;
    let fresh = resolve_attachment(
        app,
        device,
        local,
        peer,
        captured.delivery_id,
        captured.content_id,
    )?;
    validate_fetch_attachment(app, local, peer, &fresh, intent)?;
    if fresh.direction != captured.direction || fresh.attachment != *captured.attachment {
        return Err(AttachmentFetchIntentError::ReferenceMismatch.into());
    }
    if let Some(served) = captured.served_by {
        if matches!(served.source, FetchSource::Peer { .. }) {
            require_contact(app, local, peer)?;
        }
        let current = source_address(app, local, peer, served.source, system_now_ms())?;
        if IrohEndpointId::from_bytes(*current.id.as_bytes()) != served.endpoint {
            return Err(DirectMessageAttachmentFetchError::ProviderDeviceGone);
        }
    }
    Ok(())
}

fn require_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account_id: AccountId,
) -> Result<(), DirectMessageAttachmentError> {
    match require_accepted_contact(app, local_account, peer_account_id) {
        Ok(()) => Ok(()),
        Err(ContentContactError::ContactNotAccepted) => {
            Err(DirectMessageAttachmentError::ContactUnavailable)
        }
        Err(error) => Err(error.into()),
    }
}

/// The pin one DM file holds on this device, by its DM's direction: a file
/// this account sent (`OutgoingTransfer`: the sending device's own copy, or
/// a sibling's download of it) or one it received (`ReceivedCopy`), kept
/// until released. The content server serves both to the DM's own accounts.
fn pin_reference(
    direction: LocalMessageDirection,
    content_id: ContentId,
    now_ms: u64,
) -> ContentPinReference {
    ContentPinReference {
        owner_id: pin_owner(direction, content_id),
        reason: match direction {
            LocalMessageDirection::Outgoing => ContentPinReason::OutgoingTransfer,
            LocalMessageDirection::Incoming => ContentPinReason::ReceivedCopy,
        },
        created_at_ms: now_ms,
        expires_at_ms: None,
        retain_until_ms: now_ms,
    }
}

pub(crate) fn pin_owner(
    direction: LocalMessageDirection,
    content_id: ContentId,
) -> ContentPinOwnerId {
    hub_store::dm_pin_owner(direction, content_id)
}

/// A [`Write`] into memory that takes at most `limit` bytes. The write that
/// would pass the limit takes nothing, fails, and sets `exceeded`, so a caller
/// can tell a full buffer from a genuine fault.
struct CappedBuffer {
    bytes: Vec<u8>,
    limit: u64,
    exceeded: bool,
}

impl Write for CappedBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let held = self.bytes.len() as u64;
        if held.saturating_add(buf.len() as u64) > self.limit {
            self.exceeded = true;
            return Err(io::Error::other("DM attachment preview limit reached"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl From<DirectMessageAttachmentError> for DirectMessageAttachmentFetchError {
    fn from(error: DirectMessageAttachmentError) -> Self {
        Self::Attachment(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AUTO_ATTACHMENT_FETCH_BYTES;

    #[test]
    fn pin_owners_differ_by_direction_and_content() {
        let first = ContentId::from_bytes([1; 32]);
        let second = ContentId::from_bytes([2; 32]);
        let owners = [
            pin_owner(LocalMessageDirection::Outgoing, first),
            pin_owner(LocalMessageDirection::Incoming, first),
            pin_owner(LocalMessageDirection::Outgoing, second),
        ];
        assert_ne!(owners[0], owners[1]);
        assert_ne!(owners[0], owners[2]);
        assert_eq!(owners[0], pin_owner(LocalMessageDirection::Outgoing, first));

        let outgoing = pin_reference(LocalMessageDirection::Outgoing, first, 7);
        assert_eq!(outgoing.reason, ContentPinReason::OutgoingTransfer);
        assert_eq!(outgoing.expires_at_ms, None);
        let incoming = pin_reference(LocalMessageDirection::Incoming, first, 7);
        assert_eq!(incoming.reason, ContentPinReason::ReceivedCopy);
    }

    /// A sender's automatic downloads stop at the per-peer budget of the rolling window; its
    /// explicit downloads do not consult this flag, and the budget frees up as the window moves.
    #[test]
    fn the_automatic_download_budget_is_per_sender_and_stops_at_its_bound() {
        assert!(!automatic_download_budget_exhausted(
            hub_store::MAX_AUTOMATIC_DM_DOWNLOAD_BYTES - 1
        ));
        assert!(automatic_download_budget_exhausted(
            hub_store::MAX_AUTOMATIC_DM_DOWNLOAD_BYTES
        ));
    }

    /// Files older than a day no longer count: the window starts a day before `now`, and a clock
    /// near the epoch never underflows.
    #[test]
    fn the_automatic_download_window_is_a_rolling_day() {
        let day = 24 * 60 * 60 * 1_000;
        assert_eq!(hub_store::AUTOMATIC_DM_DOWNLOAD_WINDOW_MS, day);
        assert_eq!(window_start_ms(10 * day), 9 * day);
        assert_eq!(window_start_ms(1_000), 0);
    }

    #[test]
    fn a_capped_buffer_refuses_the_write_that_passes_its_limit() {
        let mut buffer = CappedBuffer {
            bytes: Vec::new(),
            limit: 4,
            exceeded: false,
        };
        buffer.write_all(b"four").unwrap();
        assert!(buffer.write(b"x").is_err());
        assert!(buffer.exceeded);
        assert_eq!(buffer.bytes, b"four");
    }

    /// A file that changed size between the hash and encrypt passes is the
    /// same source change as one whose bytes changed, so the person gets the
    /// "select it again" copy instead of a generic crypto error.
    #[test]
    fn a_file_that_changed_size_is_reported_as_a_source_change() {
        for error in [
            ContentCryptoError::PlaintextHashMismatch,
            ContentCryptoError::PlaintextSizeMismatch,
        ] {
            assert!(matches!(
                streamed_content_error(error),
                DirectMessageAttachmentError::SourceChanged
            ));
        }
        assert!(matches!(
            streamed_content_error(ContentCryptoError::AuthenticationFailed),
            DirectMessageAttachmentError::ContentCrypto(_)
        ));
    }

    #[tokio::test]
    async fn reviewed_local_dm_files_keep_manual_access_without_an_accepted_contact() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let local = AccountId::from_bytes([231; 32]);
        let peer = AccountId::from_bytes([232; 32]);
        let content_id = ContentId::from_bytes([233; 32]);
        let hash = CiphertextBlobHash::from_bytes([234; 32]);
        let bytes = AUTO_ATTACHMENT_FETCH_BYTES + 1;
        let ciphertext_bytes =
            hub_core::content::ContentContainerHeader::new(content_id, [0; 16], bytes)
                .unwrap()
                .ciphertext_bytes()
                .unwrap();
        let now = system_now_ms();
        app.store()
            .content_pins()
            .add_reference(
                content_id,
                hash,
                ciphertext_bytes,
                pin_reference(LocalMessageDirection::Incoming, content_id, now),
                now,
            )
            .unwrap();
        // This fetch-authorization fixture supplies prior checked metadata, never fake bytes.
        let record = app.store().content_pins().get(content_id).unwrap().unwrap();
        assert!(
            app.store()
                .content_pins()
                .confirm_content_pin(content_id, record.revision, hash, ciphertext_bytes, now)
                .unwrap()
        );
        let resolved = ResolvedAttachment {
            direction: LocalMessageDirection::Incoming,
            attachment: DirectMessageAttachment {
                content_id,
                ciphertext_blob_hash: hash,
                ciphertext_bytes,
                plaintext_bytes: bytes,
                content_key: DirectMessageContentKey::from_bytes([235; 32]),
                file_name: ContentFileName::new("archived.bin".to_owned()).unwrap(),
                media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
                provider_device_id: hub_core::ids::DeviceId::from_bytes([236; 32]),
                provider_device_generation: 1,
                ext: Default::default(),
            },
        };
        let intent = AttachmentFetchIntent::manual(AttachmentFetchMetadata {
            file_name: "archived.bin".to_owned(),
            media_type: "application/octet-stream".to_owned(),
            plaintext_bytes: bytes,
        });
        assert!(validate_fetch_attachment(&app, local, peer, &resolved, &intent).is_ok());
        let automatic = AttachmentFetchIntent::automatic(intent.expected_metadata.clone());
        assert!(matches!(
            validate_fetch_attachment(&app, local, peer, &resolved, &automatic),
            Err(DirectMessageAttachmentFetchError::Intent(
                AttachmentFetchIntentError::AutomaticSizeLimit
            ))
        ));
        app.store()
            .content_pins()
            .remove_reference(
                content_id,
                &pin_reference(LocalMessageDirection::Incoming, content_id, now),
                now,
            )
            .unwrap();
        assert!(matches!(
            validate_fetch_attachment(&app, local, peer, &resolved, &intent),
            Err(DirectMessageAttachmentFetchError::Attachment(_))
        ));
    }

    /// R01: a friend declaring a small picture cannot make this device fetch
    /// a larger blob; the container the declared plaintext makes fixes the
    /// ciphertext length, for automatic and manual fetches alike.
    #[test]
    fn dm_fetch_refuses_a_ciphertext_length_its_declared_plaintext_cannot_produce() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let local = AccountId::from_bytes([241; 32]);
        let peer = AccountId::from_bytes([242; 32]);
        let content_id = ContentId::from_bytes([243; 32]);
        let plaintext_bytes = 1_000;
        let framed = hub_core::content::ContentContainerHeader::new(content_id, [0; 16], 1_000)
            .unwrap()
            .ciphertext_bytes()
            .unwrap();
        let attachment = |ciphertext_bytes| ResolvedAttachment {
            direction: LocalMessageDirection::Incoming,
            attachment: DirectMessageAttachment {
                content_id,
                ciphertext_blob_hash: CiphertextBlobHash::from_bytes([244; 32]),
                ciphertext_bytes,
                plaintext_bytes,
                content_key: DirectMessageContentKey::from_bytes([245; 32]),
                file_name: ContentFileName::new("tiny.png".to_owned()).unwrap(),
                media_type: ContentType::new("image/png".to_owned()).unwrap(),
                provider_device_id: hub_core::ids::DeviceId::from_bytes([246; 32]),
                provider_device_generation: 1,
                ext: Default::default(),
            },
        };
        let metadata = AttachmentFetchMetadata {
            file_name: "tiny.png".to_owned(),
            media_type: "image/png".to_owned(),
            plaintext_bytes,
        };
        let automatic = AttachmentFetchIntent::automatic(metadata.clone());
        let manual = AttachmentFetchIntent::manual(metadata);
        for ciphertext_bytes in [framed + 1, framed - 1, 4 * 1_024 * 1_024 * 1_024] {
            let hostile = attachment(ciphertext_bytes);
            hostile.attachment.validate_shape().unwrap();
            for intent in [&automatic, &manual] {
                assert!(matches!(
                    validate_fetch_attachment(&app, local, peer, &hostile, intent),
                    Err(DirectMessageAttachmentFetchError::Intent(
                        AttachmentFetchIntentError::ReferenceMismatch
                    ))
                ));
            }
        }
        // The consistent pair passes the length check and stops only at the
        // missing contact, as before.
        assert!(matches!(
            validate_fetch_attachment(&app, local, peer, &attachment(framed), &automatic),
            Err(DirectMessageAttachmentFetchError::Attachment(_))
        ));
    }

    /// Pass-3 D2-02: failed fetches that each ask [`MAX_FETCH_SOURCES`] devices resume where the
    /// last one stopped, so a holder past the first few is asked on a later try; the provider
    /// stays first, and a success restarts the rotation.
    #[test]
    fn failed_fetches_rotate_through_every_device_after_the_provider() {
        let source = |byte: u8| FetchSource::Peer {
            device_id: DeviceId::from_bytes([byte; DeviceId::BYTE_LEN]),
            device_generation: 1,
        };
        let content_id = ContentId::from_bytes([7; ContentId::BYTE_LEN]);
        let sources: Vec<FetchSource> = (1..=10).map(source).collect();
        let rotations = FetchRotations::default();
        let mut asked = std::collections::BTreeSet::new();
        for _ in 0..2 {
            let start = rotations.start(content_id, sources.len() - 1);
            let order = fetch_order(sources.clone(), 1, start);
            assert_eq!(order[0], source(1), "the provider goes first");
            let reached = &order[..MAX_FETCH_SOURCES];
            asked.extend(reached.iter().map(|source| source.device()));
            rotations.advance(content_id, start + reached.len() - 1);
        }
        assert_eq!(asked.len(), sources.len(), "every device was asked in turn");
        rotations.forget(content_id);
        assert_eq!(rotations.start(content_id, sources.len() - 1), 0);
        for byte in 0..=u8::MAX {
            for high in 0..5 {
                let mut bytes = [byte; ContentId::BYTE_LEN];
                bytes[0] = high;
                rotations.advance(ContentId::from_bytes(bytes), 1);
            }
        }
        assert_eq!(rotations.lock().len(), MAX_FETCH_ROTATIONS);
    }
}

#[cfg(test)]
#[path = "dm_attachments/fetch_authority_tests.rs"]
mod fetch_authority_tests;

#[cfg(test)]
#[path = "dm_attachments/sibling_fetch_tests.rs"]
mod sibling_fetch_tests;
