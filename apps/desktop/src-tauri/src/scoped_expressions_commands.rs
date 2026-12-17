//! Desktop commands for personal stickers, the Space sticker pack and the
//! Space's GIPHY rating (test round 1, GIFs, design slices D5, D8 and D2).
//! Each forwards straight to its `DesktopState` method; a picked picture
//! arrives as bytes from the WebView's own file input. See
//! `state/scoped_expressions.rs` for the guards, DTOs and error mapping.

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{
    ScopedExpressionsListResponse, ScopedGiphyRatingResponse, ScopedMessageSentResponse,
    StickerSendInput, StoredStickerDto,
};

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoreStickerRequest {
    #[serde(default)]
    preview: Option<bool>,
}

/// Stores sticker bytes the renderer holds (a built-in, received or linked
/// pack's sticker) as a personal sticker, through the import pipeline; with
/// `preview`, only for a look before Save (the add sticker dialog). The bytes
/// cross IPC raw (or base64 on a mobile WebView without a raw body), never as
/// JSON numbers.
#[tauri::command]
pub async fn expressions_store_sticker(
    request: tauri::ipc::Request<'_>,
    state: Active,
) -> Result<StoredStickerDto, CommandError> {
    let (meta, bytes) = crate::ipc_binary::parse_binary::<StoreStickerRequest>(
        &request,
        hub_app::STICKER_SOURCE_MAX_BYTES as usize,
    )
    .ok_or_else(|| CommandError::from_code("scoped_invalid_input"))?;
    tauri::async_runtime::spawn_blocking(move || {
        if meta.preview == Some(true) {
            state.expressions_preview_sticker(&bytes)
        } else {
            state.expressions_store_sticker(&bytes)
        }
    })
    .await
    .map_err(|_| {
        CommandError::from(crate::state::DesktopStateError::Scoped(
            crate::state::ScopedErrorKind::ExpressionsUnavailable,
        ))
    })?
    .map_err(Into::into)
}

/// A sticker pack zip the person picked, opened for import (see `sticker_pack_file.rs`): the
/// request's raw body, or one base64 string in `archive` where the webview has no raw body
/// (Android). Answers a token for the reads and the pack's manifest, as the link preview does.
#[tauri::command]
pub async fn sticker_pack_file_open(
    request: tauri::ipc::Request<'_>,
    _state: Active,
) -> Result<PackFilePreview, CommandError> {
    let bytes = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.clone(),
        tauri::ipc::InvokeBody::Json(value) => crate::commands::json_body_bytes(
            value,
            "archive",
            crate::sticker_pack_file::PACK_ARCHIVE_MAX_BYTES,
        )
        .ok_or_else(|| {
            CommandError::from_code(crate::sticker_pack_link::PackLinkError::NotAPack.code())
        })?,
    };
    crate::sticker_pack_file::open_pack(bytes)
        .await
        .map(|(token, manifest)| PackFilePreview { token, manifest })
        .map_err(|error| CommandError::from_code(error.code()))
}

/// What opening a pack file answers: the token its reads name, and its manifest.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackFilePreview {
    token: String,
    manifest: crate::sticker_pack_link::PackLinkManifest,
}

/// One image of the open pack file, converted into a canonical sticker.
#[tauri::command]
pub async fn sticker_pack_file_sticker(
    token: String,
    file: String,
    _state: Active,
) -> Result<tauri::ipc::Response, CommandError> {
    crate::sticker_pack_file::pack_sticker(&token, &file)
        .await
        .map(|sticker| tauri::ipc::Response::new(sticker.bytes))
        .map_err(|error| CommandError::from_code(error.code()))
}

/// Forgets the open pack file (after Add, Cancel or closing the dialog).
#[tauri::command]
pub async fn sticker_pack_file_close(token: String, _state: Active) -> Result<(), CommandError> {
    crate::sticker_pack_file::close_pack(&token);
    Ok(())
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
) -> Result<tauri::ipc::Response, CommandError> {
    let source = crate::sticker_pack_link::HttpsPackSource::new()
        .map_err(|error| CommandError::from_code(error.code()))?;
    crate::sticker_pack_link::fetch_sticker(&source, &link, &file)
        .await
        .map(|sticker| tauri::ipc::Response::new(sticker.bytes))
        .map_err(|error| CommandError::from_code(error.code()))
}

