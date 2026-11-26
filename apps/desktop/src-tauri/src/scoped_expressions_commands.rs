//! Desktop commands for personal stickers, the Space sticker pack and the
//! Space's GIPHY rating (test round 1, GIFs, design slices D5, D8 and D2).
//! Each forwards straight to its `DesktopState` method; `expressions_import`
//! is the one command here that opens the native file picker. See
//! `state/scoped_expressions.rs` for the guards, DTOs and error mapping.

use tauri::AppHandle;

use crate::account_host::Active;
use crate::commands::CommandError;
use crate::state::{
    ExpressionsStickerDto, ScopedExpressionsListResponse, ScopedGiphyRatingResponse,
    ScopedMessageSentResponse, StickerSendInput,
};

/// Imports the picture the user picks as a personal sticker. `None` means
/// the picker was cancelled.
#[tauri::command]
pub async fn expressions_import(
    app: AppHandle,
    state: Active,
) -> Result<Option<ExpressionsStickerDto>, CommandError> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_dialog::DialogExt;

        let selected =
            tokio::task::spawn_blocking(move || app.dialog().file().blocking_pick_file())
                .await
                .map_err(|_| {
                    CommandError::from(crate::state::DesktopStateError::Scoped(
                        crate::state::ScopedErrorKind::ExpressionsUnavailable,
                    ))
                })?;
        let Some(selected) = selected else {
            return Ok(None);
        };
        let path = selected.into_path().map_err(|_| {
            CommandError::from(crate::state::DesktopStateError::Scoped(
                crate::state::ScopedErrorKind::ExpressionsUnavailable,
            ))
        })?;
        // Review M6: the read, bounded decode, resize and lossless encode
        // run on the blocking pool, never on an async worker.
        tauri::async_runtime::spawn_blocking(move || state.expressions_import(&path))
            .await
            .map_err(|_| {
                CommandError::from(crate::state::DesktopStateError::Scoped(
                    crate::state::ScopedErrorKind::ExpressionsUnavailable,
                ))
            })?
            .map(Some)
            .map_err(Into::into)
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, state);
        Err(crate::state::DesktopStateError::Scoped(
            crate::state::ScopedErrorKind::ExpressionsUnavailable,
        )
        .into())
    }
}

/// Stores sticker bytes the renderer holds (a built-in, received or linked
/// pack's sticker) as a personal sticker, through the import pipeline.
#[tauri::command]
pub async fn expressions_store_sticker(
    bytes: Vec<u8>,
    state: Active,
) -> Result<ExpressionsStickerDto, CommandError> {
    tauri::async_runtime::spawn_blocking(move || state.expressions_store_sticker(&bytes))
        .await
        .map_err(|_| {
            CommandError::from(crate::state::DesktopStateError::Scoped(
                crate::state::ScopedErrorKind::ExpressionsUnavailable,
            ))
        })?
        .map_err(Into::into)
}

/// The manifest of the sticker pack a link names (see `sticker_pack_link.rs`).
#[tauri::command]
pub async fn sticker_pack_link_preview(
    link: String,
    _state: Active,
) -> Result<crate::sticker_pack_link::PackLinkPreview, CommandError> {
    let source = crate::sticker_pack_link::HttpsPackSource::new()
        .map_err(|error| CommandError::from_code(error.code()))?;
    crate::sticker_pack_link::fetch_manifest(&source, &link)
        .await
        .map(
            |(url, manifest)| crate::sticker_pack_link::PackLinkPreview {
                host: url.host_str().unwrap_or_default().to_owned(),
                manifest,
            },
        )
        .map_err(|error| CommandError::from_code(error.code()))
}

/// One image of the pack a link names, converted into a canonical sticker.
#[tauri::command]
pub async fn sticker_pack_link_sticker(
    link: String,
    file: String,
    _state: Active,
) -> Result<Vec<u8>, CommandError> {
    let source = crate::sticker_pack_link::HttpsPackSource::new()
        .map_err(|error| CommandError::from_code(error.code()))?;
    crate::sticker_pack_link::fetch_sticker(&source, &link, &file)
        .await
        .map(|sticker| sticker.bytes)
        .map_err(|error| CommandError::from_code(error.code()))
}

#[tauri::command]
pub async fn expressions_delete(sticker_id: String, state: Active) -> Result<(), CommandError> {
    state.expressions_delete(&sticker_id).map_err(Into::into)
}

/// One personal sticker's canonical WebP, for a picker tile.
#[tauri::command]
pub async fn expressions_sticker_bytes(
    sticker_id: String,
    state: Active,
) -> Result<Vec<u8>, CommandError> {
    state
        .expressions_sticker_bytes(&sticker_id)
        .map_err(Into::into)
}

/// One Space sticker message's canonical WebP, checked against its id
/// (review H2).
#[tauri::command]
pub async fn scoped_sticker_bytes(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    state: Active,
) -> Result<Vec<u8>, CommandError> {
    state
        .scoped_sticker_bytes(space_id, channel_id, create_operation_id)
        .await
        .map_err(Into::into)
}

/// Sends a personal sticker or a Space pack item as its own message.
#[tauri::command]
pub async fn scoped_send_sticker(
    space_id: String,
    channel_id: String,
    sticker: StickerSendInput,
    reply_to: Option<String>,
    state: Active,
) -> Result<ScopedMessageSentResponse, CommandError> {
    state
        .scoped_send_sticker(space_id, channel_id, sticker, reply_to)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_expressions_list(
    space_id: String,
    state: Active,
) -> Result<ScopedExpressionsListResponse, CommandError> {
    state
        .scoped_expressions_list(&space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_expressions_item_bytes(
    space_id: String,
    pack_item: String,
    state: Active,
) -> Result<Vec<u8>, CommandError> {
    state
        .scoped_expressions_item_bytes(space_id, pack_item)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_expressions_add(
    space_id: String,
    sticker_id: String,
    title: String,
    state: Active,
) -> Result<ScopedMessageSentResponse, CommandError> {
    state
        .scoped_expressions_add(space_id, sticker_id, title)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_expressions_remove(
    space_id: String,
    pack_item: String,
    state: Active,
) -> Result<String, CommandError> {
    state
        .scoped_expressions_remove(space_id, pack_item)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_giphy_rating(
    space_id: String,
    state: Active,
) -> Result<ScopedGiphyRatingResponse, CommandError> {
    state
        .scoped_giphy_rating(&space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_giphy_rating_set(
    space_id: String,
    rating: String,
    state: Active,
) -> Result<String, CommandError> {
    state
        .scoped_giphy_rating_set(space_id, rating)
        .await
        .map_err(Into::into)
}
