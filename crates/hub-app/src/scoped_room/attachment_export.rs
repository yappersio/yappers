//! Exports one locally available attachment to a plaintext file (ADR 0055
//! plan slice S23b2, owner decision 21): the local path's other half from
//! [`super::attachment_authoring`] -- decrypts with the channel's
//! epoch-derived key, verifies the identity prefix and the ciphertext's own
//! authentication, and writes only the resulting file bytes to a
//! caller-chosen destination. Nothing here fetches a blob from a peer: an
//! attachment this device does not already hold ciphertext for
//! (`super::projection::ScopedAttachmentState::NotDownloaded`) is out of
//! scope, exactly as authoring never transfers to another device either
//! (ADR 0055 plan slice S23c).
//!
//! # Staging shape, and why not `hub_store::ContentStagingFile`
//!
//! `crate::space_attachment_open`'s own decrypt/verify/publish phases
//! (`export_authorized_space_attachment_inner`, around lines 444-601) never
//! write a destination file directly either: they decrypt into a hidden
//! [`hub_store::ContentStagingFile`] first and only expose it at its final
//! name through that type's own no-replace hard-link publish, so a failure
//! partway through decryption never leaves a partial or corrupt file
//! visible under the destination's own name. This module reuses that exact
//! *shape* -- hidden same-directory staging, then one atomic no-replace
//! hard link -- but not that exact *type*: `ContentStagingFile::publish`
//! independently re-verifies the staged file's own BLAKE3 hash against a
//! [`hub_crypto::VerifiedContent`], which describes a content container's
//! complete, *unstripped* authenticated plaintext (content ID, byte count
//! and hash of identity prefix plus file together). This module's own
//! [`hub_crypto::open_channel_attachment_with_epoch`] already strips that
//! prefix while streaming, so what lands in the staging file is the file's
//! own bytes alone -- there is no `VerifiedContent` describing that shorter
//! byte string to hand it (that type has no public constructor; only the
//! container's own generic decrypt produces one), and staging the
//! unstripped container plaintext just to satisfy that check would mean
//! either exposing the identity prefix at the destination or a second,
//! separate copy-and-strip pass over the file. Using
//! [`tempfile::NamedTempFile`] plus its no-replace `persist_noclobber` gets the
//! same hidden-staging/no-replace-publish shape without that mismatch:
//! [`hub_crypto::open_channel_attachment_with_epoch`] already provides its
//! own complete authentication (AEAD plus the identity-prefix check) before
//! this module ever links the staged file into place, so nothing here
//! forgoes verification -- it is simply provided by a different, already
//! textually-verified function instead of `ContentStagingFile`'s own.
//!
//! # Previewing reads the same plaintext into memory
//!
//! [`ScopedRoomUseCases::preview_scoped_attachment`] (plan slice T4) is the
//! same read with memory in place of the staging file. It resolves the origin
//! and opens the ciphertext through the same steps
//! ([`ScopedRoomUseCases::open_attachment`]) and decrypts with the same
//! [`hub_crypto::open_channel_attachment_with_epoch`], so a preview stands on
//! exactly the authentication an export does. What it drops is the staging
//! and the publish: no file is written, and the bytes are returned only once
//! that call has returned `Ok`. A peer's attachment may be any size, so the
//! caller's cap is enforced by the writer ([`CappedBuffer`]) while the file
//! streams past, not checked on a result already held whole.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use hub_core::{
    channel_object::ChannelObjectCommitment,
    channel_publication::{ChannelObjectPublication, decode_scoped_channel_publication},
    content::ContentDescriptorBinding,
    ids::{RoomChannelId, RoomId, RoomOperationId},
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle};
use hub_net::{CiphertextBlobReader, FilesystemBlobStore};
use tokio_util::io::SyncIoBridge;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, index};
use crate::content_finalize::supervisor::BlockingContentTask;

/// Result of [`ScopedRoomUseCases::export_scoped_attachment`]: `destination`
/// is always exactly the path passed in (never renamed or suffixed), and
/// `file_bytes` is the plain file's own size -- see
/// [`hub_crypto::VerifiedChannelAttachment::file_bytes`]'s own doc comment
/// for why this, not the attachment's wire-level `plaintext_bytes`, is the
/// number a UI should show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentExportOutcome {
    pub destination: PathBuf,
    pub file_bytes: u64,
}

