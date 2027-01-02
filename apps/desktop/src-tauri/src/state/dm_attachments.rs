//! Files in direct messages (test round 1, T29h) and a conversation's shared
//! content (T23): picking files for a DM with the shared picker, sending
//! them, fetching one a friend sent, reading one into memory for the viewer
//! or saving it to a folder, and listing a DM conversation's or a Space
//! channel's media, files and links. See `hub_app`'s `dm_attachments` and
//! `shared_content` module docs for the protocol; this file adds the
//! desktop's guards, DTOs and error codes, mirroring `scoped_attachments.rs`.
//!
//! # States
//!
//! A DM file is `available` once this device holds its ciphertext (the
//! sender's own copy, or a download), `downloading` while a fetch of it runs
//! in this session, `waiting` while it waits for a holder and is fetched
//! again without anyone asking (`hub_app`'s `dm_attachment_retries`; `wait`
//! then says how far it got and whether a retry runs), `failed` when this
//! session's last fetch of it failed for good --
//! `failure` then carries that fetch's error code -- and `not_downloaded`
//! otherwise. The last three are this session's memory only: after a restart a
//! file not held reads `not_downloaded`, and a fetch resumes whatever part of
//! it had arrived.
//!
//! # Error codes
//!
//! Refusals particular to DM files are `dm_attachment_*`; descriptor drift
//! and the automatic budget use the shared `attachment_*` fetch codes.
//! ([`DmAttachmentErrorKind`]); a preview of a file not downloaded yet is
//! `dm_attachment_not_downloaded` and one over the 100 MiB cap
//! `dm_attachment_preview_too_large`, the suffixes the viewer matches for the
//! Space twins. The picker keeps its own `space_attachment_selection_*`
//! codes, which the composer reads alike for both kinds of selection.

use hub_core::sync::LockExt;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use super::dm_fetch_cancellation::{DmFetchCancellationRegistry, DmFetchLease, DmFetchScope};
use hub_app::{
    ConversationAttachment, DirectMessageAttachmentError, DirectMessageAttachmentFetchError,
    DirectMessageOutgoingAttachment, DirectMessageSharedContentPage, DirectMessageSharedItem,
    MessageHistoryError, ScopedAttachmentState, ScopedSharedContentPage, ScopedSharedItem,
    SharedContentError, SharedContentKind, direct_message_attachment,
    direct_message_sticker_attachment, direct_message_sticker_bytes,
    direct_message_sticker_local_bytes, export_direct_message_attachment_with_protection,
    preview_direct_message_attachment, release_direct_message_attachments,
    scoped_channel_shared_content, stage_direct_message_attachments, stage_direct_message_sticker,
};
use hub_core::{
    direct_message::DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES,
    ids::{AccountId, ContentId, DeliveryId},
};
use hub_crypto::LocalMessageDirection;
use serde::{Deserialize, Serialize};

use crate::network::DesktopDmAttachmentFetchNetworkError;

use super::attachment_selections::{
    AttachmentSelectionError, AttachmentSelectionLease, DiscardSpaceAttachmentSelectionResponse,
    PickSpaceAttachmentsResponse, SelectionTarget, map_attachment_selection_error,
};
use super::composer_attachments::TemporaryPath;
use super::packet::PacketDeliveryResponse;
use super::scoped_attachments::{
    SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES, sanitize_export_file_name, scoped_attachment_media_type,
    unused_export_destination,
};
use super::scoped_spaces::{
    decode_hex_32, encode_scoped_message_cursor, map_scoped_projection_error,
    parse_scoped_channel_id, parse_scoped_message_cursor, parse_scoped_room_id,
    scoped_invalid_input, scoped_stale_binding,
};
use super::{
    DesktopState, DesktopStateError, StartupAccount, encode_id, now_ms, parse_account_id,
    parse_delivery_id,
};

/// How many failed fetches this session remembers; past it the failures
/// remembered so far are forgotten and read `not_downloaded` again.
const MAX_REMEMBERED_FAILURES: usize = 256;

/// Why a DM file command was refused, beside the shared errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DmAttachmentErrorKind {
    /// A malformed id, kind or page size, an empty selection, or a caption
    /// with no file.
    InvalidInput,
    /// The DM or its file is not archived here in this conversation: a stale
    /// view, or a cleared or expired conversation.
    NotFound,
    /// This device holds no copy of the file yet.
    NotDownloaded,
    /// The file is larger than a preview reads.
    PreviewTooLarge,
    PreviewUnsupported,
    FetchIntentChanged,
    AutomaticDownloadLimit,
    /// This sender's automatic downloads reached their budget; a manual Download still works.
    AutomaticDownloadPaused,
    /// The caption is longer than a DM with files may carry.
    TextTooLong,
    /// The friend is no accepted contact any more: unfriended or blocked.
    ContactUnavailable,
    /// The sender's device holding the file is offline or unreachable.
    SenderUnreachable,
    /// The sender's device holding the file is no longer one of its account's
    /// devices.
    SenderDeviceGone,
    /// The sender's device was reached but the transfer failed.
    TransferFailed,
    /// The sender's device runs a build without the file protocol (D7): the
    /// sender needs to update.
    PeerNeedsUpdate,
    /// The account network is not running.
    NetworkUnavailable,
    /// Content storage is unavailable, full or failing.
    StorageUnavailable,
    /// The file does not match what its DM claims.
    Corrupt,
    /// The file changed between the upload's plaintext hash pass and its
    /// encrypt pass, so the upload was refused before it was sent.
    SourceChanged,
    Cancelled,
    Internal,
}

impl DmAttachmentErrorKind {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::InvalidInput => "dm_attachment_invalid_input",
            Self::NotFound => "dm_attachment_not_found",
            Self::NotDownloaded => "dm_attachment_not_downloaded",
            Self::PreviewTooLarge => "dm_attachment_preview_too_large",
            Self::PreviewUnsupported => "dm_attachment_preview_unsupported",
            Self::FetchIntentChanged => "attachment_fetch_intent_changed",
            Self::AutomaticDownloadLimit => "attachment_automatic_download_limit",
            Self::AutomaticDownloadPaused => "attachment_automatic_download_paused",
            Self::TextTooLong => "dm_attachment_text_too_long",
            Self::ContactUnavailable => "dm_attachment_contact_unavailable",
            Self::SenderUnreachable => "dm_attachment_sender_unreachable",
            Self::SenderDeviceGone => "dm_attachment_sender_device_gone",
            Self::TransferFailed => "dm_attachment_transfer_failed",
            Self::PeerNeedsUpdate => "peer_needs_update",
            Self::NetworkUnavailable => "dm_attachment_network_unavailable",
            Self::StorageUnavailable => "dm_attachment_storage_unavailable",
            Self::Corrupt => "dm_attachment_corrupt",
            Self::SourceChanged => "attachment_source_changed",
            Self::Cancelled => "attachment_fetch_cancelled",
            Self::Internal => "dm_attachment_internal",
        }
    }
}

const fn dm_error(kind: DmAttachmentErrorKind) -> DesktopStateError {
    DesktopStateError::DmAttachment(kind)
}

/// What this session knows of one file's fetch (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DmAttachmentTransfer {
    Downloading,
    Failed(DmAttachmentErrorKind),
}

/// This session's running and failed DM file fetches, held by
/// [`DesktopState`].
#[derive(Default)]
pub(super) struct DmAttachmentTransfers {
    states: BTreeMap<ContentId, DmAttachmentTransfer>,
    running: BTreeMap<ContentId, u64>,
    next_operation: u64,
    cancellations: DmFetchCancellationRegistry,
    cancel_handles: BTreeMap<ContentId, (u64, DmFetchScope, [u8; 16])>,
}

impl DmAttachmentTransfers {
    fn begin_cancellable(
        &mut self,
        content_id: ContentId,
        scope: DmFetchScope,
    ) -> Result<(u64, DmFetchLease), DesktopStateError> {
        if self.next_operation == u64::MAX {
            return Err(dm_error(DmAttachmentErrorKind::Internal));
        }
        let lease = self
            .cancellations
            .register(scope, &mut hub_crypto::OsEntropy)
            .map_err(|_| dm_error(DmAttachmentErrorKind::Internal))?;
        let operation = self.begin(content_id);
        self.cancel_handles
            .insert(content_id, (operation, scope, lease.id()));
        Ok((operation, lease))
    }
    fn cancel_id(&self, content_id: ContentId) -> Option<String> {
        self.cancel_handles
            .get(&content_id)
            .filter(|(operation, _, _)| self.running.get(&content_id) == Some(operation))
            .map(|(_, _, id)| encode_id(id))
    }
    pub(super) fn cancel_all_fetches(&self) {
        self.cancellations.cancel_all();
    }
    fn begin(&mut self, content_id: ContentId) -> u64 {
        self.next_operation = self
            .next_operation
            .checked_add(1)
            .expect("DM fetch generation preflighted");
        let operation = self.next_operation;
        self.running.insert(content_id, operation);
        self.states
            .insert(content_id, DmAttachmentTransfer::Downloading);
        operation
    }

    /// Only the current operation may settle this file. Automatic attempts
    /// leave no persistent failure badge; an explicit manual fetch can retry.
    fn finish(
        &mut self,
        content_id: ContentId,
        operation: u64,
        purpose: hub_app::AttachmentFetchPurpose,
        failure: Option<DmAttachmentErrorKind>,
    ) {
        if self.running.get(&content_id) != Some(&operation) {
            return;
        }
        self.running.remove(&content_id);
        self.cancel_handles.remove(&content_id);
        let failure = if purpose == hub_app::AttachmentFetchPurpose::Automatic
            || matches!(failure, Some(DmAttachmentErrorKind::Cancelled))
        {
            None
        } else {
            failure
        };
        let Some(failure) = failure else {
            self.states.remove(&content_id);
            return;
        };
        self.states
            .insert(content_id, DmAttachmentTransfer::Failed(failure));
        let failed = self
            .states
            .values()
            .filter(|state| matches!(state, DmAttachmentTransfer::Failed(_)))
            .count();
        if failed > MAX_REMEMBERED_FAILURES {
            self.states
                .retain(|_, state| *state == DmAttachmentTransfer::Downloading);
            self.states
                .insert(content_id, DmAttachmentTransfer::Failed(failure));
        }
    }

    fn get(&self, content_id: ContentId) -> Option<DmAttachmentTransfer> {
        self.states.get(&content_id).copied()
    }
}

// -- DTOs --

/// Names a selection the DM picker commands built (`selectionToken`) at the
/// generation the frontend last saw (`generation`), as
/// `ScopedAttachmentSelectionRef` does for a Space channel.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DmAttachmentSelectionRef {
    selection_token: String,
    generation: u32,
    /// The sender agreed to send files whose metadata cannot be removed.
    #[serde(default)]
    allow_unstripped: bool,
}

/// One file a DM carries, as its conversation message and the shared
/// content panel show it (see the module doc for `state` and `failure`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DmAttachmentSnapshot {
    content_id: String,
    file_name: String,
    media_type: String,
    plaintext_bytes: u64,
    state: DmAttachmentStateSnapshot,
    failure: Option<&'static str>,
    fetch_cancel_id: Option<String>,
    /// Set exactly while `state` is `waiting`.
    wait: Option<DmAttachmentWaitSnapshot>,
}

/// How a waiting file stands: the ciphertext bytes already here, and whether a retry runs now.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DmAttachmentWaitSnapshot {
    received_bytes: u64,
    retrying: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum DmAttachmentStateSnapshot {
    Available,
    Downloading,
    Waiting,
    NotDownloaded,
    Failed,
}

impl DmAttachmentSnapshot {
    pub(super) fn new(
        attachment: ConversationAttachment,
        transfers: &DmAttachmentTransfers,
    ) -> Self {
        let transfer = transfers.get(attachment.content_id);
        let mut wait = None;
        let (state, failure) = if attachment.available {
            (DmAttachmentStateSnapshot::Available, None)
        } else if transfer == Some(DmAttachmentTransfer::Downloading) {
            // A person's own try of a waiting file.
            (DmAttachmentStateSnapshot::Downloading, None)
        } else if let Some(waits) = attachment.wait {
            wait = Some(DmAttachmentWaitSnapshot {
                received_bytes: waits.received_bytes,
                retrying: waits.retrying,
            });
            (DmAttachmentStateSnapshot::Waiting, None)
        } else if let Some(DmAttachmentTransfer::Failed(kind)) = transfer {
            (DmAttachmentStateSnapshot::Failed, Some(kind.code()))
        } else {
            (DmAttachmentStateSnapshot::NotDownloaded, None)
        };
        Self {
            content_id: encode_id(attachment.content_id.as_bytes()),
            file_name: attachment.file_name,
            media_type: attachment.media_type,
            plaintext_bytes: attachment.plaintext_bytes,
            state,
            failure,
            fetch_cancel_id: transfers.cancel_id(attachment.content_id),
            wait,
        }
    }
}

