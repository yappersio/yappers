//! Inline GIF/WebP images: each is decoded and re-encoded natively
//! (`hub_app::clean_image`), so only its clean copy reaches the webview, a GIF
//! still animated within its frame budget. Picked files and authorized local
//! attachments share the existing thumbnail pool.

use super::{
    DesktopState, DesktopStateError,
    attachment_selections::map_attachment_selection_error,
    attachment_thumbnails::{
        AttachmentThumbnailTarget, StoredAttachmentThumbnailTarget, THUMBNAIL_WORKERS,
        selected_preview_bytes,
    },
    clean_images,
    dm_attachments::DmAttachmentErrorKind,
    now_ms,
    scoped_spaces::ScopedErrorKind,
};
use hub_app::{CLEAN_IMAGE_INLINE_EDGE, attachment_inline_image_is_bounded};

/// The clean copy of an inline GIF or WebP: a GIF as a fresh animation
/// within the frame budget (or its first frame, past it), a static WebP after
/// the tighter inline bounds keep its decode small. Never the original bytes.
fn bounded_image(bytes: Vec<u8>) -> Option<Vec<u8>> {
    if bytes.len() > hub_app::ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES
        || (!bytes.starts_with(b"GIF8") && !attachment_inline_image_is_bounded(&bytes))
    {
        return None;
    }
    hub_app::clean_image(&bytes, CLEAN_IMAGE_INLINE_EDGE)
        .ok()
        .map(|clean| clean.bytes)
        // The bridge accepts at most the sanitized-output budget.
        .filter(|clean| clean.len() <= hub_app::CLEAN_GIF_OUTPUT_MAX_BYTES)
}

/// A GIF gives back its thumbnail slot and waits for the GIF worker instead
/// (`clean_images::GIF_WORKERS`): its re-encode never holds a thumbnail up.
/// It gives the slot back only once it holds a place in the bounded GIF queue
/// (`clean_images::GIF_QUEUE`), so the source buffers waiting for the worker
/// stay bounded too: at most the queue, the worker and the thumbnail slots.
async fn gif_permit_for(
    bytes: Option<&[u8]>,
    permit: tokio::sync::SemaphorePermit<'static>,
) -> Result<tokio::sync::SemaphorePermit<'static>, DesktopStateError> {
    if !bytes.is_some_and(hub_app::is_gif) {
        return Ok(permit);
    }
    gif_handoff(&clean_images::GIF_QUEUE, &clean_images::GIF_WORKERS, permit)
        .await
        .ok_or(DesktopStateError::StateUnavailable)
}

/// [`gif_permit_for`]'s handoff: `permit` is held until a `queue` place is,
/// and that place until a `workers` permit is.
async fn gif_handoff(
    queue: &'static tokio::sync::Semaphore,
    workers: &'static tokio::sync::Semaphore,
    permit: tokio::sync::SemaphorePermit<'static>,
) -> Option<tokio::sync::SemaphorePermit<'static>> {
    let place = queue.acquire().await.ok()?;
    drop(permit);
    let worker = workers.acquire().await.ok()?;
    drop(place);
    Some(worker)
}