/// A bounded prefix and the actual file count, returned only after complete
/// authentication against the immutable admitted attachment origin.
pub struct ScopedAttachmentInspection {
    pub prefix: Vec<u8>,
    pub file_bytes: u64,
}

/// One attachment origin resolved fresh from durable state and ready to
/// decrypt, as [`ScopedRoomUseCases::open_attachment`] hands it to the export
/// and to the preview alike.
struct OpenedAttachment {
    epoch_key: Arc<ChannelEpochKey>,
    commitment: ChannelObjectCommitment,
    /// The stored ciphertext, read through a blocking bridge for the decrypt
    /// worker.
    ciphertext: SyncIoBridge<CiphertextBlobReader>,
    /// The stored blob's size in bytes, which the plaintext never exceeds.
    ciphertext_size: u64,
}

impl ScopedRoomUseCases {
    /// Exports `origin_operation_id`'s attachment -- an admitted
    /// `ATTACHMENT` origin in `channel_id`, referenced by some message this
    /// device has already projected
    /// (`super::projection::ScopedAttachmentState::Available`) -- to
    /// `destination`.
    ///
    /// Resolves the origin's own full [`hub_core::channel_object::ChannelObjectCommitment`]
    /// fresh from durable state (never trusting a caller-supplied one),
    /// decrypts it with the key derived from the epoch its publication
    /// binds (ADR 0055 plan slice S32) exactly as
    /// [`super::projection::ScopedRoomUseCases::messages`] resolves a
    /// message's own text, and streams the verified file bytes straight to
    /// hidden same-directory staging next to `destination`, publishing them
    /// there only once [`hub_crypto::open_channel_attachment_with_epoch`]
    /// has fully authenticated the ciphertext and confirmed its identity
    /// prefix (see this module's own "Staging shape" doc for exactly what
    /// that publish step does and does not reuse from the legacy export
    /// path). Fails with [`ScopedRoomError::AttachmentOriginNotFound`] if
    /// this device's content index holds no `ATTACHMENT` origin
    /// `origin_operation_id` with effect in `channel_id` -- the same
    /// "resolve against local state before doing any work" discipline every
    /// other lookup-by-id method in this crate already follows.
    pub async fn export_scoped_attachment(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        destination: &Path,
    ) -> Result<ScopedAttachmentExportOutcome, ScopedRoomError> {
        self.export_scoped_attachment_with_protection(
            device,
            blobs,
            room_id,
            channel_id,
            origin_operation_id,
            destination,
            Box::new(|_, _| Ok(())),
        )
        .await
    }

    /// Protects authenticated staging before publication; a failed policy
    /// check drops it without exposing or replacing the intended destination.
    #[allow(clippy::too_many_arguments)]
    pub async fn export_scoped_attachment_with_protection(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        destination: &Path,
        protect: crate::AttachmentExportProtection,
    ) -> Result<ScopedAttachmentExportOutcome, ScopedRoomError> {
        let destination_parent =
            destination
                .parent()
                .ok_or(ScopedRoomError::AttachmentExportDestinationInvalid {
                    destination: destination.to_path_buf(),
                })?;

        let OpenedAttachment {
            epoch_key,
            commitment,
            ciphertext,
            ..
        } = self
            .open_attachment(device, blobs, room_id, channel_id, origin_operation_id)
            .await?;

        let destination_parent = destination_parent.to_path_buf();
        let destination = destination.to_path_buf();
        let task_destination = destination.clone();
        let task: BlockingContentTask<u64, ScopedRoomError> =
            BlockingContentTask::spawn(move |cancelled| {
                decrypt_and_publish_attachment(
                    &epoch_key,
                    &commitment,
                    ciphertext,
                    &destination_parent,
                    &task_destination,
                    protect,
                    &cancelled,
                )
            });
        let file_bytes = task.wait().await.map_err(ScopedRoomError::from)??;

        Ok(ScopedAttachmentExportOutcome {
            destination,
            file_bytes,
        })
    }

