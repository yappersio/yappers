//! Authenticated, locally available content inspection and bounded reveal.

use super::{
    DesktopState, DesktopStateError, attachment_thumbnails::StoredAttachmentThumbnailTarget,
};
use serde::{Deserialize, Serialize};
use std::{future::Future, path::PathBuf};
use tokio::sync::Semaphore;

/// Native-dialog intent captured before the dialog can outlive its account.
/// This Rust-only value is never accepted from IPC or persisted.
#[derive(Clone)]
pub(crate) struct ReceivedAttachmentExportContext {
    binding: super::device_unlock::DeviceUnlockBinding,
    target: StoredAttachmentThumbnailTarget,
    descriptor: ReceivedAttachmentExportDescriptor,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceivedAttachmentExpectedMetadata {
    pub(crate) file_name: String,
    pub(crate) media_type: String,
    pub(crate) plaintext_bytes: u64,
}

/// Local fetch intent. A native command never infers an automatic download.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReceivedAttachmentFetchPurpose {
    Automatic,
    Manual,
}

impl ReceivedAttachmentExpectedMetadata {
    pub(super) fn fetch_intent(
        self,
        purpose: ReceivedAttachmentFetchPurpose,
    ) -> hub_app::AttachmentFetchIntent {
        hub_app::AttachmentFetchIntent {
            purpose: match purpose {
                ReceivedAttachmentFetchPurpose::Automatic => {
                    hub_app::AttachmentFetchPurpose::Automatic
                }
                ReceivedAttachmentFetchPurpose::Manual => hub_app::AttachmentFetchPurpose::Manual,
            },
            expected_metadata: hub_app::AttachmentFetchMetadata {
                file_name: self.file_name,
                media_type: self.media_type,
                plaintext_bytes: self.plaintext_bytes,
            },
        }
    }
}

pub(super) fn map_attachment_fetch_intent_error(
    error: &hub_app::AttachmentFetchIntentError,
) -> DesktopStateError {
    match error {
        hub_app::AttachmentFetchIntentError::AutomaticSizeLimit => {
            DesktopStateError::AttachmentAutomaticDownloadLimit
        }
        hub_app::AttachmentFetchIntentError::MetadataChanged
        | hub_app::AttachmentFetchIntentError::ReferenceMismatch => {
            DesktopStateError::AttachmentFetchIntentChanged
        }
    }
}

#[cfg(test)]
mod fetch_intent_tests {
    use super::*;

