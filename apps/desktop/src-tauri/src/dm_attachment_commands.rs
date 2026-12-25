//! DM files (test round 1, T29h) and shared content (T23) as Tauri commands.
//! Each forwards to its `DesktopState` method in `state/dm_attachments.rs`,
//! which holds the guards, DTOs and error codes. The picker commands open
//! the native file picker exactly as `pick_space_attachments` does and bind
//! the selection to one conversation; `dm_export_attachment` opens the
//! native folder picker as `scoped_export_attachment` does; and
//! `dm_preview_attachment` answers with raw bytes rather than JSON.

use tauri::AppHandle;

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::commands::{RemoveSpaceAttachmentSelectionFileResponse, emit_dm_result};
use crate::state::{
    AttachmentDownloadProgress, DesktopStateError, DiscardSpaceAttachmentSelectionResponse,
    DmAttachmentSelectionRef, DmExportAttachmentResponse, DmFetchAttachmentResponse,
    DmPhotoDownloads, DmSharedContentResponse, PacketDeliveryResponse,
    PickSpaceAttachmentsResponse, ScopedSharedContentResponse,
};

/// Opens the native file picker and holds the picked files as a selection
/// for the conversation with `peer_account_id`. `Ok(None)` means the user
/// cancelled the picker.
#[tauri::command]
pub async fn pick_dm_attachments(
    peer_account_id: String,
    app: AppHandle,
    state: Active,
) -> Result<Option<PickSpaceAttachmentsResponse>, CommandError> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_dialog::DialogExt;

        let selected =
            tokio::task::spawn_blocking(move || app.dialog().file().blocking_pick_files())
                .await
                .map_err(|_| {
                    CommandError::from(DesktopStateError::SpaceAttachmentPickerUnavailable)
                })?;
        let Some(selected) = selected else {
            return Ok(None);
        };
        let paths = selected
            .into_iter()
            .map(|path| {
                path.into_path().map_err(|_| {
                    CommandError::from(DesktopStateError::SpaceAttachmentSourceUnavailable)
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        state
            .register_dm_attachment_selection(peer_account_id, paths)
            .map(Some)
            .map_err(Into::into)
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (peer_account_id, app, state);
        Err(DesktopStateError::SpaceAttachmentPickerUnavailable.into())
    }
}

#[tauri::command]
pub fn discard_dm_attachment_selection(
    peer_account_id: String,
    selection_token: String,
    state: Active,
) -> Result<DiscardSpaceAttachmentSelectionResponse, CommandError> {
    state
        .discard_dm_attachment_selection(peer_account_id, selection_token)
        .map_err(Into::into)
}

#[tauri::command]
pub fn remove_dm_attachment_selection_file(
    peer_account_id: String,
    selection_token: String,
    attachment_index: u32,
    expected_selection_generation: u32,
    state: Active,
) -> Result<RemoveSpaceAttachmentSelectionFileResponse, CommandError> {
    state
        .remove_dm_attachment_selection_file(
            peer_account_id,
            selection_token,
            attachment_index,
            expected_selection_generation,
        )
        .map(|selection| RemoveSpaceAttachmentSelectionFileResponse { selection })
        .map_err(Into::into)
}

/// Sends the selected files to `peer_account_id` with `text` as their
/// caption, answering the DM delivered as `reply_to` when given; emits the
/// new revision as `send_direct_message` does.
#[tauri::command]
#[allow(
    clippy::too_many_arguments,
    reason = "Tauri injects AppHandle and Active alongside six top-level fields from dmAttachmentsBridge.ts. Grouping those fields would change the JavaScript payload."
)]
pub async fn dm_send_attachments(
    peer_account_id: String,
    text: Option<String>,
    reply_to: Option<String>,
    attachment_selection: DmAttachmentSelectionRef,
    forwarded: Option<bool>,
    video_posters: Option<Vec<crate::state::VideoPosterInput>>,
    app: AppHandle,
    state: Active,
) -> Result<PacketDeliveryResponse, CommandError> {
    let result = state
        .dm_send_attachments_labelled(
            peer_account_id,
            text,
            reply_to,
            attachment_selection,
            forwarded.unwrap_or(false),
            video_posters.unwrap_or_default(),
        )
        .await;
    emit_dm_result(&app, &state, result)
}

#[tauri::command]
pub async fn dm_fetch_attachment(
    peer_account_id: String,
    delivery_id: String,
    content_id: String,
    purpose: crate::state::attachment_safety::ReceivedAttachmentFetchPurpose,
    expected_metadata: crate::state::attachment_safety::ReceivedAttachmentExpectedMetadata,
    state: Active,
) -> Result<DmFetchAttachmentResponse, CommandError> {
    state
        .dm_fetch_attachment(
            peer_account_id,
            delivery_id,
            content_id,
            purpose,
            expected_metadata,
        )
        .await
        .map_err(Into::into)
}