impl DesktopState {
    pub(crate) async fn attachment_selection_image_preview(
        &self,
        target: AttachmentThumbnailTarget,
        selection_token: String,
        generation: u32,
        attachment_index: u32,
    ) -> Result<Option<Vec<u8>>, DesktopStateError> {
        let target = target.resolve()?;
        let _lease = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let binding = self
            .capture_device_unlock_binding(DesktopStateError::DeviceUnlock)
            .await?;
        let permit = THUMBNAIL_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        {
            let _operation = self.operations.lock().await;
            if !self.device_unlock_binding_is_current(&binding) {
                return Err(DesktopStateError::SpaceAttachmentSelectionInvalid);
            }
        }
        let selected = self
            .attachment_selections
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .thumbnail_file(
                &selection_token,
                account,
                self.session_id,
                target,
                generation,
                attachment_index,
                now_ms()?,
            )
            .map_err(map_attachment_selection_error)?;
        let reading = selected.clone();
        let Ok((source, permit)) =
            tokio::task::spawn_blocking(move || (selected_preview_bytes(&reading), permit)).await
        else {
            return Ok(None);
        };
        let permit = gif_permit_for(source.as_deref(), permit).await?;
        let (bytes, _permit) =
            match tokio::task::spawn_blocking(move || (source.and_then(bounded_image), permit))
                .await
            {
                Ok(result) => result,
                Err(_) => return Ok(None),
            };
        let _operation = self.operations.lock().await;
        if !self.device_unlock_binding_is_current(&binding)
            || self.event_account_id() != Some(account)
        {
            return Err(DesktopStateError::SpaceAttachmentSelectionInvalid);
        }
        let current = self
            .attachment_selections
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?
            .thumbnail_file(
                &selection_token,
                account,
                self.session_id,
                target,
                generation,
                attachment_index,
                now_ms()?,
            )
            .map_err(map_attachment_selection_error)?;
        if current.source_path != selected.source_path
            || current.size_bytes != selected.size_bytes
            || current.file_name != selected.file_name
        {
            return Err(DesktopStateError::SpaceAttachmentSelectionInvalid);
        }
        Ok(bytes)
    }

