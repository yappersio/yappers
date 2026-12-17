//! Read-only, target-bound thumbnails for picked or downloaded DM and Space files.
//! A preview never acquires, consumes or prunes its selection.

use hub_core::sync::LockExt;
use std::{fs::File, io::Read};

use hub_app::{ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES, AttachmentThumbnail, attachment_thumbnail};
use serde::Deserialize;
use tokio::sync::Semaphore;

use super::{
    DesktopState, DesktopStateError,
    attachment_selections::{
        SelectedAttachment, SelectionTarget, map_attachment_selection_error, parse_channel_id,
        parse_room_id,
    },
    dm_attachments::DmAttachmentErrorKind,
    now_ms, parse_account_id,
    scoped_spaces::ScopedErrorKind,
};

pub(super) static THUMBNAIL_WORKERS: Semaphore = Semaphore::const_new(2);

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum AttachmentThumbnailTarget {
    SpaceChannel {
        #[serde(rename = "spaceId")]
        space_id: String,
        #[serde(rename = "channelId")]
        channel_id: String,
    },
    DirectMessage {
        #[serde(rename = "peerAccountId")]
        peer_account_id: String,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum StoredAttachmentThumbnailTarget {
    SpaceChannel {
        #[serde(rename = "spaceId")]
        space_id: String,
        #[serde(rename = "channelId")]
        channel_id: String,
        #[serde(rename = "createOperationId")]
        create_operation_id: String,
        #[serde(rename = "originOperationId")]
        origin_operation_id: String,
    },
    DirectMessage {
        #[serde(rename = "peerAccountId")]
        peer_account_id: String,
        #[serde(rename = "deliveryId")]
        delivery_id: String,
        #[serde(rename = "contentId")]
        content_id: String,
    },
}

impl StoredAttachmentThumbnailTarget {
    /// The ids that name the attachment, for its clean-image cache key.
    pub(super) fn cache_parts(&self) -> Vec<&str> {
        match self {
            Self::SpaceChannel {
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            } => vec![
                "space",
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            ],
            Self::DirectMessage {
                peer_account_id,
                delivery_id,
                content_id,
            } => vec!["dm", peer_account_id, delivery_id, content_id],
        }
    }
}

impl AttachmentThumbnailTarget {
    pub(super) fn resolve(self) -> Result<SelectionTarget, DesktopStateError> {
        match self {
            Self::SpaceChannel {
                space_id,
                channel_id,
            } => Ok(SelectionTarget::SpaceChannel {
                room_id: parse_room_id(&space_id)?,
                channel_id: parse_channel_id(&channel_id)?,
            }),
            Self::DirectMessage { peer_account_id } => Ok(SelectionTarget::DirectMessage {
                peer_account_id: parse_account_id(&peer_account_id)?,
            }),
        }
    }
}

fn selected_thumbnail(file: &SelectedAttachment) -> Option<AttachmentThumbnail> {
    attachment_thumbnail(&selected_preview_bytes(file)?)
}

/// The largest selected video the sender's webview is handed to draw its poster from
/// (`hub_core::video_poster`); a larger one is sent without a poster.
pub(super) const VIDEO_POSTER_SOURCE_MAX_BYTES: u64 = 16 * 1024 * 1024;

pub(super) fn selected_preview_bytes(file: &SelectedAttachment) -> Option<Vec<u8>> {
    selected_file_bytes(file, ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES as u64)
}

/// The whole of a selected file when it is still the file that was picked and at most `max`
/// bytes.
fn selected_file_bytes(file: &SelectedAttachment, max: u64) -> Option<Vec<u8>> {
    if file.size_bytes > max {
        return None;
    }
    let source = File::open(&file.source_path).ok()?;
    let metadata = source.metadata().ok()?;
    if !metadata.is_file() || metadata.len() != file.size_bytes {
        return None;
    }
    let mut bytes = Vec::with_capacity(file.size_bytes as usize);
    source.take(max + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != file.size_bytes {
        return None;
    }
    Some(bytes)
}

impl DesktopState {
    /// A selected video's bytes, for the sender's webview to draw its poster from, read without
    /// acquiring or consuming the selection. Empty when the file is larger than
    /// [`VIDEO_POSTER_SOURCE_MAX_BYTES`] or changed since it was picked.
    pub(crate) async fn attachment_selection_video_source(
        &self,
        target: AttachmentThumbnailTarget,
        selection_token: String,
        generation: u32,
        attachment_index: u32,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let target = target.resolve()?;
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let permit = THUMBNAIL_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        let selected = self
            .attachment_selections
            .lock_unpoisoned()
            .thumbnail_file(
                &selection_token,
                account_id,
                self.session_id,
                target,
                generation,
                attachment_index,
                now_ms(),
            )
            .map_err(map_attachment_selection_error)?;
        if !super::scoped_attachments::scoped_attachment_media_type(selected.file_name.as_str())
            .as_str()
            .starts_with("video/")
        {
            return Ok(Vec::new());
        }
        Ok(tokio::task::spawn_blocking(move || {
            let _permit = permit;
            selected_file_bytes(&selected, VIDEO_POSTER_SOURCE_MAX_BYTES)
        })
        .await
        .unwrap_or(None)
        .unwrap_or_default())
    }

    pub(crate) async fn attachment_stored_thumbnail(
        &self,
        target: StoredAttachmentThumbnailTarget,
    ) -> Result<Option<AttachmentThumbnail>, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        // The same pool covers the local decrypt and image decode, so even a
        // list of downloaded images holds at most two bounded source buffers.
        let permit = THUMBNAIL_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        if self.event_account_id() != Some(account_id) {
            return Err(DesktopStateError::StateUnavailable);
        }
        // A list of images mounts and unmounts its rows: each is decrypted and
        // decoded once, then served from the cache after its authority check.
        let key =
            super::clean_images::attachment_key(account_id, "thumbnail", &target.cache_parts());
        let thumbnail = if let Some(cached) = super::clean_images::cached(&key) {
            drop(permit);
            cached.ok().map(|image| AttachmentThumbnail {
                png_bytes: image.bytes.clone(),
                width: image.width,
                height: image.height,
            })
        } else {
            let bytes = match self.stored_thumbnail_plaintext(target.clone(), false).await {
                Ok(bytes) => bytes,
                Err(DesktopStateError::Scoped(ScopedErrorKind::AttachmentPreviewTooLarge))
                | Err(DesktopStateError::DmAttachment(DmAttachmentErrorKind::PreviewTooLarge)) => {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
            let thumbnail = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                attachment_thumbnail(&bytes)
            })
            .await
            .unwrap_or(None);
            match &thumbnail {
                Some(image) => super::clean_images::remember(
                    key,
                    image.png_bytes.clone(),
                    image.width,
                    image.height,
                ),
                None => super::clean_images::remember_failure(key),
            }
            thumbnail
        };
        if self.event_account_id() != Some(account_id) {
            return Err(DesktopStateError::StateUnavailable);
        }
        // Re-run the same archive/message and scope guards after decoding;
        // this mode reads metadata only, not the original file a second time.
        self.stored_thumbnail_plaintext(target, true).await?;
        if self.event_account_id() != Some(account_id) {
            return Err(DesktopStateError::StateUnavailable);
        }
        Ok(thumbnail)
    }

    pub(super) async fn stored_thumbnail_plaintext(
        &self,
        target: StoredAttachmentThumbnailTarget,
        validate_only: bool,
    ) -> Result<Vec<u8>, DesktopStateError> {
        match target {
            StoredAttachmentThumbnailTarget::SpaceChannel {
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            } => {
                self.scoped_preview_attachment_within(
                    space_id,
                    channel_id,
                    create_operation_id,
                    origin_operation_id,
                    ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES as u64,
                    validate_only,
                )
                .await
            }
            StoredAttachmentThumbnailTarget::DirectMessage {
                peer_account_id,
                delivery_id,
                content_id,
            } => {
                self.dm_preview_attachment_within(
                    peer_account_id,
                    delivery_id,
                    content_id,
                    ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES as u64,
                    validate_only,
                )
                .await
            }
        }
    }

    pub(crate) async fn attachment_selection_thumbnail(
        &self,
        target: AttachmentThumbnailTarget,
        selection_token: String,
        generation: u32,
        attachment_index: u32,
    ) -> Result<Option<AttachmentThumbnail>, DesktopStateError> {
        let target = target.resolve()?;
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let permit = THUMBNAIL_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let account_id = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        let selected = self
            .attachment_selections
            .lock_unpoisoned()
            .thumbnail_file(
                &selection_token,
                account_id,
                self.session_id,
                target,
                generation,
                attachment_index,
                now_ms(),
            )
            .map_err(map_attachment_selection_error)?;
        let reading = selected.clone();
        let thumbnail = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            selected_thumbnail(&reading)
        })
        .await
        .unwrap_or(None);
        if self.event_account_id() != Some(account_id) {
            return Err(DesktopStateError::SpaceAttachmentSelectionInvalid);
        }
        let current = self
            .attachment_selections
            .lock_unpoisoned()
            .thumbnail_file(
                &selection_token,
                account_id,
                self.session_id,
                target,
                generation,
                attachment_index,
                now_ms(),
            )
            .map_err(map_attachment_selection_error)?;
        if current.source_path != selected.source_path || current.size_bytes != selected.size_bytes
        {
            return Err(DesktopStateError::SpaceAttachmentSelectionInvalid);
        }
        Ok(thumbnail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::attachment_selections::{
        AttachmentSelectionError, AttachmentSelectionRegistry, selected_attachment,
    };
    use hub_core::ids::{AccountId, RoomChannelId, RoomId};

    fn target() -> SelectionTarget {
        SelectionTarget::SpaceChannel {
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
        }
    }

    #[test]
    fn native_thumbnail_checks_generation_index_account_session_and_both_targets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picked.png");
        std::fs::write(&path, include_bytes!("../../icons/icon.png")).unwrap();
        let account = AccountId::from_bytes([3; 32]);
        let dm = SelectionTarget::DirectMessage {
            peer_account_id: AccountId::from_bytes([4; 32]),
        };
        for bound_target in [target(), dm] {
            let mut registry = AttachmentSelectionRegistry::default();
            let selection = registry
                .register(account, 9, bound_target, vec![path.clone()], 100)
                .unwrap();
            let file = registry
                .thumbnail_file(&selection.token, account, 9, bound_target, 0, 0, 101)
                .unwrap();
            let thumbnail = selected_thumbnail(&file).unwrap();
            assert!(thumbnail.width <= 256 && thumbnail.height <= 256);
            assert!(thumbnail.png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            for (token, owner, session, requested, generation, index) in [
                ("invalid", account, 9, bound_target, 0, 0),
                (selection.token.as_str(), account, 9, bound_target, 1, 0),
                (selection.token.as_str(), account, 9, bound_target, 0, 1),
                (
                    selection.token.as_str(),
                    AccountId::from_bytes([8; 32]),
                    9,
                    bound_target,
                    0,
                    0,
                ),
                (selection.token.as_str(), account, 10, bound_target, 0, 0),
                (
                    selection.token.as_str(),
                    account,
                    9,
                    if bound_target == dm { target() } else { dm },
                    0,
                    0,
                ),
            ] {
                assert!(matches!(
                    registry
                        .thumbnail_file(token, owner, session, requested, generation, index, 101),
                    Err(AttachmentSelectionError::Invalid)
                ));
            }
            registry
                .acquire(&selection.token, account, 9, bound_target, 0, 101)
                .expect("thumbnail did not consume the selection");
        }
    }

    #[test]
    fn thumbnail_expiry_and_bad_sources_never_modify_selected_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picked.png");
        std::fs::write(&path, b"not an image").unwrap();
        let mut file = selected_attachment(path.clone()).unwrap();
        file.staged = true;
        let mut registry = AttachmentSelectionRegistry::default();
        let account = AccountId::from_bytes([3; 32]);
        let selection = registry
            .add_files(None, account, 9, target(), vec![file.clone()], 100)
            .unwrap();
        assert!(selected_thumbnail(&file).is_none());
        assert!(matches!(
            registry.thumbnail_file(
                &selection.token,
                account,
                9,
                target(),
                0,
                0,
                selection.expires_at_ms
            ),
            Err(AttachmentSelectionError::Expired)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"not an image");
        std::fs::write(&path, b"a different size").unwrap();
        assert!(selected_thumbnail(&file).is_none());
        let source = File::create(&path).unwrap();
        source
            .set_len(ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES as u64 + 1)
            .unwrap();
        let file = selected_attachment(path.clone()).unwrap();
        assert!(selected_thumbnail(&file).is_none());
        assert!(path.exists());
    }

    #[test]
    fn the_poster_source_cap_is_sixteen_mibibytes() {
        assert_eq!(VIDEO_POSTER_SOURCE_MAX_BYTES, 16 * 1024 * 1024);
    }

    #[test]
    fn thumbnail_target_accepts_ids_and_rejects_arbitrary_paths() {
        let target: AttachmentThumbnailTarget = serde_json::from_value(serde_json::json!({
            "kind": "directMessage", "peerAccountId": "04".repeat(32),
        }))
        .unwrap();
        assert!(matches!(
            target.resolve().unwrap(),
            SelectionTarget::DirectMessage { .. }
        ));
        assert!(
            serde_json::from_value::<AttachmentThumbnailTarget>(serde_json::json!({
                "kind": "directMessage", "peerAccountId": "04".repeat(32), "path": "private.png",
            }))
            .is_err()
        );
    }

    #[test]
    fn stored_thumbnail_targets_require_message_ids_and_reject_paths_or_hash_queries() {
        let target: StoredAttachmentThumbnailTarget = serde_json::from_value(serde_json::json!({
            "kind": "directMessage", "peerAccountId": "04".repeat(32),
            "deliveryId": "05".repeat(32), "contentId": "06".repeat(32),
        }))
        .unwrap();
        assert!(matches!(
            target,
            StoredAttachmentThumbnailTarget::DirectMessage { .. }
        ));
        for extra in ["path", "ciphertextBlobHash"] {
            let mut value = serde_json::json!({
                "kind": "spaceChannel", "spaceId": "01".repeat(32), "channelId": "02".repeat(32),
                "createOperationId": "03".repeat(32), "originOperationId": "04".repeat(32),
            });
            value[extra] = serde_json::json!("unbound");
            assert!(serde_json::from_value::<StoredAttachmentThumbnailTarget>(value).is_err());
        }
    }
}
