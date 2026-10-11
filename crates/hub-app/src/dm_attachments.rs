//! Files in direct messages (test round 1, T29h): staging the files a DM
//! carries before it is sent, fetching one a friend sent, and reading one
//! this device holds -- into memory for the viewer, or to a file the user
//! picks.
//!
//! # The DM is the authority
//!
//! A DM that carries files is one friend packet, a canonical
//! [`hub_core::direct_message::DirectMessageAttachments`]: its caption and,
//! per file, the encrypted container's identity (content id, ciphertext hash
//! and size), the key that opens it, the file's name, media type and size,
//! and the sender's device that holds it. Both ends archive that whole body
//! sealed to their own device (`hub_store`'s message archive), so a file is
//! always resolved from the archived DM itself, by its delivery id and
//! content id -- never from a caller or a peer. A fetch verifies the
//! downloaded ciphertext against the archived hash and size alone, and a read
//! checks that the container it opens is the one the DM names, of the size
//! it claims.
//!
//! # Sending and serving
//!
//! [`stage_direct_message_attachments`] encrypts each file into its own
//! container under a fresh random key, imports the ciphertext into the
//! account's blob store and pins it with an outgoing content pin
//! (`hub_store::ContentPinReason::OutgoingTransfer`), before the DM is framed
//! (`crate::MessageHistoryUseCases::direct_message_with_attachments`) and
//! queued like any DM. That pin is what the content server
//! (`crate::content_serve`) serves directly: a GET for the exact hash, from a
//! device that learned it from the DM. The sender's device keeps serving its
//! files for as long as it keeps them, whatever the contribution settings
//! say. A recipient's copy (`ReceivedCopy`) is never served; it counts toward
//! the contribution settings' limits, which may release it (test round 1,
//! T38: `crate::enforce_content_custody`), and a later fetch brings it back.
//!
//! # Offline peers
//!
//! The DM itself travels like text: directly when the recipient is online,
//! else through the recipient's mailbox, and the delivery runtime retries
//! until one of the two takes it. The recipient archives it whenever it
//! arrives, and sees its files as not downloaded. A file's ciphertext never
//! goes through the mailbox: [`fetch_direct_message_attachment`] dials the
//! sender's device that holds it, so a fetch while that device is offline
//! fails as [`DirectMessageAttachmentFetchError::ProviderUnreachable`] and
//! succeeds on a later try once both are online. A fetch cut off half way
//! resumes where it stopped, since the blob store keeps what arrived.
//!
//! # Refusals
//!
//! A fetch is refused while the sender is no accepted contact -- unfriended
//! or blocked -- checked before the transfer starts and again before the
//! downloaded copy is kept, so a block during a transfer discards it. The
//! sender's device must still be one of its account's active devices.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

use hub_core::time::unix_now_ms_saturating as system_now_ms;
use hub_core::{
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS, DirectMessageAttachment, DirectMessageContentKey,
    },
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId},
    wire::ContentType,
};
use hub_crypto::{
    ContentKey, DeviceKeyBundle, LocalMessageDirection, VerifiedContent,
    decrypt_content_container_to_staging_cancellable,
};
use hub_net::{
    BlobStoreError, CiphertextBlobReader, ContentPin, EndpointHintError, FilesystemBlobStore,
    IrohEndpoint, IrohEndpointAddr, SpaceBlobFetchPreparation, endpoint_addr_from_device_route,
};
use hub_store::{ContentPinOwnerId, ContentPinReason, ContentPinReference, ContentPinStoreError};
use tokio_util::io::SyncIoBridge;
use zeroize::Zeroizing;

use crate::{
    AttachmentFetchIntent, AttachmentFetchIntentError, AttachmentFetchMetadata,
    AttachmentFetchPhase, ContentContactError, ContentPreparationError, ConversationAttachment,
    HubApp, MessageHistoryError, StateInvalidationScope,
    attachment_fetch_deadline::{PERSIST_DEADLINE, PLAN_DEADLINE, transfer_deadline, within},
    content_blocking::BlockingContentTask,
    content_contact::require_accepted_contact,
    content_prepare::{StagedEncryptedContent, stage_encrypted_content},
    message_history::{conversation_attachment, open_archived},
    scoped_attachment_fetch::ScopedAttachmentFetchGuards,
};