    pub(crate) async fn attachment_stored_image_preview(
        &self,
        target: StoredAttachmentThumbnailTarget,
    ) -> Result<Option<Vec<u8>>, DesktopStateError> {
        let _lease = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let binding = self
            .capture_device_unlock_binding(DesktopStateError::DeviceUnlock)
            .await?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::SpaceAuthorityUnavailable)?;
        // Acquired before the authorized <=8 MiB decrypt, not just its parser.
        let permit = THUMBNAIL_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        {
            let _operation = self.operations.lock().await;
            if !self.device_unlock_binding_is_current(&binding)
                || self.event_account_id() != Some(account)
            {
                return Err(DesktopStateError::StateUnavailable);
            }
        }
        let key = clean_images::attachment_key(account, "inline", &target.cache_parts());
        if let Some(cached) = clean_images::cached(&key) {
            drop(permit);
            // The attachment is immutable; its authority is not: check it again.
            self.stored_thumbnail_plaintext(target, true).await?;
            let _operation = self.operations.lock().await;
            if !self.device_unlock_binding_is_current(&binding)
                || self.event_account_id() != Some(account)
            {
                return Err(DesktopStateError::StateUnavailable);
            }
            return Ok(cached.ok().map(|image| image.bytes.clone()));
        }
        let bytes = match self.stored_thumbnail_plaintext(target.clone(), false).await {
            Ok(bytes) => bytes,
            Err(DesktopStateError::Scoped(ScopedErrorKind::AttachmentPreviewTooLarge))
            | Err(DesktopStateError::DmAttachment(DmAttachmentErrorKind::PreviewTooLarge)) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let permit = gif_permit_for(Some(&bytes), permit).await?;
        let (bytes, _permit) = match tokio::task::spawn_blocking(move || {
            let image = bounded_image(bytes.clone());
            (image.map(|image| (bytes, image)), permit)
        })
        .await
        {
            Ok(result) => result,
            Err(_) => return Ok(None),
        };
        // Only current metadata/authority is read again. These safety helpers
        // inspect the original Some(bytes), so no second decrypt is performed.
        if let Some((bytes, _)) = &bytes {
            let safety = match target.clone() {
                StoredAttachmentThumbnailTarget::DirectMessage {
                    peer_account_id,
                    delivery_id,
                    content_id,
                } => {
                    self.dm_attachment_safety(peer_account_id, delivery_id, content_id, Some(bytes))
                        .await?
                }
                StoredAttachmentThumbnailTarget::SpaceChannel {
                    space_id,
                    channel_id,
                    create_operation_id,
                    origin_operation_id,
                } => {
                    self.scoped_attachment_safety(
                        space_id,
                        channel_id,
                        create_operation_id,
                        origin_operation_id,
                        Some(bytes),
                    )
                    .await?
                }
            };
            if !safety.preview_allowed || safety.mismatch {
                clean_images::remember_failure(key);
                return Ok(None);
            }
        } else {
            self.stored_thumbnail_plaintext(target, true).await?;
        }
        match &bytes {
            Some((_, image)) => clean_images::remember(key, image.clone(), 0, 0),
            None => clean_images::remember_failure(key),
        }
        let _operation = self.operations.lock().await;
        if !self.device_unlock_binding_is_current(&binding)
            || self.event_account_id() != Some(account)
        {
            return Err(DesktopStateError::StateUnavailable);
        }
        Ok(bytes.map(|(_, image)| image))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{attachment_selections::SelectionTarget, encode_id};
    use super::*;
    use hub_core::ids::{AccountId, RoomChannelId, RoomId};

    #[tokio::test]
    async fn queued_gifs_keep_their_reading_slot_until_the_bounded_queue_has_room() {
        use tokio::sync::Semaphore;
        static READERS: Semaphore = Semaphore::const_new(4);
        static QUEUE: Semaphore = Semaphore::const_new(2);
        static WORKERS: Semaphore = Semaphore::const_new(0);
        let mut waiting = Vec::new();
        for _ in 0..4 {
            let permit = READERS.acquire().await.unwrap();
            waiting.push(tokio::spawn(gif_handoff(&QUEUE, &WORKERS, permit)));
        }
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        // Two GIFs wait in the queue without a reading slot; the other two keep
        // theirs, so no further source is read while the queue is full.
        assert_eq!(QUEUE.available_permits(), 0);
        assert_eq!(READERS.available_permits(), 2);
        WORKERS.add_permits(4);
        for handoff in waiting {
            assert!(handoff.await.unwrap().is_some());
        }
        assert_eq!(READERS.available_permits(), 4);
        assert_eq!(QUEUE.available_permits(), 2);
    }

    /// The clean copy the webview gets of [`GIF`], never `GIF` itself.
    fn clean_gif() -> Vec<u8> {
        let clean = hub_app::clean_image(GIF, CLEAN_IMAGE_INLINE_EDGE)
            .unwrap()
            .bytes;
        assert!(clean.starts_with(b"GIF8") && clean != GIF);
        clean
    }

    const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";

    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    fn dto(target: SelectionTarget) -> AttachmentThumbnailTarget {
        match target {
            SelectionTarget::DirectMessage { peer_account_id } => {
                AttachmentThumbnailTarget::DirectMessage {
                    peer_account_id: encode_id(peer_account_id.as_bytes()),
                }
            }
            SelectionTarget::SpaceChannel {
                room_id,
                channel_id,
            } => AttachmentThumbnailTarget::SpaceChannel {
                space_id: encode_id(room_id.as_bytes()),
                channel_id: encode_id(channel_id.as_bytes()),
            },
        }
    }

    #[tokio::test]
    async fn native_image_selection_checks_both_targets_and_preserves_source_and_selection() {
        let (_directory, mut state) = ready_state().await;
        let files = tempfile::tempdir().unwrap();
        let path = files.path().join("image.gif");
        std::fs::write(&path, GIF).unwrap();
        let account = state.event_account_id().unwrap();
        let targets = [
            SelectionTarget::DirectMessage {
                peer_account_id: AccountId::from_bytes([8; 32]),
            },
            SelectionTarget::SpaceChannel {
                room_id: RoomId::from_bytes([9; 32]),
                channel_id: RoomChannelId::from_bytes([10; 32]),
            },
        ];
        for target in targets {
            let selection = state
                .attachment_selections
                .lock()
                .unwrap()
                .register(
                    account,
                    state.session_id,
                    target,
                    vec![path.clone()],
                    now_ms().unwrap(),
                )
                .unwrap();
            assert_eq!(
                state
                    .attachment_selection_image_preview(dto(target), selection.token.clone(), 0, 0)
                    .await
                    .unwrap()
                    .unwrap(),
                clean_gif()
            );
            for (token, generation, index, requested) in [
                ("invalid".to_owned(), 0, 0, target),
                (selection.token.clone(), 1, 0, target),
                (selection.token.clone(), 0, 1, target),
                (
                    selection.token.clone(),
                    0,
                    0,
                    if target == targets[0] {
                        targets[1]
                    } else {
                        targets[0]
                    },
                ),
            ] {
                assert!(matches!(
                    state
                        .attachment_selection_image_preview(
                            dto(requested),
                            token,
                            generation,
                            index
                        )
                        .await,
                    Err(DesktopStateError::SpaceAttachmentSelectionInvalid)
                ));
            }
            state
                .attachment_selections
                .lock()
                .unwrap()
                .thumbnail_file(
                    &selection.token,
                    account,
                    state.session_id,
                    target,
                    0,
                    0,
                    now_ms().unwrap(),
                )
                .unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), GIF);
        }
        let expired = state
            .attachment_selections
            .lock()
            .unwrap()
            .register(account, state.session_id, targets[0], vec![path.clone()], 1)
            .unwrap();
        assert!(matches!(
            state
                .attachment_selection_image_preview(dto(targets[0]), expired.token, 0, 0)
                .await,
            Err(DesktopStateError::SpaceAttachmentSelectionExpired)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), GIF);
        let foreign = state
            .attachment_selections
            .lock()
            .unwrap()
            .register(
                AccountId::from_bytes([0x44; 32]),
                state.session_id,
                targets[0],
                vec![path.clone()],
                now_ms().unwrap(),
            )
            .unwrap();
        assert!(matches!(
            state
                .attachment_selection_image_preview(dto(targets[0]), foreign.token, 0, 0)
                .await,
            Err(DesktopStateError::SpaceAttachmentSelectionInvalid)
        ));
        let old_session = state
            .attachment_selections
            .lock()
            .unwrap()
            .register(
                account,
                state.session_id,
                targets[0],
                vec![path.clone()],
                now_ms().unwrap(),
            )
            .unwrap();
        state.session_id = state.session_id.wrapping_add(1);
        assert!(matches!(
            state
                .attachment_selection_image_preview(dto(targets[0]), old_session.token, 0, 0)
                .await,
            Err(DesktopStateError::SpaceAttachmentSelectionInvalid)
        ));
        assert_eq!(std::fs::read(path).unwrap(), GIF);
    }

    #[tokio::test]
    async fn native_image_preview_refuses_oversized_or_bad_sources_without_modifying_them() {
        let (_directory, state) = ready_state().await;
        let files = tempfile::tempdir().unwrap();
        let target = SelectionTarget::DirectMessage {
            peer_account_id: AccountId::from_bytes([8; 32]),
        };
        let account = state.event_account_id().unwrap();
        for (name, bytes) in [
            ("broken.gif", b"not an image".as_slice()),
            (
                "image.png",
                include_bytes!("../../icons/icon.png").as_slice(),
            ),
        ] {
            let path = files.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            let selected = state
                .attachment_selections
                .lock()
                .unwrap()
                .register(
                    account,
                    state.session_id,
                    target,
                    vec![path.clone()],
                    now_ms().unwrap(),
                )
                .unwrap();
            assert!(
                state
                    .attachment_selection_image_preview(dto(target), selected.token, 0, 0)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
        let path = files.path().join("oversize.gif");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(hub_app::ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES as u64 + 1)
            .unwrap();
        drop(file);
        let selected = state
            .attachment_selections
            .lock()
            .unwrap()
            .register(
                account,
                state.session_id,
                target,
                vec![path.clone()],
                now_ms().unwrap(),
            )
            .unwrap();
        assert!(
            state
                .attachment_selection_image_preview(dto(target), selected.token, 0, 0)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            std::fs::metadata(path).unwrap().len(),
            hub_app::ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES as u64 + 1
        );
    }

    #[tokio::test]
    async fn image_and_thumbnail_requests_share_two_slots_before_reading_selected_files() {
        let (_directory, state) = ready_state().await;
        let files = tempfile::tempdir().unwrap();
        let path = files.path().join("blocked.gif");
        std::fs::write(&path, GIF).unwrap();
        let target = SelectionTarget::DirectMessage {
            peer_account_id: AccountId::from_bytes([8; 32]),
        };
        let selected = state
            .attachment_selections
            .lock()
            .unwrap()
            .register(
                state.event_account_id().unwrap(),
                state.session_id,
                target,
                vec![path.clone()],
                now_ms().unwrap(),
            )
            .unwrap();
        let permits = THUMBNAIL_WORKERS.acquire_many(2).await.unwrap();
        let image =
            state.attachment_selection_image_preview(dto(target), selected.token.clone(), 0, 0);
        let thumbnail = state.attachment_selection_thumbnail(dto(target), selected.token, 0, 0);
        tokio::pin!(image, thumbnail);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(30), &mut image)
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(30), &mut thumbnail)
                .await
                .is_err()
        );
        // A read before acquiring the pool would have retained the old valid GIF.
        std::fs::write(&path, vec![0; GIF.len()]).unwrap();
        drop(permits);
        assert!(image.await.unwrap().is_none());
        assert!(thumbnail.await.unwrap().is_none());
    }

    #[tokio::test]
    async fn stored_image_preview_reads_authenticated_gif_and_rechecks_reference_tombstones() {
        let (_directory, state) = ready_state().await;
        state.initialize_content_storage().await.unwrap();
        let space = serde_json::to_value(
            state
                .scoped_create_space("Image preview".into())
                .await
                .unwrap(),
        )
        .unwrap();
        let space_id = space["spaceId"].as_str().unwrap().to_owned();
        let channel = serde_json::to_value(
            state
                .scoped_create_channel(
                    space_id.clone(),
                    "general".into(),
                    super::super::ScopedChannelAccessChoice::Open,
                    None,
                )
                .await
                .unwrap(),
        )
        .unwrap();
        let channel_id = channel["channelId"].as_str().unwrap().to_owned();
        let files = tempfile::tempdir().unwrap();
        let path = files.path().join("animation.gif");
        std::fs::write(&path, GIF).unwrap();
        let selected = serde_json::to_value(
            state
                .register_space_attachment_selection(
                    space_id.clone(),
                    channel_id.clone(),
                    vec![path],
                )
                .unwrap(),
        )
        .unwrap();
        let selection = serde_json::from_value(serde_json::json!({ "selectionToken": selected["selectionToken"], "generation": selected["generation"] })).unwrap();
        let sent = serde_json::to_value(
            state
                .scoped_send_attachments(
                    space_id.clone(),
                    channel_id.clone(),
                    Some("gif".into()),
                    None,
                    Vec::new(),
                    selection,
                )
                .await
                .unwrap(),
        )
        .unwrap();
        let create_operation_id = sent["operationId"].as_str().unwrap().to_owned();
        let page = serde_json::to_value(
            state
                .scoped_channel_messages(space_id.clone(), channel_id.clone(), None, 10)
                .await
                .unwrap(),
        )
        .unwrap();
        let origin_operation_id =
            page["messages"][0]["content"]["attachments"][0]["originOperationId"]
                .as_str()
                .unwrap()
                .to_owned();
        let target = StoredAttachmentThumbnailTarget::SpaceChannel {
            space_id: space_id.clone(),
            channel_id: channel_id.clone(),
            create_operation_id: create_operation_id.clone(),
            origin_operation_id,
        };
        assert_eq!(
            state
                .attachment_stored_image_preview(target.clone())
                .await
                .unwrap()
                .unwrap(),
            clean_gif()
        );
        let mut wrong = target.clone();
        if let StoredAttachmentThumbnailTarget::SpaceChannel {
            origin_operation_id,
            ..
        } = &mut wrong
        {
            *origin_operation_id = "ff".repeat(32);
        }
        assert!(matches!(
            state.attachment_stored_image_preview(wrong).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
        ));
        state
            .scoped_delete_message(space_id, channel_id, create_operation_id)
            .await
            .unwrap();
        assert!(matches!(
            state.attachment_stored_image_preview(target).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
    }
}