/// `fetched` is true both when this call downloaded the file and when this
/// device already held it; otherwise the file is `waiting` for a holder.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmFetchAttachmentResponse {
    fetched: bool,
    waiting: bool,
}

impl DmFetchAttachmentResponse {
    const FETCHED: Self = Self {
        fetched: true,
        waiting: false,
    };
    const WAITING: Self = Self {
        fetched: false,
        waiting: true,
    };

    /// Test-only (the bot swarm's file checks, `swarm_hooks`): whether the file
    /// waits for a holder rather than being here.
    #[cfg(feature = "swarm-hooks")]
    #[must_use]
    pub const fn waits_for_holder(&self) -> bool {
        self.waiting
    }
}

/// Test 0.0.1 #10: one running attachment download, by the id its card knows (a DM file's
/// content id, a Space file's origin operation id), and the ciphertext bytes held so far.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDownloadProgress {
    pub kind: &'static str,
    pub id: String,
    pub received_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmExportAttachmentResponse {
    pub(super) destination: String,
    pub(super) file_bytes: u64,
}

/// One page of a DM conversation's shared content, newest first;
/// `next_before_seq` is the next request's `before_seq`, `null` once the
/// oldest DM was read. A page may be empty while it is set.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DmSharedContentResponse {
    entries: Vec<DmSharedEntrySnapshot>,
    next_before_seq: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DmSharedEntrySnapshot {
    delivery_id: String,
    direction: SharedDirectionSnapshot,
    created_at_ms: u64,
    item: DmSharedItemSnapshot,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum SharedDirectionSnapshot {
    Incoming,
    Outgoing,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum DmSharedItemSnapshot {
    Attachment { attachment: DmAttachmentSnapshot },
    Link { url: String },
}

/// One page of a Space channel's shared content, newest first;
/// `next_cursor` is the next request's `before`, as a message page's is.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSharedContentResponse {
    entries: Vec<ScopedSharedEntrySnapshot>,
    next_cursor: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedSharedEntrySnapshot {
    create_operation_id: String,
    author_account_id: String,
    author_display_name: Option<String>,
    origin_account_id: Option<String>,
    created_at_ms: u64,
    item: ScopedSharedItemSnapshot,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum ScopedSharedItemSnapshot {
    Attachment {
        attachment: ScopedSharedAttachmentSnapshot,
    },
    Link {
        url: String,
    },
}

/// The same shape as a channel message's attachment.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScopedSharedAttachmentSnapshot {
    origin_operation_id: String,
    file_name: String,
    media_type: String,
    ciphertext_bytes: u64,
    plaintext_bytes: u64,
    state: ScopedSharedAttachmentStateSnapshot,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScopedSharedAttachmentStateSnapshot {
    Available,
    NotDownloaded,
    Waiting,
    Pending,
    Invalid,
}

// -- Error mapping --

/// A picker refusal: `Invalid` and `Expired` keep the picker's own codes,
/// which make the composer drop the token and ask for the files again.
fn map_dm_selection_error(error: AttachmentSelectionError) -> DesktopStateError {
    match error {
        AttachmentSelectionError::Invalid | AttachmentSelectionError::Expired => {
            map_attachment_selection_error(error)
        }
        AttachmentSelectionError::InUse | AttachmentSelectionError::Capacity => {
            dm_error(DmAttachmentErrorKind::InvalidInput)
        }
        AttachmentSelectionError::SourceUnavailable => {
            dm_error(DmAttachmentErrorKind::StorageUnavailable)
        }
        AttachmentSelectionError::EntropyUnavailable => dm_error(DmAttachmentErrorKind::Internal),
    }
}

fn dm_attachment_error_kind(error: &DirectMessageAttachmentError) -> DmAttachmentErrorKind {
    use DirectMessageAttachmentError as E;
    match error {
        E::InvalidSelection => DmAttachmentErrorKind::InvalidInput,
        E::ContactUnavailable => DmAttachmentErrorKind::ContactUnavailable,
        E::MessageNotFound | E::AttachmentNotFound => DmAttachmentErrorKind::NotFound,
        E::NotDownloaded => DmAttachmentErrorKind::NotDownloaded,
        E::PreviewTooLarge { .. } => DmAttachmentErrorKind::PreviewTooLarge,
        E::ContentMismatch | E::CiphertextSizeMismatch | E::ContentCrypto(_) => {
            DmAttachmentErrorKind::Corrupt
        }
        E::SourceChanged => DmAttachmentErrorKind::SourceChanged,
        E::ExportDestinationInvalid => DmAttachmentErrorKind::InvalidInput,
        E::ContentStaging(_) | E::BlobStore(_) | E::ContentPin(_) | E::Io(_) => {
            DmAttachmentErrorKind::StorageUnavailable
        }
        E::History(_) | E::LocalAuthority(_) | E::Join(_) => DmAttachmentErrorKind::Internal,
    }
}

fn dm_fetch_error_kind(error: &DesktopDmAttachmentFetchNetworkError) -> DmAttachmentErrorKind {
    use DirectMessageAttachmentFetchError as F;
    match error {
        DesktopDmAttachmentFetchNetworkError::Unconfigured
        | DesktopDmAttachmentFetchNetworkError::Supervisor(_) => {
            DmAttachmentErrorKind::NetworkUnavailable
        }
        DesktopDmAttachmentFetchNetworkError::Fetch(error) => match error {
            F::ContentUnavailable | F::BlobStore(_) | F::ContentPin(_) => {
                DmAttachmentErrorKind::StorageUnavailable
            }
            F::Attachment(inner) => dm_attachment_error_kind(inner),
            F::AlreadyAvailable => DmAttachmentErrorKind::Internal,
            F::OwnCopyMissing => DmAttachmentErrorKind::StorageUnavailable,
            F::ProviderUnknown | F::ProviderUnreachable | F::Endpoint(_) => {
                DmAttachmentErrorKind::SenderUnreachable
            }
            F::ProviderDeviceGone => DmAttachmentErrorKind::SenderDeviceGone,
            F::ProviderNeedsUpdate => DmAttachmentErrorKind::PeerNeedsUpdate,
            // A step that outlived its deadline ended the fetch: retry it.
            F::Transfer(_) | F::Stalled(_) => DmAttachmentErrorKind::TransferFailed,
            F::HubCard(_) => DmAttachmentErrorKind::Internal,
            F::Intent(hub_app::AttachmentFetchIntentError::AutomaticSizeLimit) => {
                DmAttachmentErrorKind::AutomaticDownloadLimit
            }
            F::AutomaticDownloadBudget => DmAttachmentErrorKind::AutomaticDownloadPaused,
            F::Intent(_) => DmAttachmentErrorKind::FetchIntentChanged,
        },
    }
}

fn map_dm_history_error(error: MessageHistoryError) -> DesktopStateError {
    match error {
        MessageHistoryError::InvalidSticker => {
            DesktopStateError::Scoped(super::scoped_spaces::ScopedErrorKind::StickerInvalid)
        }
        MessageHistoryError::ReplyTargetOutsideConversation => {
            DesktopStateError::DirectMessageReplyOutsideConversation
        }
        MessageHistoryError::Limit(_) => dm_error(DmAttachmentErrorKind::TextTooLong),
        MessageHistoryError::InvalidPage | MessageHistoryError::InvalidCursor => {
            dm_error(DmAttachmentErrorKind::InvalidInput)
        }
        _ => DesktopStateError::MessageHistory,
    }
}

pub(super) fn parse_content_id(value: &str) -> Result<ContentId, DesktopStateError> {
    decode_hex_32(value)
        .map(ContentId::from_bytes)
        .ok_or(dm_error(DmAttachmentErrorKind::InvalidInput))
}

fn parse_shared_content_kind(value: &str) -> Result<SharedContentKind, DesktopStateError> {
    match value {
        "media" => Ok(SharedContentKind::Media),
        "files" => Ok(SharedContentKind::Files),
        "links" => Ok(SharedContentKind::Links),
        _ => Err(dm_error(DmAttachmentErrorKind::InvalidInput)),
    }
}

impl DesktopState {
    /// Registers `paths` as a selection for the conversation with
    /// `peer_account_id` (the DM twin of `register_space_attachment_selection`).
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn register_dm_attachment_selection(
        &self,
        peer_account_id: String,
        paths: Vec<PathBuf>,
    ) -> Result<PickSpaceAttachmentsResponse, DesktopStateError> {
        let target = SelectionTarget::DirectMessage {
            peer_account_id: parse_account_id(&peer_account_id)?,
        };
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        let selection = self
            .attachment_selections
            .lock_unpoisoned()
            .register(account_id, self.session_id, target, paths, now_ms())
            .map_err(map_attachment_selection_error)?;
        Ok(selection.into())
    }

    /// The DM twin of `remove_space_attachment_selection_file`.
    pub fn remove_dm_attachment_selection_file(
        &self,
        peer_account_id: String,
        selection_token: String,
        attachment_index: u32,
        expected_selection_generation: u32,
    ) -> Result<Option<PickSpaceAttachmentsResponse>, DesktopStateError> {
        let target = SelectionTarget::DirectMessage {
            peer_account_id: parse_account_id(&peer_account_id)?,
        };
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        let selection = self
            .attachment_selections
            .lock_unpoisoned()
            .remove_file(
                &selection_token,
                account_id,
                self.session_id,
                target,
                attachment_index,
                expected_selection_generation,
                now_ms(),
            )
            .map_err(map_attachment_selection_error)?
            .map(Into::into);
        Ok(selection)
    }

    /// Note 33, S3: send one `.xdc` as a mini app instance in a DM. The bundle
    /// is staged like any DM file; the DM body's extension names the instance,
    /// its salt and the bundle's manifest. The instance row is written in the
    /// same commit that archives the DM.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub async fn dm_send_app(
        &self,
        peer_account_id: String,
        file_name: String,
        bundle: Vec<u8>,
        manifest_name: String,
        icon_hash: Option<[u8; 32]>,
        bundle_hash: [u8; 32],
    ) -> Result<(String, PacketDeliveryResponse), DesktopStateError> {
        use hub_core::{
            content::ContentFileName,
            webxdc::{WEBXDC_SALT_BYTES, WebxdcAppMeta},
        };
        use hub_crypto::{EntropySource, OsEntropy};

        let peer_account = parse_account_id(&peer_account_id)?;
        if bundle.is_empty() || bundle.len() > 10 * 1024 * 1024 {
            return Err(dm_error(DmAttachmentErrorKind::InvalidInput));
        }
        let file_name = ContentFileName::new(file_name)
            .map_err(|_| dm_error(DmAttachmentErrorKind::InvalidInput))?;
        if !file_name.as_str().to_ascii_lowercase().ends_with(".xdc") {
            return Err(dm_error(DmAttachmentErrorKind::InvalidInput));
        }
        let mut salt = [0_u8; WEBXDC_SALT_BYTES];
        OsEntropy
            .fill(&mut salt)
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        if salt == [0; WEBXDC_SALT_BYTES] {
            return Err(dm_error(DmAttachmentErrorKind::StorageUnavailable));
        }
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or(dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let staging_directory = self
            .scoped_content_staging_directory()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let staging_path = staging_directory.join(format!(
            "webxdc-{}.xdc",
            data_encoding::HEXLOWER.encode(&salt[..16])
        ));
        // Deleted once it is staged, and on every way out before that.
        let temporary = TemporaryPath::write(staging_path.clone(), &bundle)
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let now = now_ms();
        let (device, _binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let local_account = device.identity().account_id();
        // HUNT-apps-6: the id is bound to this conversation; every reader checks it.
        let instance = hub_core::webxdc::dm_instance_id(local_account, peer_account, &salt);
        let staged = stage_direct_message_attachments(
            &self.app,
            &blobs,
            device.signing_device(),
            local_account,
            peer_account,
            vec![DirectMessageOutgoingAttachment {
                source_path: staging_path,
                file_name,
                media_type: hub_core::wire::ContentType::new("application/x-webxdc".to_owned())
                    .map_err(|_| dm_error(DmAttachmentErrorKind::InvalidInput))?,
            }],
            now,
            None,
        )
        .await;
        device.lock();
        drop(temporary);
        let staged = staged.map_err(|error| dm_error(dm_attachment_error_kind(&error)))?;
        let app = WebxdcAppMeta {
            instance,
            salt,
            content_id: staged[0].content_id,
            manifest_name: hub_core::bounded::BoundedString::new(manifest_name)
                .map_err(|_| dm_error(DmAttachmentErrorKind::InvalidInput))?,
            icon_hash,
            bundle_hash,
        };
        let draft = {
            let _operation = self.operations.write().await;
            match self.ready_account() {
                Ok(StartupAccount::Ready(identity)) if identity.account_id() == local_account => {
                    self.app
                        .message_history()
                        .direct_message_with_app(
                            local_account,
                            peer_account,
                            "",
                            None,
                            staged.clone(),
                            app,
                        )
                        .map_err(map_dm_history_error)
                }
                Ok(_) => Err(DesktopStateError::StateUnavailable),
                Err(error) => Err(error),
            }
        };
        let sent = match draft {
            Ok(draft) => {
                self.send_packet_for_request(peer_account, draft, None)
                    .await
            }
            Err(error) => Err(error),
        };
        if sent.is_err() {
            release_direct_message_attachments(&self.app, &staged, now_ms());
        }
        sent.map(|response| (hub_app::webxdc::encode_instance_hex(&instance), response))
    }

    /// The DM twin of `discard_space_attachment_selection`.
    pub fn discard_dm_attachment_selection(
        &self,
        peer_account_id: String,
        selection_token: String,
    ) -> Result<DiscardSpaceAttachmentSelectionResponse, DesktopStateError> {
        let target = SelectionTarget::DirectMessage {
            peer_account_id: parse_account_id(&peer_account_id)?,
        };
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        self.attachment_selections
            .lock_unpoisoned()
            .discard(
                &selection_token,
                account_id,
                self.session_id,
                target,
                now_ms(),
            )
            .map_err(map_attachment_selection_error)?;
        Ok(DiscardSpaceAttachmentSelectionResponse::discarded())
    }

    /// Sends a DM to `peer_account_id` carrying the files a DM picker
    /// selection holds, with `text` as its caption, answering the DM
    /// delivered as `reply_to` when given (refused as `send_direct_message`
    /// refuses one). The files are encrypted and pinned first, then the DM
    /// goes out as `send_packet` sends any: directly, or through the peer's
    /// mailbox while it is offline. The selection is kept for a retry on any
    /// failure and consumed only by a send; a staged file whose DM was never
    /// queued is released again. A caption longer than a DM with files may
    /// carry is `dm_attachment_text_too_long`, before any file is touched.
    #[cfg(any(all(test, windows), feature = "swarm-hooks"))]
    pub async fn dm_send_attachments(
        &self,
        peer_account_id: String,
        text: Option<String>,
        reply_to: Option<String>,
        attachment_selection: DmAttachmentSelectionRef,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        self.dm_send_attachments_labelled(
            peer_account_id,
            text,
            reply_to,
            attachment_selection,
            false,
            Vec::new(),
        )
        .await
    }

    /// Sends DM attachments, labelled forwarded from another chat when `forwarded`
    /// (the DM's even field 32, display only). `video_posters` are the posters the webview drew
    /// for the selection's videos (`hub_core::video_poster`): each good one goes out as one more
    /// file of the DM, named by index in its extension region; any other is left out.
    pub async fn dm_send_attachments_labelled(
        &self,
        peer_account_id: String,
        text: Option<String>,
        reply_to: Option<String>,
        attachment_selection: DmAttachmentSelectionRef,
        forwarded: bool,
        video_posters: Vec<super::VideoPosterInput>,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let reply_to = reply_to.as_deref().map(parse_delivery_id).transpose()?;
        let text = text.unwrap_or_default();
        let now = now_ms();
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        let lease = self
            .attachment_selections
            .lock_unpoisoned()
            .acquire(
                &attachment_selection.selection_token,
                account_id,
                self.session_id,
                SelectionTarget::DirectMessage {
                    peer_account_id: peer_account,
                },
                attachment_selection.generation,
                now,
            )
            .map_err(map_dm_selection_error)?;
        let result = self
            .author_dm_attachments(
                peer_account,
                &text,
                reply_to,
                &lease,
                attachment_selection.allow_unstripped,
                forwarded,
                &video_posters,
                now,
            )
            .await;
        // A queued DM consumes the selection and is never reported as failed
        // afterwards, not even for a poisoned registry lock (BE-03).
        self.attachment_selections.lock_unpoisoned().finish(
            &lease.token,
            result.is_err(),
            now_ms(),
        );
        result
    }

    /// The staging and sending half of [`Self::dm_send_attachments_labelled`]. Stages
    /// with no lock held -- a large file makes it slow -- and frames the DM
    /// under `operations`, then queues the typed draft through `send_packet_for_request`,
    /// which takes what it needs itself.
    #[allow(clippy::too_many_arguments)]
    async fn author_dm_attachments(
        &self,
        peer_account: AccountId,
        text: &str,
        reply_to: Option<DeliveryId>,
        lease: &AttachmentSelectionLease,
        allow_unstripped: bool,
        forwarded: bool,
        video_posters: &[super::VideoPosterInput],
        now: u64,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        if text.len() > DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES
            || hub_core::bounded::check_characters(text, hub_core::limits::MESSAGE_TEXT_CHARS)
                .is_err()
        {
            return Err(dm_error(DmAttachmentErrorKind::TextTooLong));
        }
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or(dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let staging_directory = self
            .scoped_content_staging_directory()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        // Held until the files are staged: photos go from their clean copies.
        let sources = super::outgoing_photos::outgoing_sources(
            &lease.files,
            &staging_directory,
            allow_unstripped,
        )
        .await?;
        let mut outgoing: Vec<DirectMessageOutgoingAttachment> = lease
            .files
            .iter()
            .zip(&sources.paths)
            .map(|(file, source_path)| DirectMessageOutgoingAttachment {
                source_path: source_path.clone(),
                file_name: file.file_name.clone(),
                media_type: scoped_attachment_media_type(file.file_name.as_str()),
            })
            .collect();
        // The posters follow the files as files of their own; deleted when the send ends.
        let posters = super::video_posters::VideoPosterFiles::prepare(
            video_posters,
            &lease.files,
            &staging_directory,
        );
        let (poster_name, poster_type) = super::video_posters::VideoPosterFiles::travelling_names();
        outgoing.extend(
            posters
                .paths
                .iter()
                .map(|path| DirectMessageOutgoingAttachment {
                    source_path: path.clone(),
                    file_name: poster_name.clone(),
                    media_type: poster_type.clone(),
                }),
        );
        let upload_bytes: u64 = lease.files.iter().map(|file| file.size_bytes).sum();
        let upload = (!lease.files.is_empty()).then(|| self.sync_uploads.begin(upload_bytes));
        let (device, _binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let local_account = device.identity().account_id();
        let staged = stage_direct_message_attachments(
            &self.app,
            &blobs,
            device.signing_device(),
            local_account,
            peer_account,
            outgoing,
            now,
            upload
                .as_ref()
                .map(super::sync_uploads::SyncUploadGuard::reporter),
        )
        .await;
        device.lock();
        let staged = staged.map_err(|error| dm_error(dm_attachment_error_kind(&error)))?;
        let draft = {
            let _operation = self.operations.write().await;
            match self.ready_account() {
                Ok(StartupAccount::Ready(identity)) if identity.account_id() == local_account => {
                    self.app
                        .message_history()
                        .direct_message_with_attachments(
                            local_account,
                            peer_account,
                            text,
                            reply_to,
                            staged.clone(),
                        )
                        // Posters that do not fit are left out; the DM goes without them.
                        .map(
                            |draft| match draft.clone().with_video_posters(&posters.pairs) {
                                Ok(posted) => posted,
                                Err(_) => draft,
                            },
                        )
                        .and_then(|draft| {
                            if forwarded {
                                draft.into_forwarded()
                            } else {
                                Ok(draft)
                            }
                        })
                        .map_err(map_dm_history_error)
                }
                Ok(_) => Err(DesktopStateError::StateUnavailable),
                Err(error) => Err(error),
            }
        };
        let sent = match draft {
            Ok(draft) => {
                self.send_packet_for_request(peer_account, draft, None)
                    .await
            }
            Err(error) => Err(error),
        };
        if sent.is_err() {
            release_direct_message_attachments(&self.app, &staged, now_ms());
        }
        sent
    }

    /// Sends one personal sticker to `peer_account_id` as a DM (review M4),
    /// answering the DM delivered as `reply_to` when given: its canonical
    /// bytes from this account's sticker store, an earlier copy this account
    /// sent in the conversation reused or a new one encrypted from memory,
    /// and the marker in the DM's extension. A failed send releases only a
    /// copy it staged itself.
    #[cfg(any(all(test, windows), feature = "swarm-hooks"))]
    pub async fn dm_send_sticker(
        &self,
        peer_account_id: String,
        sticker_id: String,
        title: String,
        reply_to: Option<String>,
        pack_id: Option<String>,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        self.dm_send_sticker_labelled(peer_account_id, sticker_id, title, reply_to, pack_id, false)
            .await
    }

    /// Sends a DM sticker, labelled forwarded from another chat when `forwarded` (the
    /// DM's even field 32, display only).
    pub async fn dm_send_sticker_labelled(
        &self,
        peer_account_id: String,
        sticker_id: String,
        title: String,
        reply_to: Option<String>,
        pack_id: Option<String>,
        forwarded: bool,
    ) -> Result<PacketDeliveryResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let reply_to = reply_to.as_deref().map(parse_delivery_id).transpose()?;
        let bytes = self.expressions_sticker_bytes(&sticker_id)?;
        let pack = self.published_pack_ref(pack_id.as_deref(), blake3::hash(&bytes).as_bytes());
        let marker = super::scoped_expressions::personal_marker(&bytes, &title, pack)?;
        let now = now_ms();
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or(dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let (device, _binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let local_account = device.identity().account_id();
        let staged = stage_direct_message_sticker(
            &self.app,
            &blobs,
            device.signing_device(),
            local_account,
            peer_account,
            bytes,
            now,
        )
        .await;
        device.lock();
        let staged = staged.map_err(|error| dm_error(dm_attachment_error_kind(&error)))?;
        let draft = {
            let _operation = self.operations.write().await;
            match self.ready_account() {
                Ok(StartupAccount::Ready(identity)) if identity.account_id() == local_account => {
                    self.app
                        .message_history()
                        .direct_message_sticker(
                            local_account,
                            peer_account,
                            staged.attachment.clone(),
                            marker,
                            reply_to,
                        )
                        .and_then(|draft| {
                            if forwarded {
                                draft.into_forwarded()
                            } else {
                                Ok(draft)
                            }
                        })
                        .map_err(map_dm_history_error)
                }
                Ok(_) => Err(DesktopStateError::StateUnavailable),
                Err(error) => Err(error),
            }
        };
        let sent = match draft {
            Ok(draft) => {
                self.send_packet_for_request(peer_account, draft, None)
                    .await
            }
            Err(error) => Err(error),
        };
        // A failed send forgets only this sticker's staged file, and drops its pin only when no
        // other send holds it and no DM went out with it.
        let delivered = sent
            .as_ref()
            .ok()
            .and_then(|response| parse_delivery_id(&response.delivery_id).ok());
        hub_app::finish_direct_message_sticker_send(&staged, delivered, now_ms());
        sent
    }

    /// One DM sticker's canonical WebP (review M4), fetched first from the
    /// sender's devices or the mailbox when this device does not hold it yet,
    /// so a received sticker shows without anyone asking: it is bounded by
    /// `STICKER_MAX_BYTES` and is the friend's own content, never a third
    /// party's, so no download setting or tap-to-load holds it back. Refused
    /// unless its bytes hash to the sticker's id, so the row falls back to
    /// the ordinary file card; a failed fetch keeps its own code.
    pub async fn dm_sticker_bytes(
        &self,
        peer_account_id: String,
        delivery_id: String,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let delivery = parse_delivery_id(&delivery_id)?;
        // The shared sticker store is checked before any fetch: a pack,
        // personal sticker or earlier received copy renders as it is.
        match self.read_dm_sticker_bytes(peer_account, delivery).await {
            Ok(bytes) => return Ok(bytes),
            Err(DesktopStateError::DmAttachment(DmAttachmentErrorKind::NotDownloaded)) => {}
            Err(error) => return Err(error),
        }
        let attachment = {
            let device = self
                .bind_device_for_read(DesktopStateError::DeviceUnlock, || {
                    DesktopStateError::StateUnavailable
                })
                .await?;
            direct_message_sticker_attachment(
                &self.app,
                device.signing_device(),
                device.identity().account_id(),
                peer_account,
                delivery,
            )
            .map_err(|error| dm_error(dm_attachment_error_kind(&error)))?
        };
        if !attachment.held {
            self.dm_fetch_attachment(
                peer_account_id,
                delivery_id,
                encode_id(attachment.content_id.as_bytes()),
                super::attachment_safety::ReceivedAttachmentFetchPurpose::Automatic,
                super::attachment_safety::ReceivedAttachmentExpectedMetadata {
                    file_name: attachment.expected.file_name,
                    media_type: attachment.expected.media_type,
                    plaintext_bytes: attachment.expected.plaintext_bytes,
                },
            )
            .await?;
            // One that waits now reads "not downloaded" below: the row shows its file card, and
            // the sticker once the file is here.
        }
        self.read_dm_sticker_bytes(peer_account, delivery).await
    }

    /// The checked bytes of a DM sticker this device holds.
    async fn read_dm_sticker_bytes(
        &self,
        peer_account: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or(dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let result = direct_message_sticker_bytes(
            &self.app,
            device.signing_device(),
            &blobs,
            device.identity().account_id(),
            peer_account,
            delivery_id,
        )
        .await;
        let current = self.device_binding_is_current(&binding, &device);
        device.lock();
        if !current {
            return Err(DesktopStateError::StateUnavailable);
        }
        result.map_err(|error| dm_error(dm_attachment_error_kind(&error)))
    }

    /// Fetches `content_id` of the DM delivered as `delivery_id` in the
    /// conversation with `peer_account_id` from the sender's device, the DM
    /// twin of `scoped_fetch_attachment` and locked the same way: never
    /// `operations` across the transfer, which takes one of the attachment
    /// download slots, holds the `network` lock only to start the network and
    /// take its fetcher (R-DESK-2), and ends when shutdown begins
    /// (`dm_attachment_network_unavailable`).
    /// A file this device already holds is `fetched: true` at once. While it
    /// runs, the conversation shows the file `downloading`. One no device could
    /// serve just now answers `waiting: true` and reads `waiting`; any other
    /// failure leaves it `failed` with its code (see the module doc). A second
    /// fetch of the same file waits for the first and then finds it held.
    async fn dm_fetch_context_changed(&self, context: super::NetworkOperationContext) {
        let mut changes = self.network_generation.subscribe();
        while self.network_operation_is_current(context) {
            match changes.recv().await {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    }

    /// The attachment downloads (DM and Space files) running now and how far each got. Empty
    /// while content storage is closed or busy, so a progress read never waits on it.
    pub async fn attachment_download_progress(&self) -> Vec<AttachmentDownloadProgress> {
        let Some(blobs) = self
            .content_blobs
            .try_lock()
            .ok()
            .and_then(|held| held.clone())
        else {
            return Vec::new();
        };
        let mut progress = Vec::new();
        for download in self.app.running_attachment_downloads() {
            let Ok(received) = blobs
                .space_blob_local_bytes(download.ciphertext_blob_hash)
                .await
            else {
                continue;
            };
            let (kind, id) = match download.file {
                hub_app::AttachmentDownloadFile::DirectMessage(content_id) => {
                    ("dm", encode_id(content_id.as_bytes()))
                }
                hub_app::AttachmentDownloadFile::Space(origin_operation_id) => {
                    ("space", encode_id(origin_operation_id.as_bytes()))
                }
            };
            progress.push(AttachmentDownloadProgress {
                kind,
                id,
                received_bytes: received.min(download.ciphertext_bytes),
                total_bytes: download.ciphertext_bytes,
            });
        }
        progress
    }

    /// The latest Space file transfers, oldest first, for the network diagnostic (#213).
    pub fn attachment_transfer_stats(&self) -> Vec<hub_app::AttachmentTransferStats> {
        self.app.recent_attachment_transfers()
    }

    /// Cancels only the exact current session/device/delivery lease named by a downloading snapshot.
    /// Does not acquire the network lock, erase ciphertext, or retire a replacement.
    pub async fn dm_cancel_attachment_fetch(
        &self,
        peer_account_id: String,
        delivery_id: String,
        content_id: String,
        fetch_cancel_id: String,
    ) -> Result<bool, DesktopStateError> {
        let peer = parse_account_id(&peer_account_id)?;
        let delivery = parse_delivery_id(&delivery_id)?;
        let content = parse_content_id(&content_id)?;
        if fetch_cancel_id.len() != 32 || !fetch_cancel_id.is_ascii() {
            return Err(dm_error(DmAttachmentErrorKind::InvalidInput));
        }
        let mut id = [0_u8; 16];
        for (index, slot) in id.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&fetch_cancel_id[index * 2..index * 2 + 2], 16)
                .map_err(|_| dm_error(DmAttachmentErrorKind::InvalidInput))?;
        }
        let context = self
            .capture_network_operation_context(dm_error(DmAttachmentErrorKind::NetworkUnavailable))
            .await?;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::StateUnavailable);
        }
        let scope = DmFetchScope {
            session: context.session_id,
            activation: context.network_generation,
            account: context.identity.account_id(),
            device: context.identity.device_id(),
            device_generation: context.identity.device_generation(),
            peer,
            delivery,
            content,
        };
        self.update_dm_attachment_transfers(|transfers| transfers.cancellations.cancel(scope, id))
    }

    /// Ends the wait of `content_id` for a holder, and its retry in flight
    /// (`hub_app::HubApp::cancel_direct_message_attachment_wait`). Whether it waited.
    pub fn dm_cancel_attachment_wait(
        &self,
        peer_account_id: &str,
        delivery_id: &str,
        content_id: &str,
    ) -> Result<bool, DesktopStateError> {
        Ok(self.app.cancel_direct_message_attachment_wait(
            parse_account_id(peer_account_id)?,
            parse_delivery_id(delivery_id)?,
            parse_content_id(content_id)?,
        ))
    }

    pub async fn dm_fetch_attachment(
        &self,
        peer_account_id: String,
        delivery_id: String,
        content_id: String,
        purpose: super::attachment_safety::ReceivedAttachmentFetchPurpose,
        expected_metadata: super::attachment_safety::ReceivedAttachmentExpectedMetadata,
    ) -> Result<DmFetchAttachmentResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let delivery_id = parse_delivery_id(&delivery_id)?;
        let content_id = parse_content_id(&content_id)?;
        let intent = expected_metadata.fetch_intent(purpose);
        let context = self
            .capture_network_operation_context(dm_error(DmAttachmentErrorKind::NetworkUnavailable))
            .await?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let result = async {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                return Err(DesktopStateError::StateUnavailable);
            }
            let available = self.preflight_dm_attachment_fetch(
                context,
                device.signing_device(),
                peer_account,
                delivery_id,
                content_id,
                &intent,
            )?;
            if available {
                return Ok(DmFetchAttachmentResponse::FETCHED);
            }
            let scope = DmFetchScope { session: context.session_id, activation: context.network_generation,
                account: context.identity.account_id(), device: context.identity.device_id(),
                device_generation: context.identity.device_generation(), peer: peer_account, delivery: delivery_id, content: content_id };
            let (operation, fetch_lease) = self.update_dm_attachment_transfers(|transfers| transfers.begin_cancellable(content_id, scope))??;
            drop(_operation);
            let result = tokio::select! {
                biased;
                _ = fetch_lease.cancellation().cancelled() => Err(dm_error(DmAttachmentErrorKind::Cancelled)),
                _ = self.dm_fetch_context_changed(context) => Err(DesktopStateError::StateUnavailable),
                result = self.run_dm_attachment_fetch(context, device.signing_device(), peer_account,
                    delivery_id, content_id, &intent) => result,
            };
            // A cancel that came as this fetch settled ends its wait too.
            let result = match result {
                Ok(response) if response.waiting && fetch_lease.cancellation().is_cancelled() => {
                    self.app.cancel_direct_message_attachment_wait(peer_account, delivery_id, content_id);
                    Err(dm_error(DmAttachmentErrorKind::Cancelled))
                }
                result => result,
            };
            let failure = match &result {
                Ok(_) => None,
                Err(DesktopStateError::AttachmentAutomaticDownloadLimit) => {
                    Some(DmAttachmentErrorKind::AutomaticDownloadLimit)
                }
                Err(DesktopStateError::AttachmentFetchIntentChanged) => {
                    Some(DmAttachmentErrorKind::FetchIntentChanged)
                }
                Err(DesktopStateError::DmAttachment(kind)) => Some(*kind),
                Err(_) => Some(DmAttachmentErrorKind::Internal),
            };
            // The network guard is gone before this commit checkpoint. A late
            // old-account result clears only its own operation, never a newer one.
            let _operation = self.operations.write().await;
            let current = self.network_operation_is_current(context)
                && self.device_binding_is_current(&binding, &device);
            self.update_dm_attachment_transfers(|transfers| {
                transfers.finish(
                    content_id,
                    operation,
                    intent.purpose,
                    if current { failure } else { None },
                )
            })?;
            if !current {
                // The same device under a new network: the file goes on with that one.
                let here = result.is_ok_and(|response| response.fetched);
                if !here && self.device_binding_is_current(&binding, &device) {
                    self.app.keep_direct_message_attachment_waiting(
                        device.signing_device(),
                        device.identity().account_id(),
                        peer_account,
                        delivery_id,
                        content_id,
                        &intent,
                    );
                }
                return Err(DesktopStateError::StateUnavailable);
            }
            result
        }
        .await;
        device.lock();
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_dm_attachment_fetch(
        &self,
        context: super::NetworkOperationContext,
        device: &hub_crypto::DeviceKeyBundle,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        content_id: ContentId,
        intent: &hub_app::AttachmentFetchIntent,
    ) -> Result<DmFetchAttachmentResponse, DesktopStateError> {
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let _slot = self.attachment_fetch_slot().await?;
        let mut network = self.network.lock().await;
        if network
            .running_identity()
            .is_some_and(|identity| identity != context.identity)
        {
            return Err(DesktopStateError::StateUnavailable);
        }
        if self.preflight_dm_attachment_fetch(
            context,
            device,
            peer_account,
            delivery_id,
            content_id,
            intent,
        )? {
            return Ok(DmFetchAttachmentResponse::FETCHED);
        }
        network
            .ensure_running(Arc::clone(&self.app))
            .await
            .map_err(|error| dm_error(dm_fetch_error_kind(&error.into())))?;
        if network
            .running_identity()
            .is_some_and(|identity| identity != context.identity)
        {
            return Err(DesktopStateError::StateUnavailable);
        }
        if self.preflight_dm_attachment_fetch(
            context,
            device,
            peer_account,
            delivery_id,
            content_id,
            intent,
        )? {
            return Ok(DmFetchAttachmentResponse::FETCHED);
        }
        let fetcher = network
            .attachment_fetcher(DesktopDmAttachmentFetchNetworkError::Unconfigured)
            .map_err(|error| dm_error(dm_fetch_error_kind(&error)))?;
        drop(network);
        let fetched = self
            .until_shutdown(fetcher.fetch_direct_message_attachment(
                peer_account,
                delivery_id,
                content_id,
                intent,
            ))
            .await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::StateUnavailable);
        }
        match fetched.ok_or(dm_error(DmAttachmentErrorKind::NetworkUnavailable))? {
            Ok(_) | Err(DirectMessageAttachmentFetchError::AlreadyAvailable) => {
                Ok(DmFetchAttachmentResponse::FETCHED)
            }
            Err(DirectMessageAttachmentFetchError::Intent(error)) => Err(
                super::attachment_safety::map_attachment_fetch_intent_error(&error),
            ),
            // No device could serve it, for a reason that can pass: it waits and is fetched
            // again without anyone asking.
            Err(error)
                if fetcher
                    .wait_for_direct_message_holder(
                        peer_account,
                        delivery_id,
                        content_id,
                        intent,
                        &error,
                    )
                    .await =>
            {
                Ok(DmFetchAttachmentResponse::WAITING)
            }
            Err(error) => Err(dm_error(dm_fetch_error_kind(&error.into()))),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn preflight_dm_attachment_fetch(
        &self,
        context: super::NetworkOperationContext,
        device: &hub_crypto::DeviceKeyBundle,
        peer_account: AccountId,
        delivery_id: hub_core::ids::DeliveryId,
        content_id: ContentId,
        intent: &hub_app::AttachmentFetchIntent,
    ) -> Result<bool, DesktopStateError> {
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::StateUnavailable);
        }
        hub_app::preflight_direct_message_attachment_fetch(
            &self.app,
            device,
            context.identity.account_id(),
            peer_account,
            delivery_id,
            content_id,
            intent,
        )
        .map_err(|error| match error {
            DirectMessageAttachmentFetchError::Intent(error) => {
                super::attachment_safety::map_attachment_fetch_intent_error(&error)
            }
            other => dm_error(dm_fetch_error_kind(
                &DesktopDmAttachmentFetchNetworkError::Fetch(other),
            )),
        })
    }

    /// Updates this session's fetch states, which the conversation's next
    /// read shows.
    fn update_dm_attachment_transfers<T>(
        &self,
        update: impl FnOnce(&mut DmAttachmentTransfers) -> T,
    ) -> Result<T, DesktopStateError> {
        let mut transfers = self.dm_attachment_transfers.lock_unpoisoned();
        Ok(update(&mut transfers))
    }

    /// Saves `content_id` of the DM delivered as `delivery_id` into
    /// `destination_parent`, the DM twin of `scoped_export_attachment`: under
    /// the sender's file name made safe, never replacing a file (`name (n).ext`
    /// when the name is taken). `dm_attachment_not_downloaded` until fetched.
    #[cfg(all(test, windows))]
    pub async fn dm_export_attachment(
        &self,
        peer_account_id: String,
        delivery_id: String,
        content_id: String,
        destination_parent: PathBuf,
    ) -> Result<DmExportAttachmentResponse, DesktopStateError> {
        self.dm_export_attachment_with_context(
            peer_account_id,
            delivery_id,
            content_id,
            destination_parent,
            None,
        )
        .await
    }

    pub(crate) async fn dm_export_attachment_with_context(
        &self,
        peer_account_id: String,
        delivery_id: String,
        content_id: String,
        destination_parent: PathBuf,
        expected_context: Option<super::attachment_safety::ReceivedAttachmentExportContext>,
    ) -> Result<DmExportAttachmentResponse, DesktopStateError> {
        let target = super::attachment_thumbnails::StoredAttachmentThumbnailTarget::DirectMessage {
            peer_account_id: peer_account_id.clone(),
            delivery_id: delivery_id.clone(),
            content_id: content_id.clone(),
        };
        if let Some(context) = &expected_context {
            self.validate_received_attachment_export_context(context)
                .await?;
            self.require_received_attachment_export_target(context, &target)?;
        }
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let peer_account = parse_account_id(&peer_account_id)?;
        let delivery_id = parse_delivery_id(&delivery_id)?;
        let content_id = parse_content_id(&content_id)?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or(dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device)
            || expected_context
                .as_ref()
                .is_some_and(|context| !self.received_attachment_export_context_is_current(context))
        {
            device.lock();
            return Err(DesktopStateError::StateUnavailable);
        }
        let local_account = device.identity().account_id();
        let destination = (|| {
            let attachment = direct_message_attachment(
                &self.app,
                device.signing_device(),
                local_account,
                peer_account,
                delivery_id,
                content_id,
            )
            .map_err(|error| dm_error(dm_attachment_error_kind(&error)))?;
            if !attachment.available
                && direct_message_sticker_local_bytes(
                    &self.app,
                    device.signing_device(),
                    local_account,
                    peer_account,
                    delivery_id,
                )
                .map_err(|error| dm_error(dm_attachment_error_kind(&error)))?
                .is_none()
            {
                return Err(dm_error(DmAttachmentErrorKind::NotDownloaded));
            }
            let metadata = if let Some(context) = &expected_context {
                self.require_received_attachment_export_descriptor(
                    context,
                    &target,
                    &super::attachment_safety::ReceivedAttachmentExportDescriptor::DirectMessage(
                        attachment.clone(),
                    ),
                )?
            } else {
                super::attachment_safety::ReceivedAttachmentExpectedMetadata {
                    file_name: attachment.file_name.clone(),
                    media_type: attachment.media_type.clone(),
                    plaintext_bytes: attachment.plaintext_bytes,
                }
            };
            let file_name = sanitize_export_file_name(&metadata.file_name);
            unused_export_destination(&destination_parent, &file_name)
                .map_err(|_| dm_error(DmAttachmentErrorKind::InvalidInput))
        })();
        // Pass-3 D2-03: the whole-file decrypt and write runs without the global operations
        // lock, under the content operation guard; the result is published only when the state
        // it was bound to is still current.
        drop(_operation);
        let result = async {
            let destination = destination?;
            let (protect, protection_failed) =
                crate::received_file_safety::export_protection_hook();
            export_direct_message_attachment_with_protection(
                &self.app,
                device.signing_device(),
                &blobs,
                local_account,
                peer_account,
                delivery_id,
                content_id,
                &destination,
                protect,
            )
            .await
            .map_err(|error| {
                crate::received_file_safety::export_error(
                    &protection_failed,
                    dm_error(dm_attachment_error_kind(&error)),
                )
            })
        }
        .await;
        let _operation = self.operations.write().await;
        let current = self.device_binding_is_current(&binding, &device)
            && expected_context
                .as_ref()
                .is_none_or(|context| self.received_attachment_export_context_is_current(context));
        device.lock();
        let outcome = result?;
        if !current {
            return Err(DesktopStateError::StateUnavailable);
        }
        crate::received_file_safety::record_saved_attachment(local_account, &outcome.destination)?;
        Ok(DmExportAttachmentResponse {
            destination: outcome.destination.to_string_lossy().into_owned(),
            file_bytes: outcome.file_bytes,
        })
    }

    pub(super) async fn dm_received_attachment_export_descriptor(
        &self,
        peer_account_id: String,
        delivery_id: String,
        content_id: String,
        expected_binding: &super::device_unlock::DeviceUnlockBinding,
    ) -> Result<super::attachment_safety::ReceivedAttachmentExportDescriptor, DesktopStateError>
    {
        let _lease = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let peer = parse_account_id(&peer_account_id)?;
        let delivery = parse_delivery_id(&delivery_id)?;
        let content = parse_content_id(&content_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        let result = (|| {
            if !self.device_binding_is_current(&binding, &device)
                || !self.device_unlock_binding_is_current(expected_binding)
            {
                return Err(DesktopStateError::StateUnavailable);
            }
            let file = direct_message_attachment(
                &self.app,
                device.signing_device(),
                device.identity().account_id(),
                peer,
                delivery,
                content,
            )
            .map_err(|error| dm_error(dm_attachment_error_kind(&error)))?;
            if !file.available {
                return Err(dm_error(DmAttachmentErrorKind::NotDownloaded));
            }
            Ok(super::attachment_safety::ReceivedAttachmentExportDescriptor::DirectMessage(file))
        })();
        device.lock();
        result
    }

    /// Reads `content_id` of the DM delivered as `delivery_id` into memory
    /// for the in-app viewer, the DM twin of `scoped_preview_attachment`:
    /// `dm_attachment_not_downloaded` until fetched, and
    /// `dm_attachment_preview_too_large` past 100 MiB.
    pub async fn dm_preview_attachment(
        &self,
        peer_account_id: String,
        delivery_id: String,
        content_id: String,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let _permit = super::attachment_safety::ATTACHMENT_SAFETY_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        let key = super::clean_images::attachment_key(
            account,
            "viewer",
            &["dm", &peer_account_id, &delivery_id, &content_id],
        );
        if let Some(cached) = super::clean_images::cached(&key) {
            self.dm_preview_attachment_within(
                peer_account_id,
                delivery_id,
                content_id,
                SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES,
                true,
            )
            .await?;
            if self.event_account_id() != Some(account) {
                return Err(DesktopStateError::StateUnavailable);
            }
            return cached
                .map(|image| image.bytes.clone())
                .map_err(|_| dm_error(DmAttachmentErrorKind::PreviewUnsupported));
        }
        let bytes = self
            .dm_preview_attachment_within(
                peer_account_id.clone(),
                delivery_id.clone(),
                content_id.clone(),
                SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES,
                false,
            )
            .await?;
        let report = self
            .dm_attachment_safety(peer_account_id, delivery_id, content_id, Some(&bytes))
            .await?;
        if report.preview_limit_exceeded
            || (report.detected_type == "svg" && bytes.len() > 1024 * 1024)
        {
            return Err(dm_error(DmAttachmentErrorKind::PreviewTooLarge));
        }
        if !report.preview_allowed {
            return Err(dm_error(DmAttachmentErrorKind::PreviewUnsupported));
        }
        // A GIF past its frame budget is shown as its first frame instead (below).
        if matches!(report.detected_type, "png" | "jpeg" | "webp")
            && !hub_app::attachment_preview_image_is_bounded(&bytes)
        {
            return Err(dm_error(DmAttachmentErrorKind::PreviewUnsupported));
        }
        // The viewer is handed a clean copy of a raster image, never the peer's bytes.
        let bytes = if matches!(report.detected_type, "png" | "jpeg" | "webp" | "gif") {
            super::clean_images::clean_and_cache(key, bytes, hub_app::CLEAN_IMAGE_VIEWER_EDGE)
                .await
                .map_err(|_| dm_error(DmAttachmentErrorKind::PreviewUnsupported))?
                .bytes
                .clone()
        } else {
            bytes
        };
        if self.event_account_id() != Some(account) {
            return Err(DesktopStateError::StateUnavailable);
        }
        Ok(bytes)
    }

    pub(super) async fn dm_attachment_safety(
        &self,
        peer_account_id: String,
        delivery_id: String,
        content_id: String,
        prefix: Option<&[u8]>,
    ) -> Result<hub_app::AttachmentSafety, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let peer = parse_account_id(&peer_account_id)?;
        let delivery = parse_delivery_id(&delivery_id)?;
        let content = parse_content_id(&content_id)?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or(dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::StateUnavailable);
        }
        let local = device.identity().account_id();
        let resolved = direct_message_attachment(
            &self.app,
            device.signing_device(),
            local,
            peer,
            delivery,
            content,
        )
        .map_err(|error| dm_error(dm_attachment_error_kind(&error)));
        // Pass-3 D2-03: the prefix inspection authenticates the whole file, so it runs without
        // the global operations lock; the result is checked again under it.
        drop(_operation);
        let result = async {
            let attachment = resolved?;
            if !attachment.available {
                return Err(dm_error(DmAttachmentErrorKind::NotDownloaded));
            }
            let captured;
            let (bytes, archive_risky) = if let Some(file) = prefix {
                // A preview hands in the whole file.
                (file, hub_app::archive_bytes_have_risky_entries(file))
            } else {
                captured = hub_app::inspect_direct_message_attachment_prefix(
                    &self.app,
                    device.signing_device(),
                    &blobs,
                    local,
                    peer,
                    delivery,
                    content,
                )
                .await
                .map_err(|error| dm_error(dm_attachment_error_kind(&error)))?;
                (captured.prefix.as_slice(), captured.archive_risky)
            };
            let _operation = self.operations.write().await;
            let current = direct_message_attachment(
                &self.app,
                device.signing_device(),
                local,
                peer,
                delivery,
                content,
            )
            .map_err(|error| dm_error(dm_attachment_error_kind(&error)))?;
            if !self.device_binding_is_current(&binding, &device)
                || !current.available
                || current.file_name != attachment.file_name
                || current.media_type != attachment.media_type
            {
                return Err(DesktopStateError::StateUnavailable);
            }
            let mut safety = hub_app::attachment_safety(
                &bytes[..bytes.len().min(hub_app::ATTACHMENT_SAFETY_PREFIX_BYTES)],
                &attachment.file_name,
                &attachment.media_type,
            );
            safety.archive_risky = archive_risky;
            if attachment.plaintext_bytes > SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES
                || (safety.detected_type == "svg" && attachment.plaintext_bytes > 1024 * 1024)
            {
                safety.preview_allowed = false;
                safety.preview_limit_exceeded = true;
            }
            Ok(safety)
        }
        .await;
        device.lock();
        result
    }

    pub(super) async fn dm_preview_attachment_within(
        &self,
        peer_account_id: String,
        delivery_id: String,
        content_id: String,
        max_bytes: u64,
        validate_only: bool,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let peer_account = parse_account_id(&peer_account_id)?;
        let delivery_id = parse_delivery_id(&delivery_id)?;
        let content_id = parse_content_id(&content_id)?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or(dm_error(DmAttachmentErrorKind::StorageUnavailable))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::StateUnavailable);
        }
        if validate_only {
            let result = direct_message_attachment(
                &self.app,
                device.signing_device(),
                device.identity().account_id(),
                peer_account,
                delivery_id,
                content_id,
            )
            .map_err(|error| dm_error(dm_attachment_error_kind(&error)));
            device.lock();
            let attachment = result?;
            if !attachment.available {
                return Err(dm_error(DmAttachmentErrorKind::NotDownloaded));
            }
            return Ok(Vec::new());
        }
        // Pass-3 D2-03: the preview authenticates the whole file without the global operations
        // lock; its bytes are returned only while the state it was bound to is current.
        drop(_operation);
        let result = preview_direct_message_attachment(
            &self.app,
            device.signing_device(),
            &blobs,
            device.identity().account_id(),
            peer_account,
            delivery_id,
            content_id,
            max_bytes,
        )
        .await;
        let _operation = self.operations.write().await;
        let current = self.device_binding_is_current(&binding, &device);
        device.lock();
        let bytes = result.map_err(|error| dm_error(dm_attachment_error_kind(&error)))?;
        if !current {
            return Err(DesktopStateError::StateUnavailable);
        }
        Ok(bytes)
    }

    /// One page of the media (`kind` `media`), files (`files`) or links
    /// (`links`) shared in the conversation with `peer_account_id` (test round
    /// 1, T23), newest first, from `before_seq` (a previous page's
    /// `nextBeforeSeq`) on; `limit` is 1 to 100.
    pub async fn dm_shared_content(
        &self,
        peer_account_id: String,
        kind: String,
        before_seq: Option<String>,
        limit: u32,
    ) -> Result<DmSharedContentResponse, DesktopStateError> {
        let peer_account = parse_account_id(&peer_account_id)?;
        let kind = parse_shared_content_kind(&kind)?;
        let limit =
            usize::try_from(limit).map_err(|_| dm_error(DmAttachmentErrorKind::InvalidInput))?;
        let device = self
            .bind_device_for_write(DesktopStateError::FriendNetworkUnavailable, || {
                DesktopStateError::MessageHistory
            })
            .await?;
        let page = self.app.message_history().shared_content(
            device.signing_device(),
            device.identity().account_id(),
            peer_account,
            kind,
            before_seq.as_deref(),
            limit,
        );
        let page = page.map_err(map_dm_history_error)?;
        let transfers = self.dm_attachment_transfers.lock_unpoisoned();
        Ok(dm_shared_content_response(page, &transfers))
    }

    /// The Space channel twin of [`Self::dm_shared_content`] (test round 1,
    /// T23): `before` is a previous page's `nextCursor`, and each file
    /// carries the state a channel message's attachment does.
    pub async fn scoped_shared_content(
        &self,
        space_id: String,
        channel_id: String,
        kind: String,
        before: Option<String>,
        limit: u32,
    ) -> Result<ScopedSharedContentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let kind = parse_shared_content_kind(&kind).map_err(|_| scoped_invalid_input())?;
        let before = before
            .as_deref()
            .map(parse_scoped_message_cursor)
            .transpose()?;
        let limit = usize::try_from(limit).map_err(|_| scoped_invalid_input())?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let page = scoped_channel_shared_content(
            &self.app,
            device.signing_device(),
            room_id,
            channel_id,
            kind,
            before,
            limit,
        );
        let page = page.map_err(|error| match error {
            SharedContentError::InvalidPage => scoped_invalid_input(),
            SharedContentError::Projection(error) => map_scoped_projection_error(error),
        })?;
        Ok(scoped_shared_content_response(page))
    }
}