    #[test]
    fn fetch_purpose_and_reviewed_metadata_are_strict_required_local_inputs() {
        for (value, automatic) in [("automatic", true), ("manual", false)] {
            let purpose: ReceivedAttachmentFetchPurpose =
                serde_json::from_value(value.into()).unwrap();
            let metadata: ReceivedAttachmentExpectedMetadata =
                serde_json::from_value(serde_json::json!({
                    "fileName": "picture.png", "mediaType": "image/png", "plaintextBytes": 17,
                }))
                .unwrap();
            let intent = metadata.fetch_intent(purpose);
            assert_eq!(
                intent.purpose == hub_app::AttachmentFetchPurpose::Automatic,
                automatic
            );
            assert_eq!(intent.expected_metadata.file_name, "picture.png");
            assert_eq!(intent.expected_metadata.media_type, "image/png");
            assert_eq!(intent.expected_metadata.plaintext_bytes, 17);
        }
        for value in [
            serde_json::Value::Null,
            "Automatic".into(),
            "default".into(),
            serde_json::json!({ "kind": "manual" }),
        ] {
            assert!(serde_json::from_value::<ReceivedAttachmentFetchPurpose>(value).is_err());
        }
        let valid = serde_json::json!({ "fileName": "picture.png", "mediaType": "image/png", "plaintextBytes": 17 });
        for field in ["fileName", "mediaType", "plaintextBytes"] {
            let mut missing = valid.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<ReceivedAttachmentExpectedMetadata>(missing).is_err());
        }
        let mut extra = valid.clone();
        extra["path"] = "C:\\private.png".into();
        assert!(serde_json::from_value::<ReceivedAttachmentExpectedMetadata>(extra).is_err());
        for size in [serde_json::json!(-1), "17".into(), serde_json::Value::Null] {
            let mut wrong = valid.clone();
            wrong["plaintextBytes"] = size;
            assert!(serde_json::from_value::<ReceivedAttachmentExpectedMetadata>(wrong).is_err());
        }
    }

    #[test]
    fn native_fetch_policy_errors_keep_distinct_global_ipc_codes() {
        for (error, code) in [
            (
                hub_app::AttachmentFetchIntentError::MetadataChanged,
                "attachment_fetch_intent_changed",
            ),
            (
                hub_app::AttachmentFetchIntentError::ReferenceMismatch,
                "attachment_fetch_intent_changed",
            ),
            (
                hub_app::AttachmentFetchIntentError::AutomaticSizeLimit,
                "attachment_automatic_download_limit",
            ),
        ] {
            let mapped =
                crate::command_error::CommandError::from(map_attachment_fetch_intent_error(&error));
            assert_eq!(serde_json::to_value(mapped).unwrap()["code"], code);
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum ReceivedAttachmentExportDescriptor {
    DirectMessage(hub_app::ConversationAttachment),
    SpaceChannel(hub_app::ScopedMessageAttachmentReference),
}

impl ReceivedAttachmentExportDescriptor {
    pub(super) fn metadata(&self) -> ReceivedAttachmentExpectedMetadata {
        let (file_name, media_type, plaintext_bytes) = match self {
            Self::DirectMessage(file) => (&file.file_name, &file.media_type, file.plaintext_bytes),
            Self::SpaceChannel(file) => (&file.file_name, &file.media_type, file.plaintext_bytes),
        };
        ReceivedAttachmentExpectedMetadata {
            file_name: file_name.clone(),
            media_type: media_type.clone(),
            plaintext_bytes,
        }
    }
}

#[cfg(test)]
mod export_context_tests {
    use super::*;

    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        (directory, state)
    }

    async fn exportable_state() -> (
        tempfile::TempDir,
        DesktopState,
        StoredAttachmentThumbnailTarget,
        ReceivedAttachmentExpectedMetadata,
    ) {
        let (directory, state) = ready_state().await;
        state.initialize_content_storage().await.unwrap();
        let space = serde_json::to_value(
            state
                .scoped_create_space("Export intent".into())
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
        let source = tempfile::tempdir().unwrap();
        let path = source.path().join("notes.txt");
        std::fs::write(&path, b"reviewed attachment\n").unwrap();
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
        let selection: super::super::ScopedAttachmentSelectionRef =
            serde_json::from_value(serde_json::json!({
                "selectionToken": selected["selectionToken"],
                "generation": selected["generation"],
            }))
            .unwrap();
        let sent = serde_json::to_value(
            state
                .scoped_send_attachments(
                    space_id.clone(),
                    channel_id.clone(),
                    Some("file".into()),
                    None,
                    None,
                    Vec::new(),
                    None,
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
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
        };
        let binding = state
            .capture_device_unlock_binding(DesktopStateError::DeviceUnlock)
            .await
            .unwrap();
        let metadata = state
            .received_attachment_export_descriptor(&target, &binding)
            .await
            .unwrap()
            .metadata();
        (directory, state, target, metadata)
    }

    #[tokio::test]
    async fn late_received_export_picker_rejects_account_change_without_holding_operations() {
        let (_first_directory, first, target, metadata) = exportable_state().await;
        let (_second_directory, second) = ready_state().await;
        let second_account = second.ready_account().unwrap();
        let destination = tempfile::tempdir().unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        let picking = first.pick_received_attachment_destination(target, metadata, async {
            entered_tx.send(()).unwrap();
            let path = finish_rx
                .await
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            Ok(Some(path))
        });
        tokio::pin!(picking);
        tokio::select! {
            result = &mut picking => panic!("picker completed before its injected response: {}", result.is_ok()),
            started = entered_rx => started.unwrap(),
        }
        {
            let _operation = first
                .operations
                .try_write()
                .expect("native picker must not hold operations");
            *first.account.lock().unwrap() = second_account;
        }
        finish_tx.send(destination.path().to_path_buf()).unwrap();
        assert!(matches!(
            picking.await,
            Err(DesktopStateError::StateUnavailable)
        ));
        assert_eq!(std::fs::read_dir(destination.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn received_export_context_rechecks_session_before_dm_or_space_reads() {
        let (_directory, mut state, target, metadata) = exportable_state().await;
        let destination = tempfile::tempdir().unwrap();
        let (context, path) = state
            .pick_received_attachment_destination(target, metadata, async {
                Ok(Some(destination.path().to_path_buf()))
            })
            .await
            .unwrap()
            .unwrap();
        state.session_id = state.session_id.wrapping_add(1);
        // Intentionally invalid ids prove the stale intent is refused before
        // id parsing, vault unlock or attachment plaintext reads.
        assert!(matches!(
            state
                .dm_export_attachment_with_context(
                    "invalid".into(),
                    "invalid".into(),
                    "invalid".into(),
                    path.clone(),
                    Some(context.clone())
                )
                .await,
            Err(DesktopStateError::StateUnavailable)
        ));
        assert!(matches!(
            state
                .scoped_export_attachment_with_context(
                    "invalid".into(),
                    "invalid".into(),
                    "invalid".into(),
                    "invalid".into(),
                    path,
                    Some(context)
                )
                .await,
            Err(DesktopStateError::StateUnavailable)
        ));
        assert_eq!(std::fs::read_dir(destination.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn reviewed_received_metadata_must_match_before_the_native_picker_is_polled() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_directory, state, target, metadata) = exportable_state().await;
        for field in 0..3 {
            let mut wrong = metadata.clone();
            match field {
                0 => wrong.file_name = "old-notes.txt".into(),
                1 => wrong.media_type = "application/javascript".into(),
                _ => wrong.plaintext_bytes += 1,
            }
            let polled = AtomicBool::new(false);
            let result = state
                .pick_received_attachment_destination(target.clone(), wrong, async {
                    polled.store(true, Ordering::Release);
                    Ok(None)
                })
                .await;
            assert!(matches!(
                result,
                Err(DesktopStateError::AttachmentSaveIntentChanged)
            ));
            assert!(!polled.load(Ordering::Acquire));
        }
        let error = crate::command_error::CommandError::from(
            DesktopStateError::AttachmentSaveIntentChanged,
        );
        assert_eq!(
            serde_json::to_value(error).unwrap()["code"],
            "attachment_save_intent_changed"
        );
    }

    #[tokio::test]
    async fn received_save_snapshot_rejects_descriptor_drift_before_export_and_keeps_old_file() {
        let (_directory, state, target, metadata) = exportable_state().await;
        let destination = tempfile::tempdir().unwrap();
        let (context, path) = state
            .pick_received_attachment_destination(target.clone(), metadata, async {
                Ok(Some(destination.path().to_path_buf()))
            })
            .await
            .unwrap()
            .unwrap();
        let StoredAttachmentThumbnailTarget::SpaceChannel {
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
        } = target
        else {
            unreachable!()
        };
        std::fs::write(path.join("notes.txt"), b"existing").unwrap();
        for field in 0..4 {
            let mut stale = context.clone();
            let ReceivedAttachmentExportDescriptor::SpaceChannel(file) = &mut stale.descriptor
            else {
                unreachable!()
            };
            match field {
                0 => file.file_name = "notes.js".into(),
                1 => file.media_type = "application/javascript".into(),
                2 => file.plaintext_bytes += 1,
                _ => file.content_id = hub_core::ids::ContentId::from_bytes([0x77; 32]),
            }
            let result = state
                .scoped_export_attachment_with_context(
                    space_id.clone(),
                    channel_id.clone(),
                    create_operation_id.clone(),
                    origin_operation_id.clone(),
                    path.clone(),
                    Some(stale),
                )
                .await;
            assert!(matches!(
                result,
                Err(DesktopStateError::AttachmentSaveIntentChanged)
            ));
            assert_eq!(std::fs::read_dir(&path).unwrap().count(), 1);
            assert_eq!(std::fs::read(path.join("notes.txt")).unwrap(), b"existing");
        }
    }
}

pub(super) static ATTACHMENT_SAFETY_WORKERS: Semaphore = Semaphore::const_new(2);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentSafetyResponse {
    detected_type: &'static str,
    dangerous: bool,
    mismatch: bool,
    preview_allowed: bool,
    archive_risky: bool,
}

impl DesktopState {
    pub(crate) async fn pick_received_attachment_destination(
        &self,
        target: StoredAttachmentThumbnailTarget,
        expected: ReceivedAttachmentExpectedMetadata,
        picker: impl Future<Output = Result<Option<PathBuf>, DesktopStateError>>,
    ) -> Result<Option<(ReceivedAttachmentExportContext, PathBuf)>, DesktopStateError> {
        let binding = self
            .capture_device_unlock_binding(DesktopStateError::DeviceUnlock)
            .await?;
        let descriptor = self
            .received_attachment_export_descriptor(&target, &binding)
            .await?;
        if descriptor.metadata() != expected {
            return Err(DesktopStateError::AttachmentSaveIntentChanged);
        }
        let context = ReceivedAttachmentExportContext {
            binding,
            target,
            descriptor,
        };
        self.pick_received_attachment_destination_with_context(context, picker)
            .await
    }

    async fn pick_received_attachment_destination_with_context(
        &self,
        context: ReceivedAttachmentExportContext,
        picker: impl Future<Output = Result<Option<PathBuf>, DesktopStateError>>,
    ) -> Result<Option<(ReceivedAttachmentExportContext, PathBuf)>, DesktopStateError> {
        self.validate_received_attachment_export_context(&context)
            .await?;
        // No operations mutex or content lease is held during the native prompt.
        let Some(destination) = picker.await? else {
            return Ok(None);
        };
        self.validate_received_attachment_export_context(&context)
            .await?;
        let current = self
            .received_attachment_export_descriptor(&context.target, &context.binding)
            .await?;
        if current != context.descriptor {
            return Err(DesktopStateError::AttachmentSaveIntentChanged);
        }
        Ok(Some((context, destination)))
    }

    async fn received_attachment_export_descriptor(
        &self,
        target: &StoredAttachmentThumbnailTarget,
        binding: &super::device_unlock::DeviceUnlockBinding,
    ) -> Result<ReceivedAttachmentExportDescriptor, DesktopStateError> {
        match target {
            StoredAttachmentThumbnailTarget::DirectMessage {
                peer_account_id,
                delivery_id,
                content_id,
            } => {
                self.dm_received_attachment_export_descriptor(
                    peer_account_id.clone(),
                    delivery_id.clone(),
                    content_id.clone(),
                    binding,
                )
                .await
            }
            StoredAttachmentThumbnailTarget::SpaceChannel {
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            } => {
                self.scoped_received_attachment_export_descriptor(
                    space_id.clone(),
                    channel_id.clone(),
                    create_operation_id.clone(),
                    origin_operation_id.clone(),
                    binding,
                )
                .await
            }
        }
    }

    pub(super) fn require_received_attachment_export_descriptor(
        &self,
        context: &ReceivedAttachmentExportContext,
        target: &StoredAttachmentThumbnailTarget,
        descriptor: &ReceivedAttachmentExportDescriptor,
    ) -> Result<ReceivedAttachmentExpectedMetadata, DesktopStateError> {
        self.require_received_attachment_export_target(context, target)?;
        if &context.descriptor != descriptor {
            return Err(DesktopStateError::AttachmentSaveIntentChanged);
        }
        Ok(context.descriptor.metadata())
    }

    pub(super) fn require_received_attachment_export_target(
        &self,
        context: &ReceivedAttachmentExportContext,
        target: &StoredAttachmentThumbnailTarget,
    ) -> Result<(), DesktopStateError> {
        let same_target = match (&context.target, target) {
            (
                StoredAttachmentThumbnailTarget::DirectMessage {
                    peer_account_id: a,
                    delivery_id: b,
                    content_id: c,
                },
                StoredAttachmentThumbnailTarget::DirectMessage {
                    peer_account_id: x,
                    delivery_id: y,
                    content_id: z,
                },
            ) => a == x && b == y && c == z,
            (
                StoredAttachmentThumbnailTarget::SpaceChannel {
                    space_id: a,
                    channel_id: b,
                    create_operation_id: c,
                    origin_operation_id: d,
                },
                StoredAttachmentThumbnailTarget::SpaceChannel {
                    space_id: w,
                    channel_id: x,
                    create_operation_id: y,
                    origin_operation_id: z,
                },
            ) => a == w && b == x && c == y && d == z,
            _ => false,
        };
        if !same_target {
            return Err(DesktopStateError::AttachmentSaveIntentChanged);
        }
        Ok(())
    }

    pub(super) async fn validate_received_attachment_export_context(
        &self,
        context: &ReceivedAttachmentExportContext,
    ) -> Result<(), DesktopStateError> {
        let _operation = self.operations.write().await;
        if self.received_attachment_export_context_is_current(context) {
            Ok(())
        } else {
            Err(DesktopStateError::StateUnavailable)
        }
    }

    /// Called while holding the export's operations mutex, immediately before IO.
    pub(super) fn received_attachment_export_context_is_current(
        &self,
        context: &ReceivedAttachmentExportContext,
    ) -> bool {
        self.device_unlock_binding_is_current(&context.binding)
    }

    pub(crate) async fn attachment_content_safety(
        &self,
        target: StoredAttachmentThumbnailTarget,
    ) -> Result<AttachmentSafetyResponse, DesktopStateError> {
        let _lease = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        let _permit = ATTACHMENT_SAFETY_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        if self.event_account_id() != Some(account) {
            return Err(DesktopStateError::StateUnavailable);
        }
        let safety = match target {
            StoredAttachmentThumbnailTarget::DirectMessage {
                peer_account_id,
                delivery_id,
                content_id,
            } => {
                self.dm_attachment_safety(peer_account_id, delivery_id, content_id, None)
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
                    None,
                )
                .await?
            }
        };
        if self.event_account_id() != Some(account) {
            return Err(DesktopStateError::StateUnavailable);
        }
        Ok(AttachmentSafetyResponse {
            detected_type: safety.detected_type,
            dangerous: safety.dangerous,
            mismatch: safety.mismatch,
            preview_allowed: safety.preview_allowed,
            archive_risky: safety.archive_risky,
        })
    }

    pub(crate) async fn attachment_reveal_saved(
        &self,
        destination: String,
    ) -> Result<(), DesktopStateError> {
        let _lease = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, || {
                DesktopStateError::StateUnavailable
            })
            .await?;
        let path = crate::received_file_safety::saved_attachment_path(
            device.identity().account_id(),
            &destination,
        );
        let path = path?;
        tokio::task::spawn_blocking(move || {
            let metadata = std::fs::symlink_metadata(&path)
                .map_err(|_| DesktopStateError::SpaceAttachmentSourceUnavailable)?;
            if !metadata.is_file() {
                return Err(DesktopStateError::SpaceAttachmentSourceUnavailable);
            }
            #[cfg(all(feature = "gui", not(any(target_os = "android", target_os = "ios"))))]
            {
                tauri_plugin_opener::reveal_item_in_dir(path)
                    .map_err(|_| DesktopStateError::SpaceAttachmentSourceUnavailable)
            }
            #[cfg(any(not(feature = "gui"), target_os = "android", target_os = "ios"))]
            {
                let _ = path;
                Err(DesktopStateError::SpaceAttachmentSourceUnavailable)
            }
        })
        .await
        .map_err(|_| DesktopStateError::StateUnavailable)?
    }
}
