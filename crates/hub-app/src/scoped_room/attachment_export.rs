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
//! [`tempfile::NamedTempFile`] plus [`std::fs::hard_link`] directly gets the
//! same hidden-staging/no-replace-publish shape without that mismatch:
//! [`hub_crypto::open_channel_attachment_with_epoch`] already provides its
//! own complete authentication (AEAD plus the identity-prefix check) before
//! this module ever links the staged file into place, so nothing here
//! forgoes verification -- it is simply provided by a different, already
//! textually-verified function instead of `ContentStagingFile`'s own.

use std::path::{Path, PathBuf};

use hub_core::{
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_object::ChannelObjectCommitment,
    channel_publication::decode_scoped_channel_publication,
    ids::{RoomChannelId, RoomId, RoomOperationId},
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle};
use hub_net::{CiphertextBlobReader, FilesystemBlobStore};
use tokio_util::io::SyncIoBridge;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring};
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

impl ScopedRoomUseCases {
    /// Exports `origin_operation_id`'s attachment -- an admitted
    /// `ATTACHMENT` origin in `channel_id`, referenced by some message this
    /// device has already projected
    /// (`super::projection::ScopedAttachmentState::Available`) -- to
    /// `destination`.
    ///
    /// Resolves the origin's own full [`hub_core::channel_object::ChannelObjectCommitment`]
    /// fresh from durable state (never trusting a caller-supplied one),
    /// decrypts it with the channel's current epoch-derived key exactly as
    /// [`super::projection::ScopedRoomUseCases::messages`] resolves a
    /// message's own text, and streams the verified file bytes straight to
    /// hidden same-directory staging next to `destination`, publishing them
    /// there only once [`hub_crypto::open_channel_attachment_with_epoch`]
    /// has fully authenticated the ciphertext and confirmed its identity
    /// prefix (see this module's own "Staging shape" doc for exactly what
    /// that publish step does and does not reuse from the legacy export
    /// path). Fails with [`ScopedRoomError::AttachmentOriginNotFound`] if
    /// this device has not admitted `origin_operation_id` as an
    /// `ATTACHMENT` origin in `channel_id` at all -- the same "resolve
    /// against local state before doing any work" discipline every other
    /// lookup-by-id method in this crate already follows.
    pub async fn export_scoped_attachment(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        origin_operation_id: RoomOperationId,
        destination: &Path,
    ) -> Result<ScopedAttachmentExportOutcome, ScopedRoomError> {
        let destination_parent =
            destination
                .parent()
                .ok_or(ScopedRoomError::AttachmentExportDestinationInvalid {
                    destination: destination.to_path_buf(),
                })?;

        let store = self.app.store();
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let mut scopes = vec![space, channel];
        scopes.extend(authoring::channel_writer_scopes(
            &self.app, room_id, channel_id,
        )?);
        let state = authoring::fetch_state(&self.app, room_id, &scopes)?;

        let origin = state
            .attachment_origin(origin_operation_id)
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
            origin.writer_grant_operation_id,
        );
        let operation = authoring::find_scope_operation(store, writer, origin_operation_id)?
            .ok_or(ScopedRoomError::AttachmentOriginNotFound {
                room_id,
                channel_id,
                origin_operation_id,
            })?;
        let publication = decode_scoped_channel_publication(&operation)?;
        let commitment = publication.commitment;

        let epoch =
            state
                .channel_key_epoch(channel_id)
                .ok_or(ScopedRoomError::NoChannelKeyEpoch {
                    room_id,
                    channel_id,
                })?;
        let epoch_id = derive_channel_key_epoch_id(&epoch.epoch_id_body)?;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;

        let (_stored, reader) = blobs
            .open_verified_ciphertext(commitment.binding.ciphertext_blob_hash)
            .await?;
        let bridge = SyncIoBridge::new(reader);

        let destination_parent = destination_parent.to_path_buf();
        let destination = destination.to_path_buf();
        let task_destination = destination.clone();
        let task: BlockingContentTask<u64, ScopedRoomError> =
            BlockingContentTask::spawn(move |_cancelled| {
                decrypt_and_publish_attachment(
                    &epoch_key,
                    &commitment,
                    bridge,
                    &destination_parent,
                    &task_destination,
                )
            });
        let file_bytes = task.wait().await.map_err(ScopedRoomError::from)??;

        Ok(ScopedAttachmentExportOutcome {
            destination,
            file_bytes,
        })
    }
}

/// Runs entirely on a blocking thread (see this module's own "Staging
/// shape" doc, and `attachment_authoring`'s own "Blocking work off the
/// executor" doc for why): decrypts `bridge` into a fresh
/// [`tempfile::NamedTempFile`] staged in `destination_parent`, then --
/// solely once that call has returned `Ok`, meaning the ciphertext
/// authenticated and its identity prefix matched -- links the staged file
/// into place at `destination` with [`std::fs::hard_link`], which fails
/// rather than silently overwriting if `destination` already exists. The
/// hidden staging name is discarded either way once this returns: on
/// success `destination` already holds its own independent link to the
/// same data, and on failure nothing was ever exposed under the
/// destination's own name.
fn decrypt_and_publish_attachment(
    epoch_key: &ChannelEpochKey,
    commitment: &ChannelObjectCommitment,
    mut bridge: SyncIoBridge<CiphertextBlobReader>,
    destination_parent: &Path,
    destination: &Path,
) -> Result<u64, ScopedRoomError> {
    let mut staging = tempfile::NamedTempFile::new_in(destination_parent)?;
    let verified = hub_crypto::open_channel_attachment_with_epoch(
        epoch_key,
        commitment,
        &mut bridge,
        staging.as_file_mut(),
    )?;
    staging.as_file().sync_all()?;
    std::fs::hard_link(staging.path(), destination)?;
    Ok(verified.file_bytes())
}