fn dm_shared_content_response(
    page: DirectMessageSharedContentPage,
    transfers: &DmAttachmentTransfers,
) -> DmSharedContentResponse {
    DmSharedContentResponse {
        entries: page
            .entries
            .into_iter()
            .map(|entry| DmSharedEntrySnapshot {
                delivery_id: encode_id(entry.delivery_id.as_bytes()),
                direction: match entry.direction {
                    LocalMessageDirection::Incoming => SharedDirectionSnapshot::Incoming,
                    LocalMessageDirection::Outgoing => SharedDirectionSnapshot::Outgoing,
                },
                created_at_ms: entry.created_at_ms,
                item: match entry.item {
                    DirectMessageSharedItem::Attachment(attachment) => {
                        DmSharedItemSnapshot::Attachment {
                            attachment: DmAttachmentSnapshot::new(attachment, transfers),
                        }
                    }
                    DirectMessageSharedItem::Link(url) => DmSharedItemSnapshot::Link { url },
                },
            })
            .collect(),
        next_before_seq: page.next_before,
    }
}

fn scoped_shared_content_response(page: ScopedSharedContentPage) -> ScopedSharedContentResponse {
    ScopedSharedContentResponse {
        entries: page
            .entries
            .into_iter()
            .map(|entry| ScopedSharedEntrySnapshot {
                create_operation_id: encode_id(entry.create_operation_id.as_bytes()),
                author_account_id: encode_id(entry.author_account_id.as_bytes()),
                author_display_name: entry.author_display_name,
                origin_account_id: match &entry.item {
                    ScopedSharedItem::Attachment(file) => {
                        file.origin_account_id.map(|id| encode_id(id.as_bytes()))
                    }
                    ScopedSharedItem::Link(_) => None,
                },
                created_at_ms: entry.created_at_ms,
                item: match entry.item {
                    ScopedSharedItem::Attachment(attachment) => {
                        ScopedSharedItemSnapshot::Attachment {
                            attachment: ScopedSharedAttachmentSnapshot {
                                origin_operation_id: encode_id(
                                    attachment.origin_operation_id.as_bytes(),
                                ),
                                file_name: attachment.file_name,
                                media_type: attachment.media_type,
                                ciphertext_bytes: attachment.ciphertext_bytes,
                                plaintext_bytes: attachment.plaintext_bytes,
                                state: match attachment.state {
                                    ScopedAttachmentState::Available => {
                                        ScopedSharedAttachmentStateSnapshot::Available
                                    }
                                    ScopedAttachmentState::NotDownloaded => {
                                        ScopedSharedAttachmentStateSnapshot::NotDownloaded
                                    }
                                    ScopedAttachmentState::Waiting(_) => {
                                        ScopedSharedAttachmentStateSnapshot::Waiting
                                    }
                                    ScopedAttachmentState::Pending => {
                                        ScopedSharedAttachmentStateSnapshot::Pending
                                    }
                                    ScopedAttachmentState::Invalid => {
                                        ScopedSharedAttachmentStateSnapshot::Invalid
                                    }
                                },
                            },
                        }
                    }
                    ScopedSharedItem::Link(url) => ScopedSharedItemSnapshot::Link { url },
                },
            })
            .collect(),
        next_cursor: page.next_cursor.map(encode_scoped_message_cursor),
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{RoomChannelId, RoomId};

    use super::super::attachment_selections::AttachmentSelectionRegistry;
    use super::*;

    const ALL_KINDS: [DmAttachmentErrorKind; 13] = [
        DmAttachmentErrorKind::InvalidInput,
        DmAttachmentErrorKind::NotFound,
        DmAttachmentErrorKind::NotDownloaded,
        DmAttachmentErrorKind::PreviewTooLarge,
        DmAttachmentErrorKind::TextTooLong,
        DmAttachmentErrorKind::ContactUnavailable,
        DmAttachmentErrorKind::SenderUnreachable,
        DmAttachmentErrorKind::SenderDeviceGone,
        DmAttachmentErrorKind::TransferFailed,
        DmAttachmentErrorKind::NetworkUnavailable,
        DmAttachmentErrorKind::StorageUnavailable,
        DmAttachmentErrorKind::Corrupt,
        DmAttachmentErrorKind::Internal,
    ];

    /// A fetch step that outlived its deadline reads as an interrupted
    /// transfer, which the person retries, never as a hang or an internal
    /// fault.
    #[test]
    fn a_stalled_dm_file_fetch_reads_as_a_failed_transfer() {
        for phase in [
            hub_app::AttachmentFetchPhase::Connect,
            hub_app::AttachmentFetchPhase::Plan,
            hub_app::AttachmentFetchPhase::Transfer,
            hub_app::AttachmentFetchPhase::Persist,
        ] {
            let kind = dm_fetch_error_kind(&DesktopDmAttachmentFetchNetworkError::Fetch(
                DirectMessageAttachmentFetchError::Stalled(phase),
            ));
            assert_eq!(kind.code(), "dm_attachment_transfer_failed");
        }
        let idle = dm_fetch_error_kind(&DesktopDmAttachmentFetchNetworkError::Fetch(
            DirectMessageAttachmentFetchError::Transfer(
                hub_net::BlobStoreError::SpaceBlobFetchIdleTimeout,
            ),
        ));
        assert_eq!(idle.code(), "dm_attachment_transfer_failed");
    }

    /// The viewer tells "download it first" and "too large, save it instead"
    /// apart by these two suffixes, as for the Space twins.
    #[test]
    fn dm_attachment_error_codes_are_distinct_and_prefixed() {
        let codes = ALL_KINDS
            .iter()
            .map(|kind| kind.code())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(codes.len(), ALL_KINDS.len());
        assert!(codes.iter().all(|code| code.starts_with("dm_attachment_")));
        assert!(
            DmAttachmentErrorKind::NotDownloaded
                .code()
                .ends_with("_attachment_not_downloaded")
        );
        assert!(
            DmAttachmentErrorKind::PreviewTooLarge
                .code()
                .ends_with("_attachment_preview_too_large")
        );
    }

    /// A selection picked for one conversation serves neither another one
    /// nor a Space channel, and a discarded one -- a cancelled send -- serves
    /// nothing.
    #[test]
    fn a_dm_selection_serves_only_its_conversation() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("photo.png");
        std::fs::write(&source, b"photo").unwrap();
        let account = AccountId::from_bytes([1; 32]);
        let friend = SelectionTarget::DirectMessage {
            peer_account_id: AccountId::from_bytes([2; 32]),
        };
        let mut registry = AttachmentSelectionRegistry::default();
        let selection = registry
            .register(account, 7, friend, vec![source], 100)
            .unwrap();
        for other in [
            SelectionTarget::DirectMessage {
                peer_account_id: AccountId::from_bytes([3; 32]),
            },
            SelectionTarget::SpaceChannel {
                room_id: RoomId::from_bytes([2; 32]),
                channel_id: RoomChannelId::from_bytes([2; 32]),
            },
        ] {
            assert!(matches!(
                registry.acquire(&selection.token, account, 7, other, 0, 101),
                Err(AttachmentSelectionError::Invalid)
            ));
        }
        assert!(
            registry
                .acquire(&selection.token, account, 7, friend, 0, 101)
                .is_ok()
        );
        registry.finish(&selection.token, true, 102);

        registry
            .discard(&selection.token, account, 7, friend, 103)
            .unwrap();
        assert!(matches!(
            registry.acquire(&selection.token, account, 7, friend, 0, 104),
            Err(AttachmentSelectionError::Invalid)
        ));
        assert!(matches!(
            map_dm_selection_error(AttachmentSelectionError::Invalid),
            DesktopStateError::SpaceAttachmentSelectionInvalid
        ));
    }

    /// A file held here reads `available` whatever this session tried; one
    /// being fetched `downloading`; one whose fetch failed `failed` with the
    /// failure's code; and past the bound old failures are forgotten.
    #[test]
    fn transfer_states_reach_the_snapshot() {
        let content_id = ContentId::from_bytes([9; 32]);
        let attachment = |available| ConversationAttachment {
            content_id,
            file_name: "notes.txt".to_owned(),
            media_type: "text/plain".to_owned(),
            plaintext_bytes: 5,
            available,
            wait: None,
        };
        let state = |available, transfers: &DmAttachmentTransfers| {
            let snapshot =
                serde_json::to_value(DmAttachmentSnapshot::new(attachment(available), transfers))
                    .unwrap();
            (snapshot["state"].clone(), snapshot["failure"].clone())
        };
        let mut transfers = DmAttachmentTransfers::default();
        assert_eq!(
            state(false, &transfers),
            ("not_downloaded".into(), serde_json::Value::Null)
        );
        let operation = transfers.begin(content_id);
        assert_eq!(state(false, &transfers).0, "downloading");
        assert_eq!(state(true, &transfers).0, "available");
        transfers.finish(
            content_id,
            operation,
            hub_app::AttachmentFetchPurpose::Manual,
            Some(DmAttachmentErrorKind::SenderUnreachable),
        );
        assert_eq!(
            state(false, &transfers),
            ("failed".into(), "dm_attachment_sender_unreachable".into())
        );
        let operation = transfers.begin(content_id);
        transfers.finish(
            content_id,
            operation,
            hub_app::AttachmentFetchPurpose::Manual,
            None,
        );
        assert_eq!(state(false, &transfers).0, "not_downloaded");

        // A waiting file reads so, over an older failure and under a person's own try of it.
        let waiting = |transfers: &DmAttachmentTransfers| {
            serde_json::to_value(DmAttachmentSnapshot::new(
                ConversationAttachment {
                    wait: Some(hub_app::ScopedAttachmentWait {
                        received_bytes: 3,
                        retrying: true,
                    }),
                    ..attachment(false)
                },
                transfers,
            ))
            .unwrap()
        };
        let operation = transfers.begin(content_id);
        assert_eq!(waiting(&transfers)["state"], "downloading");
        assert!(waiting(&transfers)["wait"].is_null());
        transfers.finish(
            content_id,
            operation,
            hub_app::AttachmentFetchPurpose::Manual,
            Some(DmAttachmentErrorKind::SenderUnreachable),
        );
        let shown = waiting(&transfers);
        assert_eq!(shown["state"], "waiting");
        assert!(shown["failure"].is_null());
        assert_eq!(
            shown["wait"],
            serde_json::json!({"receivedBytes": 3, "retrying": true})
        );

        for marker in 0..=MAX_REMEMBERED_FAILURES as u64 {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&marker.to_be_bytes());
            let id = ContentId::from_bytes(bytes);
            let operation = transfers.begin(id);
            transfers.finish(
                id,
                operation,
                hub_app::AttachmentFetchPurpose::Manual,
                Some(DmAttachmentErrorKind::TransferFailed),
            );
        }
        assert!(transfers.states.len() <= MAX_REMEMBERED_FAILURES);
    }

    #[test]
    fn automatic_fetch_failure_leaves_no_native_failure_badge() {
        let content = ContentId::from_bytes([0x81; 32]);
        let mut transfers = DmAttachmentTransfers::default();
        for failure in [
            DmAttachmentErrorKind::FetchIntentChanged,
            DmAttachmentErrorKind::AutomaticDownloadLimit,
            DmAttachmentErrorKind::AutomaticDownloadPaused,
            DmAttachmentErrorKind::SenderUnreachable,
        ] {
            let operation = transfers.begin(content);
            transfers.finish(
                content,
                operation,
                hub_app::AttachmentFetchPurpose::Automatic,
                Some(failure),
            );
            assert_eq!(transfers.get(content), None);
            assert!(!transfers.running.contains_key(&content));
        }
    }

    #[test]
    fn an_old_fetch_completion_cannot_overwrite_a_newer_descriptor_or_manual_result() {
        let content = ContentId::from_bytes([0x82; 32]);
        let mut transfers = DmAttachmentTransfers::default();
        let old = transfers.begin(content);
        let new = transfers.begin(content);
        transfers.finish(
            content,
            old,
            hub_app::AttachmentFetchPurpose::Manual,
            Some(DmAttachmentErrorKind::FetchIntentChanged),
        );
        assert_eq!(
            transfers.get(content),
            Some(DmAttachmentTransfer::Downloading)
        );
        transfers.finish(
            content,
            new,
            hub_app::AttachmentFetchPurpose::Manual,
            Some(DmAttachmentErrorKind::SenderUnreachable),
        );
        transfers.finish(
            content,
            old,
            hub_app::AttachmentFetchPurpose::Automatic,
            None,
        );
        assert_eq!(
            transfers.get(content),
            Some(DmAttachmentTransfer::Failed(
                DmAttachmentErrorKind::SenderUnreachable
            ))
        );
        assert!(!transfers.running.contains_key(&content));
    }

    /// The DM file flow over two real account networks.
    #[cfg(windows)]
    mod network {
        use std::time::Duration;

        use super::super::super::{AccountSnapshot, AppSnapshot};
        use super::*;

        const ACCOUNT_A_MNEMONIC: &str = concat!(
            "abandon abandon abandon abandon abandon abandon ",
            "abandon abandon abandon abandon abandon about"
        );
        const ACCOUNT_B_MNEMONIC: &str =
            "legal winner thank year wave sausage worth useful legal winner thank yellow";

        fn json(value: impl Serialize) -> serde_json::Value {
            serde_json::to_value(value).unwrap()
        }

        fn account_id(snapshot: AppSnapshot) -> String {
            let AccountSnapshot::Ready(account) = snapshot.account else {
                panic!("the account should be ready");
            };
            account.account_id
        }

        fn dm_selection(
            state: &DesktopState,
            peer_account_id: &str,
            paths: Vec<PathBuf>,
        ) -> DmAttachmentSelectionRef {
            let picked = json(
                state
                    .register_dm_attachment_selection(peer_account_id.to_owned(), paths)
                    .unwrap(),
            );
            DmAttachmentSelectionRef {
                selection_token: picked["selectionToken"].as_str().unwrap().to_owned(),
                generation: u32::try_from(picked["generation"].as_u64().unwrap()).unwrap(),
                allow_unstripped: false,
            }
        }

        /// The conversation's page once it holds `count` messages.
        async fn conversation_with(
            state: &DesktopState,
            peer_account_id: &str,
            count: usize,
        ) -> serde_json::Value {
            loop {
                let page = json(
                    state
                        .conversation_page(peer_account_id.to_owned(), None)
                        .await
                        .unwrap(),
                );
                if page["messages"].as_array().unwrap().len() >= count {
                    return page;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }

        /// Test round 1, T29h and T23 over real account networks: A sends B two
        /// files; A holds them at once, B sees them not downloaded and cannot
        /// read one before fetching it; B fetches, previews (refused past its
        /// cap) and saves the picture twice without overwriting; the same file
        /// sent again is a second file; B lists the conversation's media, files
        /// and links. With A offline, the fetch of the other file fails and shows
        /// `failed`; once B blocks A it is refused before any dial.
        #[tokio::test]
        async fn dm_files_travel_between_two_friends() {
            let mailbox = crate::state::mailbox_test_support::Mailbox::new().await;
            use hub_net::EndpointMode;

            tokio::time::timeout(Duration::from_secs(120), async {
                let directory_a = tempfile::tempdir().unwrap();
                let directory_b = tempfile::tempdir().unwrap();
                let state_a = DesktopState::open_runtime_with_options(
                    Some(directory_a.path()),
                    false,
                    EndpointMode::LocalOnly,
                    Default::default(),
                )
                .await
                .unwrap();
                let state_b = DesktopState::open_runtime_with_options(
                    Some(directory_b.path()),
                    false,
                    EndpointMode::LocalOnly,
                    Default::default(),
                )
                .await
                .unwrap();
                let account_a = account_id(
                    state_a
                        .create_seeded_account_fixture(ACCOUNT_A_MNEMONIC.to_owned())
                        .await
                        .unwrap(),
                );
                state_b
                    .create_seeded_account_fixture(ACCOUNT_B_MNEMONIC.to_owned())
                    .await
                    .unwrap();
                state_a.initialize_content_storage().await.unwrap();
                state_b.initialize_content_storage().await.unwrap();
                mailbox.configure(&state_a).await;
                state_a.start_network().await.unwrap();
                mailbox.configure(&state_b).await;
                state_b.start_network().await.unwrap();
                let published_b = state_b.prepare_friend_invite().await.unwrap();
                let AccountSnapshot::Ready(ready_b) = published_b.account else {
                    panic!("account B should be ready");
                };
                let account_b = ready_b.account_id.clone();
                let requested = state_a
                    .request_friend(ready_b.friend_invite.unwrap(), "Account A".to_owned())
                    .await
                    .unwrap();
                assert_eq!(crate::state::mailbox_test_support::wait_pending_request(&state_b).await, requested.request_id);
                state_b
                    .accept_contact(requested.request_id.clone())
                    .await
                    .unwrap();
                crate::state::mailbox_test_support::wait_accepted(&state_a).await;

                let files = tempfile::tempdir().unwrap();
                let picture = files.path().join("photo.png");
                let notes = files.path().join("notes.txt");
                std::fs::write(&picture, b"not really a picture").unwrap();
                std::fs::write(&notes, b"shared notes").unwrap();
                let selection = dm_selection(&state_a, &account_b, vec![picture.clone(), notes]);
                let sent = state_a
                    .dm_send_attachments(
                        account_b.clone(),
                        Some("files at https://a.example/files".to_owned()),
                        None,
                        selection,
                    )
                    .await
                    .unwrap();
                let delivery_id = sent.delivery_id.clone();
                let own = conversation_with(&state_a, &account_b, 1).await;
                assert_eq!(own["messages"][0]["deliveryId"], delivery_id);
                let own_files = own["messages"][0]["attachments"].as_array().unwrap();
                assert_eq!(own_files.len(), 2);
                assert!(own_files.iter().all(|file| file["state"] == "available"));

                let received = conversation_with(&state_b, &account_a, 1).await;
                let message = &received["messages"][0];
                assert_eq!(message["text"], "files at https://a.example/files");
                let received_files = message["attachments"].as_array().unwrap();
                assert_eq!(received_files[0]["fileName"], "photo.png");
                assert_eq!(received_files[0]["mediaType"], "image/png");
                assert_eq!(received_files[1]["fileName"], "notes.txt");
                assert!(
                    received_files
                        .iter()
                        .all(|file| file["state"] == "not_downloaded")
                );
                let picture_id = received_files[0]["contentId"].as_str().unwrap().to_owned();
                let notes_id = received_files[1]["contentId"].as_str().unwrap().to_owned();
                let picture_metadata = super::super::super::attachment_safety::ReceivedAttachmentExpectedMetadata {
                    file_name: "photo.png".into(), media_type: "image/png".into(), plaintext_bytes: 20,
                };
                let notes_metadata = super::super::super::attachment_safety::ReceivedAttachmentExpectedMetadata {
                    file_name: "notes.txt".into(), media_type: "text/plain".into(), plaintext_bytes: 12,
                };
                for field in 0..3 {
                    let mut stale = picture_metadata.clone();
                    match field {
                        0 => stale.file_name = "old-photo.png".into(),
                        1 => stale.media_type = "image/jpeg".into(),
                        _ => stale.plaintext_bytes += 1,
                    }
                    assert!(matches!(state_b.dm_fetch_attachment(
                        account_a.clone(), delivery_id.clone(), picture_id.clone(),
                        super::super::super::attachment_safety::ReceivedAttachmentFetchPurpose::Automatic,
                        stale,
                    ).await, Err(DesktopStateError::AttachmentFetchIntentChanged)));
                }
                let preview = |content_id: &str, max_bytes| {
                    state_b.dm_preview_attachment_within(
                        account_a.clone(),
                        delivery_id.clone(),
                        content_id.to_owned(),
                        max_bytes,
                        false,
                    )
                };
                assert!(matches!(
                    preview(&picture_id, 1024).await,
                    Err(DesktopStateError::DmAttachment(
                        DmAttachmentErrorKind::NotDownloaded
                    ))
                ));
                let thumbnail_target = super::super::super::attachment_thumbnails::StoredAttachmentThumbnailTarget::DirectMessage {
                    peer_account_id: account_a.clone(), delivery_id: delivery_id.clone(), content_id: picture_id.clone(),
                };
                assert!(matches!(state_b.attachment_stored_thumbnail(thumbnail_target.clone()).await,
                    Err(DesktopStateError::DmAttachment(DmAttachmentErrorKind::NotDownloaded))));

                for _ in 0..2 {
                    let fetched = state_b
                        .dm_fetch_attachment(
                            account_a.clone(),
                            delivery_id.clone(),
                            picture_id.clone(),
                            super::super::super::attachment_safety::ReceivedAttachmentFetchPurpose::Manual,
                            picture_metadata.clone(),
                        )
                        .await
                        .unwrap();
                    assert!(fetched.fetched);
                }
                assert_eq!(
                    preview(&picture_id, 1024).await.unwrap(),
                    b"not really a picture"
                );
                let safety = json(state_b.attachment_content_safety(thumbnail_target.clone()).await.unwrap());
                assert_eq!(safety["detectedType"], "text");
                assert_eq!(safety["mismatch"], true);
                assert_eq!(safety["previewAllowed"], false);
                assert!(matches!(state_b.dm_preview_attachment(account_a.clone(), delivery_id.clone(),
                    picture_id.clone()).await, Err(DesktopStateError::DmAttachment(DmAttachmentErrorKind::PreviewUnsupported))));
                assert!(state_b.attachment_stored_thumbnail(thumbnail_target).await.unwrap().is_none(),
                    "a downloaded file falsely labelled PNG falls back without raw image IPC");
                assert!(matches!(
                    preview(&picture_id, 4).await,
                    Err(DesktopStateError::DmAttachment(
                        DmAttachmentErrorKind::PreviewTooLarge
                    ))
                ));
                let saved = tempfile::tempdir().unwrap();
                for expected in ["photo.png", "photo (1).png"] {
                    let exported = json(
                        state_b
                            .dm_export_attachment(
                                account_a.clone(),
                                delivery_id.clone(),
                                picture_id.clone(),
                                saved.path().to_path_buf(),
                            )
                            .await
                            .unwrap(),
                    );
                    assert_eq!(exported["fileBytes"], 20);
                    assert_eq!(
                        std::fs::read(saved.path().join(expected)).unwrap(),
                        b"not really a picture"
                    );
                }

                let again = dm_selection(&state_a, &account_b, vec![picture]);
                state_a
                    .dm_send_attachments(account_b.clone(), None, None, again)
                    .await
                    .unwrap();
                let received = conversation_with(&state_b, &account_a, 2).await;
                let resent = received["messages"][0]["attachments"][0]["contentId"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                assert_ne!(resent, picture_id);

                let shared = |kind: &str| {
                    state_b.dm_shared_content(account_a.clone(), kind.to_owned(), None, 10)
                };
                let media = json(shared("media").await.unwrap());
                let media = media["entries"].as_array().unwrap();
                assert_eq!(media.len(), 2);
                assert_eq!(media[0]["item"]["attachment"]["contentId"], resent);
                assert_eq!(media[1]["item"]["attachment"]["state"], "available");
                assert_eq!(media[1]["deliveryId"], delivery_id);
                let files = json(shared("files").await.unwrap());
                assert_eq!(files["entries"][0]["item"]["kind"], "attachment");
                assert_eq!(
                    files["entries"][0]["item"]["attachment"]["contentId"],
                    notes_id
                );
                let links = json(shared("links").await.unwrap());
                assert_eq!(links["entries"][0]["item"]["kind"], "link");
                assert_eq!(
                    links["entries"][0]["item"]["url"],
                    "https://a.example/files"
                );
                assert!(links["nextBeforeSeq"].is_null());
                assert!(matches!(
                    shared("pictures").await,
                    Err(DesktopStateError::DmAttachment(
                        DmAttachmentErrorKind::InvalidInput
                    ))
                ));

                let gif_source = tempfile::tempdir().unwrap();
                let gif_path = gif_source.path().join("animation.gif");
                let gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
                std::fs::write(&gif_path, gif).unwrap();
                let selection = dm_selection(&state_a, &account_b, vec![gif_path]);
                let gif_sent = state_a.dm_send_attachments(account_b.clone(), Some("gif".into()), None, selection).await.unwrap();
                let delivered = conversation_with(&state_b, &account_a, 3).await;
                let gif_id = delivered["messages"][0]["attachments"][0]["contentId"].as_str().unwrap().to_owned();
                let gif_target = super::super::super::attachment_thumbnails::StoredAttachmentThumbnailTarget::DirectMessage {
                    peer_account_id: account_a.clone(), delivery_id: gif_sent.delivery_id.clone(), content_id: gif_id.clone(),
                };
                assert!(matches!(state_b.attachment_stored_image_preview(gif_target.clone()).await,
                    Err(DesktopStateError::DmAttachment(DmAttachmentErrorKind::NotDownloaded))));
                state_b.dm_fetch_attachment(account_a.clone(), gif_sent.delivery_id, gif_id,
                    super::super::super::attachment_safety::ReceivedAttachmentFetchPurpose::Automatic,
                    super::super::super::attachment_safety::ReceivedAttachmentExpectedMetadata {
                        file_name: "animation.gif".into(), media_type: "image/gif".into(), plaintext_bytes: gif.len() as u64,
                    }).await.unwrap();
                let clean_gif = hub_app::clean_image(gif, hub_app::CLEAN_IMAGE_INLINE_EDGE).unwrap().bytes;
                assert_ne!(clean_gif, gif.as_slice(), "the webview never gets the peer's GIF bytes");
                assert_eq!(state_b.attachment_stored_image_preview(gif_target).await.unwrap().unwrap(), clean_gif);

                assert!(state_a.shutdown_network().await.is_clean());
                // The only holder is gone: the file waits for it instead of failing.
                let response = state_b
                    .dm_fetch_attachment(
                        account_a.clone(),
                        delivery_id.clone(),
                        notes_id.clone(),
                        super::super::super::attachment_safety::ReceivedAttachmentFetchPurpose::Manual,
                        notes_metadata.clone(),
                    )
                    .await
                    .unwrap();
                assert!(response.waiting && !response.fetched);
                let page = conversation_with(&state_b, &account_a, 3).await;
                assert_eq!(page["messages"][2]["attachments"][1]["state"], "waiting");

                state_b.block_contact(account_a.clone()).await.unwrap();
                assert!(matches!(
                    state_b
                        .dm_fetch_attachment(account_a.clone(), delivery_id.clone(), notes_id,
                            super::super::super::attachment_safety::ReceivedAttachmentFetchPurpose::Manual,
                            notes_metadata)
                        .await,
                    Err(DesktopStateError::DmAttachment(
                        DmAttachmentErrorKind::ContactUnavailable
                    ))
                ));
                assert!(state_b.shutdown_network().await.is_clean());
            })
            .await
            .expect("DM files between two friends must not hang");
            mailbox.shutdown().await;
        }

        /// A local-only desktop state in `directory`.
        async fn open_state(directory: &tempfile::TempDir) -> DesktopState {
            DesktopState::open_runtime_with_options(
                Some(directory.path()),
                false,
                hub_net::EndpointMode::LocalOnly,
                Default::default(),
            )
            .await
            .unwrap()
        }

        /// A 1 x 1 RGBA PNG, a sticker source.
        const STICKER_PNG: [u8; 70] = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96,
            248, 95, 15, 0, 2, 135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
            96, 130,
        ];

        /// Swarm rank 46: a received DM sticker is fetched without anyone
        /// asking. B's first read of the sticker's bytes fetches it from A and
        /// returns A's exact checked bytes; the checked plaintext joins the
        /// shared sticker store, and the per-message ciphertext is released.
        #[tokio::test]
        async fn a_received_dm_sticker_is_fetched_by_its_first_read() {
            let mailbox = crate::state::mailbox_test_support::Mailbox::new().await;

            tokio::time::timeout(Duration::from_secs(120), async {
                let directory_a = tempfile::tempdir().unwrap();
                let directory_b = tempfile::tempdir().unwrap();
                let state_a = open_state(&directory_a).await;
                let state_b = open_state(&directory_b).await;
                let account_a = account_id(
                    state_a
                        .create_seeded_account_fixture(ACCOUNT_A_MNEMONIC.to_owned())
                        .await
                        .unwrap(),
                );
                state_b
                    .create_seeded_account_fixture(ACCOUNT_B_MNEMONIC.to_owned())
                    .await
                    .unwrap();
                for state in [&state_a, &state_b] {
                    state.initialize_content_storage().await.unwrap();
                    mailbox.configure(state).await;
                    state.start_network().await.unwrap();
                }
                let published_b = state_b.prepare_friend_invite().await.unwrap();
                let AccountSnapshot::Ready(ready_b) = published_b.account else {
                    panic!("account B should be ready");
                };
                let account_b = ready_b.account_id.clone();
                let requested = state_a
                    .request_friend(ready_b.friend_invite.unwrap(), "Account A".to_owned())
                    .await
                    .unwrap();
                assert_eq!(
                    crate::state::mailbox_test_support::wait_pending_request(&state_b).await,
                    requested.request_id
                );
                state_b
                    .accept_contact(requested.request_id.clone())
                    .await
                    .unwrap();
                crate::state::mailbox_test_support::wait_accepted(&state_a).await;

                let imported = json(state_a.expressions_store_sticker(&STICKER_PNG).unwrap());
                let sticker_id = imported["stickerId"].as_str().unwrap().to_owned();
                let canonical = state_a.expressions_sticker_bytes(&sticker_id).unwrap();
                state_a
                    .dm_send_sticker(
                        account_b.clone(),
                        sticker_id.clone(),
                        "wave".to_owned(),
                        None,
                        None,
                    )
                    .await
                    .unwrap();

                let received = conversation_with(&state_b, &account_a, 1).await;
                let message = &received["messages"][0];
                assert_eq!(message["attachments"][0]["state"], "not_downloaded");
                let delivery_id = message["deliveryId"].as_str().unwrap().to_owned();
                let content_id = message["attachments"][0]["contentId"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                assert_eq!(
                    state_b
                        .dm_sticker_bytes(account_a.clone(), delivery_id.clone())
                        .await
                        .unwrap(),
                    canonical
                );
                let after = conversation_with(&state_b, &account_a, 1).await;
                assert_eq!(
                    after["messages"][0]["attachments"][0]["state"], "not_downloaded",
                    "the plaintext lives in the shared sticker store, not as a per-message copy"
                );
                assert_eq!(
                    state_b
                        .dm_sticker_bytes(account_a.clone(), delivery_id.clone())
                        .await
                        .unwrap(),
                    canonical,
                    "the shared sticker reads without a second fetch"
                );
                let export = tempfile::tempdir().unwrap();
                let exported = state_b
                    .dm_export_attachment(
                        account_a.clone(),
                        delivery_id,
                        content_id,
                        export.path().to_path_buf(),
                    )
                    .await
                    .expect("a released sticker still exports from the shared store");
                assert_eq!(std::fs::read(exported.destination).unwrap(), canonical);
                state_b
                    .dm_send_sticker(account_a.clone(), sticker_id, "wave".to_owned(), None, None)
                    .await
                    .expect("a received sticker can be sent again from the shared store");
                for state in [&state_a, &state_b] {
                    assert!(state.shutdown_network().await.is_clean());
                }
            })
            .await
            .expect("a DM sticker between two friends must not hang");
            mailbox.shutdown().await;
        }

        /// A receiver that already has the sticker from an installed pack
        /// renders it without fetching the DM's file: the attachment stays
        /// not downloaded and no provider is asked.
        #[tokio::test]
        async fn a_receiver_with_the_sticker_installed_renders_without_fetching_it() {
            let mailbox = crate::state::mailbox_test_support::Mailbox::new().await;

            tokio::time::timeout(Duration::from_secs(120), async {
                let directory_a = tempfile::tempdir().unwrap();
                let directory_b = tempfile::tempdir().unwrap();
                let state_a = open_state(&directory_a).await;
                let state_b = open_state(&directory_b).await;
                let account_a = account_id(
                    state_a
                        .create_seeded_account_fixture(ACCOUNT_A_MNEMONIC.to_owned())
                        .await
                        .unwrap(),
                );
                state_b
                    .create_seeded_account_fixture(ACCOUNT_B_MNEMONIC.to_owned())
                    .await
                    .unwrap();
                for state in [&state_a, &state_b] {
                    state.initialize_content_storage().await.unwrap();
                    mailbox.configure(state).await;
                    state.start_network().await.unwrap();
                }
                let published_b = state_b.prepare_friend_invite().await.unwrap();
                let AccountSnapshot::Ready(ready_b) = published_b.account else {
                    panic!("account B should be ready");
                };
                let account_b = ready_b.account_id.clone();
                let requested = state_a
                    .request_friend(ready_b.friend_invite.unwrap(), "Account A".to_owned())
                    .await
                    .unwrap();
                assert_eq!(
                    crate::state::mailbox_test_support::wait_pending_request(&state_b).await,
                    requested.request_id
                );
                state_b
                    .accept_contact(requested.request_id.clone())
                    .await
                    .unwrap();
                crate::state::mailbox_test_support::wait_accepted(&state_a).await;

                let imported_a = json(state_a.expressions_store_sticker(&STICKER_PNG).unwrap());
                let sticker_id = imported_a["stickerId"].as_str().unwrap().to_owned();
                let canonical = state_a.expressions_sticker_bytes(&sticker_id).unwrap();
                // B already has the same canonical sticker from a pack.
                let imported_b = json(state_b.expressions_store_sticker(&STICKER_PNG).unwrap());
                assert_eq!(imported_b["stickerId"].as_str().unwrap(), sticker_id);
                state_a
                    .dm_send_sticker(account_b.clone(), sticker_id, "wave".to_owned(), None, None)
                    .await
                    .unwrap();

                let received = conversation_with(&state_b, &account_a, 1).await;
                let message = &received["messages"][0];
                assert_eq!(message["attachments"][0]["state"], "not_downloaded");
                let delivery_id = message["deliveryId"].as_str().unwrap().to_owned();
                assert_eq!(
                    state_b
                        .dm_sticker_bytes(account_a.clone(), delivery_id.clone())
                        .await
                        .unwrap(),
                    canonical
                );
                let after = conversation_with(&state_b, &account_a, 1).await;
                assert_eq!(
                    after["messages"][0]["attachments"][0]["state"], "not_downloaded",
                    "a locally installed sticker is never fetched"
                );
                for state in [&state_a, &state_b] {
                    assert!(state.shutdown_network().await.is_clean());
                }
            })
            .await
            .expect("a DM sticker between two friends must not hang");
            mailbox.shutdown().await;
        }
    }
}
