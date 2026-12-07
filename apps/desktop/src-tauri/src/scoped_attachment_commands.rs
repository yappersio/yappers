//! Scoped-room desktop commands for message attachments (ADR 0055 plan
//! slice S7b1c): beside `scoped_commands.rs`'s own S7b1a commands and
//! `scoped_settings_commands.rs`'s own S7b1b commands rather than folding
//! into either file. Each forwards straight to its `DesktopState` method;
//! see `state/scoped_attachments.rs` for the guards, DTOs and error
//! mapping. `scoped_export_attachment` is the one command here that talks
//! to the OS directly (the native folder picker), mirroring the legacy
//! `export_space_attachment` command's own desktop-only `cfg` shape exactly.
//! `scoped_preview_attachment` (plan slice T4) is the one command here that
//! answers with raw bytes rather than JSON.

use tauri::AppHandle;

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{
    ScopedAttachmentSelectionRef, ScopedCancelAttachmentResponse, ScopedExportAttachmentResponse,
    ScopedFetchAttachmentResponse, ScopedRetryAttachmentResponse, ScopedSendAttachmentsResponse,
};

/// `mentions`, the account ids the mention picker picked, are told of the
/// message as `scoped_send_message` tells them (FE-03).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn scoped_send_attachments(
    space_id: String,
    channel_id: String,
    text: Option<String>,
    reply_to: Option<String>,
    thread: Option<String>,
    mentions: Option<Vec<String>>,
    references: Option<Vec<crate::state::ScopedTextReferenceInput>>,
    attachment_selection: ScopedAttachmentSelectionRef,
    forwarded: Option<bool>,
    video_posters: Option<Vec<crate::state::VideoPosterInput>>,
    state: Active,
) -> Result<ScopedSendAttachmentsResponse, CommandError> {
    // Forwarding (the message menu's Forward) sends the caption and files alone, labelled.
    if forwarded == Some(true) {
        return state
            .scoped_forward_attachments(space_id, channel_id, text, attachment_selection)
            .await
            .map_err(Into::into);
    }
    state
        .scoped_send_attachments_with_posters(
            space_id,
            channel_id,
            text,
            reply_to,
            thread,
            mentions.unwrap_or_default(),
            references,
            attachment_selection,
            video_posters.unwrap_or_default(),
        )
        .await
        .map_err(Into::into)
}

/// No revision to emit: the scoped protocol carries no room-wide revision
/// at all (see `state/scoped_spaces.rs`'s own doc), and no other scoped
/// command -- including `scoped_fetch_space_avatar`, the closest
/// network-fetch precedent -- calls `emit_revision` either. See
/// `DesktopState::scoped_fetch_attachment`'s own doc and this slice's final
/// report for the full reasoning.
#[tauri::command]
pub async fn scoped_fetch_attachment(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    origin_operation_id: String,
    purpose: crate::state::attachment_safety::ReceivedAttachmentFetchPurpose,
    expected_metadata: crate::state::attachment_safety::ReceivedAttachmentExpectedMetadata,
    state: Active,
) -> Result<ScopedFetchAttachmentResponse, CommandError> {
    state
        .scoped_fetch_attachment(
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
            purpose,
            expected_metadata,
        )
        .await
        .map_err(Into::into)
}

/// Ends the wait of a Space file waiting for a holder (see
/// `DesktopState::scoped_cancel_attachment_wait`).
#[tauri::command]
pub async fn scoped_cancel_attachment_wait(
    space_id: String,
    channel_id: String,
    origin_operation_id: String,
    state: Active,
) -> Result<ScopedCancelAttachmentResponse, CommandError> {
    state
        .scoped_cancel_attachment_wait(space_id, channel_id, origin_operation_id)
        .map_err(Into::into)
}

/// Tries a Space file waiting for a holder again now (#212, see
/// `DesktopState::scoped_retry_attachment_wait`).
#[tauri::command]
pub async fn scoped_retry_attachment_wait(
    space_id: String,
    channel_id: String,
    origin_operation_id: String,
    state: Active,
) -> Result<ScopedRetryAttachmentResponse, CommandError> {
    state
        .scoped_retry_attachment_wait(space_id, channel_id, origin_operation_id)
        .map_err(Into::into)
}

/// Ends the running download of a Space file and its wait for a holder (see
/// `DesktopState::scoped_cancel_attachment_fetch`).
#[tauri::command]
pub async fn scoped_cancel_attachment_fetch(
    space_id: String,
    channel_id: String,
    origin_operation_id: String,
    state: Active,
) -> Result<ScopedCancelAttachmentResponse, CommandError> {
    state
        .scoped_cancel_attachment_fetch(space_id, channel_id, origin_operation_id)
        .await
        .map_err(Into::into)
}

/// Opens the native folder picker and exports the resolved attachment into
/// it, mirroring legacy `export_space_attachment`'s own desktop-only `cfg`
/// shape exactly (down to reusing that command's own
/// `SpaceAttachmentPickerUnavailable`/`SpaceAttachmentSourceUnavailable`
/// error codes for a failed or unavailable picker -- this slice's own brief
/// calls for "the same error legacy returns" here, not a new scoped-shaped
/// one). `Ok(None)` means the user cancelled the picker.
#[tauri::command]
pub async fn scoped_export_attachment(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    origin_operation_id: String,
    expected_metadata: crate::state::attachment_safety::ReceivedAttachmentExpectedMetadata,
    app: AppHandle,
    state: Active,
) -> Result<Option<ScopedExportAttachmentResponse>, CommandError> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use crate::state::DesktopStateError;
        use tauri_plugin_dialog::DialogExt;

        let picked = state
            .pick_received_attachment_destination(
                crate::state::attachment_thumbnails::StoredAttachmentThumbnailTarget::SpaceChannel {
                    space_id: space_id.clone(), channel_id: channel_id.clone(),
                    create_operation_id: create_operation_id.clone(), origin_operation_id: origin_operation_id.clone(),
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
            .scoped_export_attachment_with_context(
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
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
            crate::state::attachment_thumbnails::StoredAttachmentThumbnailTarget::SpaceChannel {
                space_id: space_id.clone(), channel_id: channel_id.clone(), create_operation_id: create_operation_id.clone(), origin_operation_id: origin_operation_id.clone(),
            }, expected_metadata, async { crate::received_file_safety::mobile_export_destination(&app).map(Some) },
        ).await?;
        let Some((context, folder)) = picked else {
            return Ok(None);
        };
        let result = state
            .scoped_export_attachment_with_context(
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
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

/// Returns a downloaded attachment's plaintext for the in-app viewer as raw
/// bytes: a [`tauri::ipc::Response`], which the webview receives as an
/// `ArrayBuffer` -- no JSON and no base64 -- and no file is written. Larger
/// than 100 MiB is `scoped_attachment_preview_too_large`, and an attachment
/// this device has not downloaded is `scoped_attachment_not_downloaded`; see
/// `DesktopState::scoped_preview_attachment`.
#[tauri::command]
pub async fn scoped_preview_attachment(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    origin_operation_id: String,
    state: Active,
) -> Result<tauri::ipc::Response, CommandError> {
    let bytes = state
        .scoped_preview_attachment(
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
        )
        .await?;
    Ok(tauri::ipc::Response::new(bytes))
}