/// Publishes one of this account's packs: signs and stores its manifest.
#[tauri::command]
pub async fn sticker_pack_publish(
    pack_id: String,
    title: String,
    stickers: Vec<crate::state::PublishStickerInput>,
    state: Active,
) -> Result<crate::state::StickerPackPublishedDto, CommandError> {
    state
        .sticker_pack_publish(pack_id, title, stickers)
        .await
        .map_err(Into::into)
}

/// Makes one of this account's packs private: its manifest is deleted.
#[tauri::command]
pub async fn sticker_pack_unpublish(pack_id: String, state: Active) -> Result<(), CommandError> {
    state.sticker_pack_unpublish(&pack_id).map_err(Into::into)
}

/// The title and size of the public pack a received sticker names, from
/// its verified manifest alone.
#[tauri::command]
pub async fn sticker_pack_preview(
    source: crate::state::StickerPackSourceInput,
    state: Active,
) -> Result<crate::state::StickerPackPreviewDto, CommandError> {
    state.sticker_pack_preview(source).await.map_err(Into::into)
}

/// Copies the public pack a received sticker names into this account;
/// `copy_id` names the copy for its progress and cancel.
#[tauri::command]
pub async fn sticker_pack_copy(
    source: crate::state::StickerPackSourceInput,
    copy_id: String,
    state: Active,
) -> Result<crate::state::CopiedStickerPackDto, CommandError> {
    state
        .sticker_pack_copy(source, copy_id)
        .await
        .map_err(Into::into)
}

/// How far the pack copy `copy_id` is: `{ done, total }`, or null once it ended.
#[tauri::command]
pub async fn sticker_pack_copy_progress(
    copy_id: String,
    state: Active,
) -> Result<Option<crate::state::StickerPackCopyProgressDto>, CommandError> {
    Ok(state.sticker_pack_copy_progress(&copy_id))
}

/// Stops the pack copy `copy_id`, the request in flight included.
#[tauri::command]
pub async fn sticker_pack_copy_cancel(copy_id: String, state: Active) -> Result<(), CommandError> {
    state.sticker_pack_copy_cancel(&copy_id);
    Ok(())
}

/// Forgets a copied public pack: this device stops serving it.
#[tauri::command]
pub async fn sticker_pack_forget(manifest_hash: String, state: Active) -> Result<(), CommandError> {
    state
        .sticker_pack_forget(&manifest_hash)
        .map_err(Into::into)
}

#[tauri::command]
pub async fn expressions_delete(sticker_id: String, state: Active) -> Result<(), CommandError> {
    state.expressions_delete(&sticker_id).map_err(Into::into)
}

/// One personal sticker's canonical WebP, for a picker tile: raw bytes (an
/// `ArrayBuffer` in the webview), not a JSON number array.
#[tauri::command]
pub async fn expressions_sticker_bytes(
    sticker_id: String,
    state: Active,
) -> Result<tauri::ipc::Response, CommandError> {
    state
        .expressions_sticker_bytes(&sticker_id)
        .map(tauri::ipc::Response::new)
        .map_err(Into::into)
}

/// One Space sticker message's canonical WebP, checked against its id
/// (review H2), as raw bytes.
#[tauri::command]
pub async fn scoped_sticker_bytes(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    state: Active,
) -> Result<tauri::ipc::Response, CommandError> {
    state
        .scoped_sticker_bytes(space_id, channel_id, create_operation_id)
        .await
        .map(tauri::ipc::Response::new)
        .map_err(Into::into)
}

/// Sends a personal sticker or a Space pack item as its own message.
#[tauri::command]
pub async fn scoped_send_sticker(
    space_id: String,
    channel_id: String,
    sticker: StickerSendInput,
    reply_to: Option<String>,
    thread: Option<String>,
    forwarded: Option<bool>,
    state: Active,
) -> Result<ScopedMessageSentResponse, CommandError> {
    state
        .scoped_send_sticker_labelled(
            space_id,
            channel_id,
            sticker,
            reply_to,
            thread,
            forwarded.unwrap_or(false),
        )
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
) -> Result<tauri::ipc::Response, CommandError> {
    state
        .scoped_expressions_item_bytes(space_id, pack_item)
        .await
        .map(tauri::ipc::Response::new)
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