    /// Authenticates the full container without retaining more than 64 KiB.
    pub async fn inspect_scoped_attachment_prefix(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    ) -> Result<ScopedAttachmentInspection, ScopedRoomError> {
        let OpenedAttachment {
            epoch_key,
            commitment,
            mut ciphertext,
            ..
        } = self
            .open_attachment(device, blobs, room_id, channel_id, origin_operation_id)
            .await?;
        let task: BlockingContentTask<ScopedAttachmentInspection, ScopedRoomError> =
            BlockingContentTask::spawn(move |cancelled| {
                let mut sink = crate::attachment_safety::AttachmentPrefixSink::new(cancelled);
                let verified = hub_crypto::open_channel_attachment_with_epoch(
                    &epoch_key,
                    &commitment,
                    &mut ciphertext,
                    &mut sink,
                )?;
                Ok(ScopedAttachmentInspection {
                    prefix: sink.bytes,
                    file_bytes: verified.file_bytes(),
                })
            });
        task.wait().await.map_err(ScopedRoomError::from)?
    }

    /// Reads `origin_operation_id`'s attachment -- an admitted `ATTACHMENT`
    /// origin in `channel_id` -- into memory for an in-app preview (plan
    /// slice T4), without writing any file. Resolves, opens and decrypts
    /// exactly as [`Self::export_scoped_attachment`] does (see this module's
    /// own "Previewing" doc), so the same
    /// [`ScopedRoomError::AttachmentOriginNotFound`] and key and blob faults
    /// apply; it differs only in where the verified file bytes go.
    ///
    /// Fails with [`ScopedRoomError::AttachmentPreviewTooLarge`] as soon as
    /// the plaintext passes `max_bytes`: it holds no more than `max_bytes`,
    /// stops decrypting there, and returns nothing of the file. An
    /// attachment of exactly `max_bytes` still previews.
    pub async fn preview_scoped_attachment(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        max_bytes: u64,
    ) -> Result<Vec<u8>, ScopedRoomError> {
        let OpenedAttachment {
            epoch_key,
            commitment,
            ciphertext,
            ciphertext_size,
        } = self
            .open_attachment(device, blobs, room_id, channel_id, origin_operation_id)
            .await?;

        // The plaintext is never longer than the ciphertext, so this sizes the
        // buffer for the whole file at once without ever reserving past the
        // cap.
        let capacity = usize::try_from(ciphertext_size.min(max_bytes)).unwrap_or_default();
        let task: BlockingContentTask<Vec<u8>, ScopedRoomError> =
            BlockingContentTask::spawn(move |_cancelled| {
                decrypt_attachment_to_memory(
                    &epoch_key,
                    &commitment,
                    ciphertext,
                    capacity,
                    max_bytes,
                    origin_operation_id,
                )
            });
        task.wait().await.map_err(ScopedRoomError::from)?
    }

    /// The resolving half of the export and the preview: `origin_operation_id`
    /// must be an admitted `ATTACHMENT` origin with effect in `channel_id`,
    /// else [`ScopedRoomError::AttachmentOriginNotFound`]. Its commitment
    /// comes from the origin's own signed publication, its key from the epoch
    /// that publication binds, and its ciphertext from `blobs` -- all fresh
    /// from durable state, nothing supplied by the caller.
    async fn open_attachment(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    ) -> Result<OpenedAttachment, ScopedRoomError> {
        let publication =
            self.resolve_attachment_origin_publication(room_id, channel_id, origin_operation_id)?;
        let commitment = publication.commitment;

        let epoch_id = publication.epoch_id;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;
        let (stored, reader) = blobs
            .open_verified_ciphertext(commitment.binding.ciphertext_blob_hash)
            .await?;
        crate::content_resource_policy::note_content_use(
            &self.app,
            commitment.binding.ciphertext_blob_hash,
        );
        Ok(OpenedAttachment {
            epoch_key,
            commitment,
            ciphertext: SyncIoBridge::new(reader),
            ciphertext_size: stored.ciphertext_size,
        })
    }

    /// Callers first authorize the current message reference. This point
    /// lookup resolves its admitted immutable origin without opening a blob.
    pub fn scoped_attachment_origin_binding(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    ) -> Result<ContentDescriptorBinding, ScopedRoomError> {
        Ok(self
            .resolve_attachment_origin_publication(room_id, channel_id, origin_operation_id)?
            .commitment
            .binding)
    }