/// Opens the native folder picker and saves the file into it. `Ok(None)`
/// means the user cancelled the picker.
#[tauri::command]
pub async fn dm_export_attachment(
    peer_account_id: String,
    delivery_id: String,
    content_id: String,
    expected_metadata: crate::state::attachment_safety::ReceivedAttachmentExpectedMetadata,
    app: AppHandle,
    state: Active,
) -> Result<Option<DmExportAttachmentResponse>, CommandError> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_dialog::DialogExt;

        let picked = state
            .pick_received_attachment_destination(
                crate::state::attachment_thumbnails::StoredAttachmentThumbnailTarget::DirectMessage {
                    peer_account_id: peer_account_id.clone(), delivery_id: delivery_id.clone(), content_id: content_id.clone(),
                }, expected_metadata, async move {
                let selected =
                    tokio::task::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
                        .await
                        .map_err(|_| DesktopStateError::SpaceAttachmentPickerUnavailable)?;
                selected
                    .map(|selected| {
                        selected
                            .into_path()
                            .map_err(|_| DesktopStateError::SpaceAttachmentSourceUnavailable)
                    })
                    .transpose()
            })
            .await?;
        let Some((context, destination_parent)) = picked else {
            return Ok(None);
        };
        return state
            .dm_export_attachment_with_context(
                peer_account_id,
                delivery_id,
                content_id,
                destination_parent,
                Some(context),
            )
            .await
            .map(Some)
            .map_err(Into::into);
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let picked = state.pick_received_attachment_destination(
            crate::state::attachment_thumbnails::StoredAttachmentThumbnailTarget::DirectMessage {
                peer_account_id: peer_account_id.clone(), delivery_id: delivery_id.clone(), content_id: content_id.clone(),
            }, expected_metadata, async { crate::received_file_safety::mobile_export_destination(&app).map(Some) },
        ).await?;
        let Some((context, folder)) = picked else {
            return Ok(None);
        };
        let result = state
            .dm_export_attachment_with_context(
                peer_account_id,
                delivery_id,
                content_id,
                folder.clone(),
                Some(context),
            )
            .await;
        if result.is_err() {
            let _ = std::fs::remove_dir(&folder);
        }
        result.map(Some).map_err(Into::into)
    }
}

/// A downloaded DM file's plaintext for the in-app viewer as raw bytes: a
/// [`tauri::ipc::Response`], which the webview receives as an `ArrayBuffer`.
/// `dm_attachment_not_downloaded` before it is fetched, and
/// `dm_attachment_preview_too_large` past 100 MiB.
#[tauri::command]
pub async fn dm_preview_attachment(
    peer_account_id: String,
    delivery_id: String,
    content_id: String,
    state: Active,
) -> Result<tauri::ipc::Response, CommandError> {
    let bytes = state
        .dm_preview_attachment(peer_account_id, delivery_id, content_id)
        .await?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// One page of a DM conversation's media, files or links (test round 1,
/// T23).
#[tauri::command]
pub async fn dm_shared_content(
    peer_account_id: String,
    kind: String,
    before_seq: Option<String>,
    limit: u32,
    state: Active,
) -> Result<DmSharedContentResponse, CommandError> {
    state
        .dm_shared_content(peer_account_id, kind, before_seq, limit)
        .await
        .map_err(Into::into)
}

/// One page of a Space channel's media, files or links (test round 1, T23).
#[tauri::command]
pub async fn scoped_shared_content(
    space_id: String,
    channel_id: String,
    kind: String,
    before: Option<String>,
    limit: u32,
    state: Active,
) -> Result<ScopedSharedContentResponse, CommandError> {
    state
        .scoped_shared_content(space_id, channel_id, kind, before, limit)
        .await
        .map_err(Into::into)
}

/// The attachment downloads running now and how far each got (test 0.0.1 #10).
#[tauri::command]
pub async fn attachment_download_progress(
    state: Active,
) -> Result<Vec<AttachmentDownloadProgress>, CommandError> {
    Ok(state.attachment_download_progress().await)
}

/// Local IPC only; handle is bound to the active desktop/network/device and archived DM selectors.
#[tauri::command]
pub async fn dm_cancel_attachment_fetch(
    peer_account_id: String,
    delivery_id: String,
    content_id: String,
    fetch_cancel_id: String,
    state: Active,
) -> Result<bool, CommandError> {
    state
        .dm_cancel_attachment_fetch(peer_account_id, delivery_id, content_id, fetch_cancel_id)
        .await
        .map_err(Into::into)
}

/// Ends the wait of a file waiting for a holder, and its retry in flight: the conversation reads
/// it `not_downloaded` again. Whether it waited.
#[tauri::command]
pub async fn dm_cancel_attachment_wait(
    peer_account_id: String,
    delivery_id: String,
    content_id: String,
    state: Active,
) -> Result<bool, CommandError> {
    state
        .dm_cancel_attachment_wait(&peer_account_id, &delivery_id, &content_id)
        .map_err(Into::into)
}

/// The webview reports what the reader's photo choice and the transport allow now.
#[tauri::command]
pub async fn set_dm_photo_downloads(
    choice: DmPhotoDownloads,
    state: Active,
) -> Result<(), CommandError> {
    state.set_dm_photo_downloads(choice);
    Ok(())
}