/// How long a fetch waits to reach the sender's device before it reports it
/// unreachable.
const PROVIDER_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

const PIN_OWNER_CONTEXT: &str = "hub.dm-attachment-pin-owner.v1";

/// One file a DM is about to carry: the picked file, its name, and the media
/// type it claims.
#[derive(Clone, Debug)]
pub struct DirectMessageOutgoingAttachment {
    pub source_path: PathBuf,
    pub file_name: ContentFileName,
    pub media_type: ContentType,
}

/// A successful [`fetch_direct_message_attachment`]: the ciphertext this
/// device now holds, and the friend whose device served it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectMessageAttachmentFetchOutcome {
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub peer_account_id: AccountId,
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
    #[error("the export destination has no parent directory")]
    ExportDestinationInvalid,
    #[error(transparent)]
    History(#[from] MessageHistoryError),
    #[error(transparent)]
    Preparation(#[from] ContentPreparationError),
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
    /// This device sent the file but holds no copy of it any more.
    #[error("this device sent the file but no longer holds it")]
    OwnCopyMissing,
    /// No route to the sender is known.
    #[error("the sender's route is unknown")]
    ProviderUnknown,
    /// The sender's device that holds the file is no longer one of its
    /// account's active devices.
    #[error("the sender's device that holds the file is no longer active")]
    ProviderDeviceGone,
    /// The sender's device could not be reached: offline, or not answering
    /// within 15 seconds.
    #[error("the sender's device cannot be reached")]
    ProviderUnreachable,
    /// The sender's device runs a build that does not speak the file
    /// protocol (D7, `PeerLacksProtocol`): it needs to update.
    #[error("the sender's device needs to update to provide the file")]
    ProviderNeedsUpdate,
    /// The sender's device was reached, but the transfer failed: refused
    /// (the sender no longer holds the file) or cut off.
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
/// peer is no accepted contact. A failure part way releases what was already
/// staged; a DM that is then never sent should be released the same way
/// ([`release_direct_message_attachments`]).
#[allow(clippy::too_many_arguments)]
pub async fn stage_direct_message_attachments(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account_id: AccountId,
    files: Vec<DirectMessageOutgoingAttachment>,
    temporary_directory: &Path,
    now_ms: u64,
) -> Result<Vec<DirectMessageAttachment>, DirectMessageAttachmentError> {
    if files.is_empty() || files.len() > DIRECT_MESSAGE_ATTACHMENTS {
        return Err(DirectMessageAttachmentError::InvalidSelection);
    }
    require_contact(app, local_account, peer_account_id)?;
    let mut staged = Vec::with_capacity(files.len());
    for file in files {
        match stage_one(app, blobs, device, file, temporary_directory, now_ms).await {
            Ok(attachment) => staged.push(attachment),
            Err(error) => {
                release_direct_message_attachments(app, &staged, now_ms);
                return Err(error);
            }
        }
    }
    Ok(staged)
}

async fn stage_one(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    device: &DeviceKeyBundle,
    file: DirectMessageOutgoingAttachment,
    temporary_directory: &Path,
    now_ms: u64,
) -> Result<DirectMessageAttachment, DirectMessageAttachmentError> {
    let StagedEncryptedContent {
        temporary,
        encrypted,
        plaintext_bytes,
    } = stage_encrypted_content(&file.source_path, temporary_directory).await?;
    let content_id = encrypted.content_id();
    // The import and its durable pin record land together under the blob
    // barrier, so reconciliation never sees the pin alone.
    let _blob_operation = app.acquire_physical_blob_operation().await;
    let stored = blobs
        .import_pinned_ciphertext(temporary.path(), content_id)
        .await?;
    let pin = ContentPin {
        content_id,
        hash: stored.hash,
    };
    if stored.ciphertext_size != encrypted.ciphertext_bytes {
        let _ = blobs.remove_content_pin_if_hash(pin).await;
        return Err(DirectMessageAttachmentError::CiphertextSizeMismatch);
    }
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
    let key = encrypted.content_key().to_secret_bytes();
    Ok(DirectMessageAttachment {
        content_id,
        ciphertext_blob_hash: stored.hash,
        ciphertext_bytes: stored.ciphertext_size,
        plaintext_bytes,
        content_key: DirectMessageContentKey::from_bytes(*key),
        file_name: file.file_name,
        media_type: file.media_type,
        provider_device_id: device.device_id(),
        provider_device_generation: device.generation(),
    })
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
    for attachment in attachments {
        let Ok(Some(record)) = app.store().content_pins().get(attachment.content_id) else {
            continue;
        };
        let owner_id = pin_owner(LocalMessageDirection::Outgoing, attachment.content_id);
        if let Some(reference) = record
            .references
            .iter()
            .find(|reference| reference.owner_id == owner_id)
        {
            let _ = app.store().content_pins().remove_reference(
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
    record.hash == attachment.ciphertext_blob_hash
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

/// Downloads one file of a DM this device received (see this module's doc):
/// `content_id` of the DM archived under `delivery_id` in the conversation
/// with `peer_account_id`, from the sender's device that holds it. `pub(crate)`
/// because only `crate::AccountAttachmentFetcher::fetch_direct_message_attachment`
/// shares `guards` -- one fetch per content id at a time -- across every
/// fetch the account runs.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn fetch_direct_message_attachment(
    app: &HubApp,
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
    let resolved = resolve_attachment(
        app,
        device,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )?;
    validate_fetch_attachment(app, local_account, peer_account_id, &resolved, intent)?;
    require_fetch_local_device(
        app,
        device,
        local_account,
        hub_core::ids::IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
    )?;
    let attachment = resolved.attachment;
    if direct_message_attachment_is_local(app, &attachment) {
        return Err(DirectMessageAttachmentFetchError::AlreadyAvailable);
    }
    let _guard = guards.acquire(content_id).await;
    // Archive retention/clearing or current contact authority may have changed
    // while another fetch held the real per-content guard.
    let resolved = resolve_attachment(
        app,
        device,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
    )?;
    validate_fetch_attachment(app, local_account, peer_account_id, &resolved, intent)?;
    let attachment = resolved.attachment;
    if direct_message_attachment_is_local(app, &attachment) {
        return Err(DirectMessageAttachmentFetchError::AlreadyAvailable);
    }
    require_fetch_local_device(
        app,
        device,
        local_account,
        hub_core::ids::IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
    )?;
    let provider = provider_address(
        app,
        local_account,
        peer_account_id,
        &attachment,
        system_now_ms(),
    )?;
    let prepared = within(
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
    .await?;
    let verified = match prepared {
        SpaceBlobFetchPreparation::Local(verified) => verified,
        SpaceBlobFetchPreparation::Remote(prepared) => {
            let connection = tokio::time::timeout(
                PROVIDER_CONNECT_TIMEOUT,
                hub_net::connect_alpn(endpoint, provider.clone(), iroh_blobs::ALPN),
            )
            .await
            .map_err(|_| DirectMessageAttachmentFetchError::ProviderUnreachable)?
            .map_err(|error| match error {
                hub_net::AlpnConnectError::PeerLacksProtocol(_) => {
                    DirectMessageAttachmentFetchError::ProviderNeedsUpdate
                }
                hub_net::AlpnConnectError::Connect(_) => {
                    DirectMessageAttachmentFetchError::ProviderUnreachable
                }
            })?;
            within(
                AttachmentFetchPhase::Transfer,
                transfer_deadline(attachment.ciphertext_bytes),
                async {
                    blobs
                        .execute_space_blob_fetch(connection, prepared)
                        .await
                        .map_err(DirectMessageAttachmentFetchError::Transfer)
                },
                DirectMessageAttachmentFetchError::Stalled,
            )
            .await?
        }
    };
    // Re-resolve after all transport waits; no changed archive, provider, block,
    // known loss or local device can acquire the downloaded-copy reference.
    revalidate_fetch_before_keep(
        app,
        device,
        local_account,
        peer_account_id,
        delivery_id,
        content_id,
        intent,
        &attachment,
        &provider,
        hub_core::ids::IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
    )?;
    let now_ms = system_now_ms();
    // Persist: a cancelled persist is a crash before its commit, which leaves at
    // most an orphan pin the reconciliation reclaims.
    let persist = async {
        let _blob_operation = app.acquire_physical_blob_operation().await;
        revalidate_fetch_before_keep(
            app,
            device,
            local_account,
            peer_account_id,
            delivery_id,
            content_id,
            intent,
            &attachment,
            &provider,
            hub_core::ids::IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
        )?;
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
                delivery_id,
                content_id,
                intent,
                &attachment,
                &provider,
                hub_core::ids::IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
            )
            .and_then(|()| {
                app.store()
                    .content_pins()
                    .add_reference(
                        content_id,
                        attachment.ciphertext_blob_hash,
                        attachment.ciphertext_bytes,
                        pin_reference(LocalMessageDirection::Incoming, content_id, now_ms),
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
    })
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
    if resolved.direction == LocalMessageDirection::Outgoing
        && !direct_message_attachment_is_local(app, attachment)
    {
        return Err(DirectMessageAttachmentFetchError::OwnCopyMissing);
    }
    if !direct_message_attachment_is_local(app, attachment) {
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

/// Retains at most 64 KiB while authenticating the complete local container.
#[allow(clippy::too_many_arguments)]
pub async fn inspect_direct_message_attachment_prefix(
    app: &HubApp,
    device: &DeviceKeyBundle,
    blobs: &FilesystemBlobStore,
    local_account: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    content_id: ContentId,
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
    let task: BlockingContentTask<Vec<u8>, DirectMessageAttachmentError> =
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
            Ok(sink.bytes)
        });
    task.wait().await?
}

/// One file resolved from its archived DM.
struct ResolvedAttachment {
    direction: LocalMessageDirection,
    attachment: DirectMessageAttachment,
}

/// One file this device holds, resolved and ready to decrypt.
struct OpenedAttachment {
    attachment: DirectMessageAttachment,
    ciphertext: SyncIoBridge<CiphertextBlobReader>,
}

fn resolve_attachment(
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

/// Where the sender's device that holds `attachment` answers: its endpoint
/// from the peer's current manifest, with the freshest signed route this
/// device holds for it when one has not expired.
fn provider_address(
    app: &HubApp,
    local_account: AccountId,
    peer_account_id: AccountId,
    attachment: &DirectMessageAttachment,
    now_ms: u64,
) -> Result<IrohEndpointAddr, DirectMessageAttachmentFetchError> {
    let peer = app
        .store()
        .hub_cards()
        .current(peer_account_id)?
        .ok_or(DirectMessageAttachmentFetchError::ProviderUnknown)?;
    let is_provider = |device_id, device_generation| {
        device_id == attachment.provider_device_id
            && device_generation == attachment.provider_device_generation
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
    if peer.manifest_id() != current.manifest_id || current.id_body.account_id != peer_account_id {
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

// All arguments are the captured DM/fetch binding, not a caller-created permit.
#[allow(clippy::too_many_arguments)]
fn revalidate_fetch_before_keep(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local: AccountId,
    peer: AccountId,
    delivery: DeliveryId,
    content: ContentId,
    intent: &AttachmentFetchIntent,
    captured: &DirectMessageAttachment,
    provider: &IrohEndpointAddr,
    endpoint: hub_core::ids::IrohEndpointId,
) -> Result<(), DirectMessageAttachmentFetchError> {
    require_fetch_local_device(app, device, local, endpoint)?;
    let fresh = resolve_attachment(app, device, local, peer, delivery, content)?;
    validate_fetch_attachment(app, local, peer, &fresh, intent)?;
    if fresh.direction != LocalMessageDirection::Incoming || fresh.attachment != *captured {
        return Err(AttachmentFetchIntentError::ReferenceMismatch.into());
    }
    let current = provider_address(app, local, peer, &fresh.attachment, system_now_ms())?;
    if current.id != provider.id {
        return Err(DirectMessageAttachmentFetchError::ProviderDeviceGone);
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

/// The pin one DM file holds on this device: the sender's copy
/// (`OutgoingTransfer`, which the content server serves) or a recipient's
/// download (`ReceivedCopy`), kept until released.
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
    let mut material = [0_u8; 1 + ContentId::BYTE_LEN];
    material[0] = match direction {
        LocalMessageDirection::Incoming => 1,
        LocalMessageDirection::Outgoing => 2,
    };
    material[1..].copy_from_slice(content_id.as_bytes());
    let owner = blake3::derive_key(PIN_OWNER_CONTEXT, &material);
    let mut owner_id = [0_u8; 16];
    owner_id.copy_from_slice(&owner[..16]);
    ContentPinOwnerId::from_bytes(owner_id)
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
}

#[cfg(test)]
#[path = "dm_attachments/fetch_authority_tests.rs"]
mod fetch_authority_tests;