    fn resolve_attachment_origin_publication(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
    ) -> Result<ChannelObjectPublication, ScopedRoomError> {
        // ADR 0055 plan slice S46f: one point read of the origin's content
        // row, never a fold of the channel's content.
        let store = self.app.store();
        let origin = index::indexed_attachment(store, origin_operation_id)?
            .filter(|origin| origin.channel_id == channel_id)
            .ok_or(ScopedRoomError::AttachmentOriginNotFound {
                room_id,
                channel_id,
                origin_operation_id,
            })?;
        let writer = authoring::writer_scope(
            room_id,
            channel_id,
            origin.account_id,
            origin.membership_operation_id,
        );
        let operation = authoring::find_scope_operation(store, writer, origin_operation_id)?
            .ok_or(ScopedRoomError::AttachmentOriginNotFound {
                room_id,
                channel_id,
                origin_operation_id,
            })?;
        decode_scoped_channel_publication(&operation).map_err(ScopedRoomError::from)
    }
}

/// Runs entirely on a blocking thread (see this module's own "Staging
/// shape" doc, and `attachment_authoring`'s own "Blocking work off the
/// executor" doc for why): decrypts `bridge` into a fresh
/// [`tempfile::NamedTempFile`] staged in `destination_parent`, then --
/// solely once that call has returned `Ok`, meaning the ciphertext
/// authenticated and its identity prefix matched -- moves the staged file
/// into place at `destination` with
/// [`tempfile::NamedTempFile::persist_noclobber`], a same-directory rename
/// that fails rather than silently overwriting if `destination` already
/// exists and needs no hard-link support (exFAT and FAT32 have none). On
/// failure the staging file is dropped and nothing was ever exposed under
/// the destination's own name.
fn decrypt_and_publish_attachment(
    epoch_key: &ChannelEpochKey,
    commitment: &ChannelObjectCommitment,
    mut bridge: SyncIoBridge<CiphertextBlobReader>,
    destination_parent: &Path,
    destination: &Path,
    protect: crate::AttachmentExportProtection,
    cancelled: &AtomicBool,
) -> Result<u64, ScopedRoomError> {
    let mut staging = tempfile::NamedTempFile::new_in(destination_parent)?;
    let verified = hub_crypto::open_channel_attachment_with_epoch(
        epoch_key,
        commitment,
        &mut bridge,
        staging.as_file_mut(),
    )?;
    // A no-replace rename in the same directory (MoveFileExW without
    // REPLACE_EXISTING on Windows, renamex_np/renameat2 NOREPLACE elsewhere),
    // not a hard link: exFAT and FAT32 -- USB sticks and external disks the
    // folder picker reaches -- have no hard links, so every save there failed.
    crate::attachment_safety::publish_attachment(staging, destination, protect, cancelled)?;
    Ok(verified.file_bytes())
}

/// Runs entirely on a blocking thread, like
/// [`decrypt_and_publish_attachment`]: decrypts `bridge` into a
/// [`CappedBuffer`] of at most `max_bytes` (allocated `capacity` bytes up
/// front) and returns its bytes solely once
/// [`hub_crypto::open_channel_attachment_with_epoch`] has returned `Ok`,
/// meaning the ciphertext authenticated and its identity prefix matched. That
/// call forwards file bytes to its writer as they stream past, before the
/// trailing checks can finish, so on any error the buffer is dropped
/// unread. A read the cap stopped is
/// [`ScopedRoomError::AttachmentPreviewTooLarge`]; the buffer's own flag
/// tells it from a genuine fault, since the crypto layer wraps both in the
/// same I/O error.
fn decrypt_attachment_to_memory(
    epoch_key: &ChannelEpochKey,
    commitment: &ChannelObjectCommitment,
    mut bridge: SyncIoBridge<CiphertextBlobReader>,
    capacity: usize,
    max_bytes: u64,
    origin_operation_id: RoomOperationId,
) -> Result<Vec<u8>, ScopedRoomError> {
    let mut buffer = CappedBuffer {
        bytes: Vec::with_capacity(capacity),
        limit: max_bytes,
        exceeded: false,
    };
    let opened = hub_crypto::open_channel_attachment_with_epoch(
        epoch_key,
        commitment,
        &mut bridge,
        &mut buffer,
    );
    if buffer.exceeded {
        return Err(ScopedRoomError::AttachmentPreviewTooLarge {
            origin_operation_id,
            max_bytes,
        });
    }
    opened?;
    Ok(buffer.bytes)
}

/// A [`Write`] into memory that takes at most `limit` bytes. The write that
/// would pass the limit takes nothing, fails, and sets `exceeded`, so a caller
/// can tell a full buffer from a genuine I/O fault.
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
            return Err(io::Error::other("attachment preview limit reached"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
