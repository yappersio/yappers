//! The commands the expressions probe adds (`orch::coverage::expressions`): GIPHY GIF references
//! and stickers in DMs and Space channels, and a Space's sticker pack and GIPHY rating, through
//! the same `DesktopState` calls the Tauri commands make. A GIF is a reference: nothing here
//! fetches from GIPHY.
//!
//! - `sticker_import { seed }`: imports a small seeded PNG as a personal sticker, as the
//!   webview's file input hands its bytes over: `{ stickerId, title, width, height,
//!   encodedBytes }`.
//! - `dm_send_gif { peer, gif }`, `dm_send_sticker { peer, stickerId, title, packId? }`: one DM
//!   each; `packId` names a published pack whose reference the sticker then carries.
//! - `sticker_pack_publish { packId, title, stickers }`, `sticker_pack_unpublish { packId }`,
//!   `sticker_pack_preview { source }`, `sticker_pack_copy { source }`: public sticker packs.
//! - `space_send_gif { spaceId, channelId, gif }`, `space_send_sticker { spaceId, channelId,
//!   sticker }` with `sticker` `{ kind: "personal", stickerId, title }` or `{ kind: "space",
//!   packItem }`.
//! - `dm_expressions { peer }` and `space_expressions { spaceId, channelId }`: the GIFs and
//!   stickers of the newest page, as `{ items: [{ id, gif, sticker }] }`.
//! - `dm_sticker_bytes { peer, deliveryId }` and `space_sticker_bytes { spaceId, channelId,
//!   createOperationId }`: the sticker's canonical bytes as this device verified them against
//!   the sticker's id: `{ bytes }`.
//! - `expressions_list`, `expressions_add`, `expressions_remove`, `giphy_rating`,
//!   `giphy_rating_set`: the Space pack and rating.

use std::sync::Arc;

use hub_desktop_lib::swarm_hooks::{
    GifInput, PublishStickerInput, StickerPackSourceInput, StickerSendInput,
};
use serde_json::{Value, json};

use super::{
    Bot, CmdError, CmdResult,
    view::{messages_of, str_field, to_json},
};

/// The expressions commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    Some(match cmd {
        "sticker_import" => sticker_import(bot, args).await,
        "dm_send_gif" => dm_send_gif(bot, args).await,
        "dm_send_sticker" => dm_send_sticker(bot, args).await,
        "space_send_gif" => space_send_gif(bot, args).await,
        "space_send_sticker" => space_send_sticker(bot, args).await,
        "dm_expressions" => dm_expressions(bot, args).await,
        "space_expressions" => space_expressions(bot, args).await,
        "dm_sticker_bytes" => dm_sticker_bytes(bot, args).await,
        "space_sticker_bytes" => space_sticker_bytes(bot, args).await,
        "expressions_list" => expressions_list(bot, args).await,
        "expressions_add" => expressions_add(bot, args).await,
        "expressions_remove" => expressions_remove(bot, args).await,
        "giphy_rating" => giphy_rating(bot, args).await,
        "giphy_rating_set" => giphy_rating_set(bot, args).await,
        "sticker_pack_publish" => sticker_pack_publish(bot, args).await,
        "sticker_pack_unpublish" => sticker_pack_unpublish(bot, args),
        "sticker_pack_preview" => sticker_pack_preview(bot, args).await,
        "sticker_pack_copy" => sticker_pack_copy(bot, args).await,
        _ => return None,
    })
}

fn string(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

fn input<T: serde::de::DeserializeOwned>(args: &Value, key: &str) -> Result<T, CmdError> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|error| CmdError::bad_args(format!("`{key}`: {error}")))
}

/// A 48 x 48 opaque PNG whose colours follow `seed`, so two seeds import as two stickers.
pub(super) fn seeded_png(seed: u64) -> Result<Vec<u8>, CmdError> {
    let [r, g, b, ..] = seed.to_le_bytes();
    let picture = image::RgbaImage::from_fn(48, 48, |x, y| {
        let shade = u8::try_from((x + y) % 48).unwrap_or(0);
        image::Rgba([r ^ shade, g.wrapping_add(shade), b, 255])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|error| CmdError::new("sticker_source", error.to_string()))?;
    Ok(bytes.into_inner())
}

async fn sticker_import(bot: &Arc<Bot>, args: &Value) -> CmdResult {
    let seed = args.get("seed").and_then(Value::as_u64).unwrap_or(1);
    let bytes = seeded_png(seed)?;
    let state = Arc::clone(&bot.state);
    let imported = tokio::task::spawn_blocking(move || state.expressions_store_sticker(&bytes))
        .await
        .map_err(|error| CmdError::new("sticker_import", error.to_string()))??;
    to_json(&imported)
}

async fn dm_send_gif(bot: &Bot, args: &Value) -> CmdResult {
    let gif: GifInput = input(args, "gif")?;
    to_json(
        &bot.state
            .send_direct_gif(string(args, "peer")?, gif, None)
            .await?,
    )
}

async fn dm_send_sticker(bot: &Bot, args: &Value) -> CmdResult {
    to_json(
        &bot.state
            .dm_send_sticker(
                string(args, "peer")?,
                string(args, "stickerId")?,
                string(args, "title")?,
                None,
                args.get("packId")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            )
            .await?,
    )
}

async fn sticker_pack_publish(bot: &Bot, args: &Value) -> CmdResult {
    let stickers: Vec<PublishStickerInput> = input(args, "stickers")?;
    to_json(
        &bot.state
            .sticker_pack_publish(string(args, "packId")?, string(args, "title")?, stickers)
            .await?,
    )
}

fn sticker_pack_unpublish(bot: &Bot, args: &Value) -> CmdResult {
    bot.state.sticker_pack_unpublish(&string(args, "packId")?)?;
    Ok(json!({}))
}

async fn sticker_pack_preview(bot: &Bot, args: &Value) -> CmdResult {
    let source: StickerPackSourceInput = input(args, "source")?;
    to_json(&bot.state.sticker_pack_preview(source).await?)
}

async fn sticker_pack_copy(bot: &Bot, args: &Value) -> CmdResult {
    let source: StickerPackSourceInput = input(args, "source")?;
    let copy_id = args
        .get("copyId")
        .and_then(Value::as_str)
        .unwrap_or("swarm-copy")
        .to_owned();
    to_json(&bot.state.sticker_pack_copy(source, copy_id).await?)
}

async fn space_send_gif(bot: &Bot, args: &Value) -> CmdResult {
    let gif: GifInput = input(args, "gif")?;
    to_json(
        &bot.state
            .scoped_send_gif(
                string(args, "spaceId")?,
                string(args, "channelId")?,
                gif,
                None,
                None,
            )
            .await?,
    )
}

async fn space_send_sticker(bot: &Bot, args: &Value) -> CmdResult {
    let sticker: StickerSendInput = input(args, "sticker")?;
    to_json(
        &bot.state
            .scoped_send_sticker(
                string(args, "spaceId")?,
                string(args, "channelId")?,
                sticker,
                None,
                None,
            )
            .await?,
    )
}

/// The GIFs and stickers among `messages`, by the id `key` names.
fn expression_items(messages: &[Value], key: &str, content: Option<&str>) -> Value {
    let items: Vec<Value> = messages
        .iter()
        .filter_map(|message| {
            let body = content.map_or(message, |field| &message[field]);
            let gif = body.get("gif").filter(|gif| !gif.is_null());
            let sticker = body.get("sticker").filter(|sticker| !sticker.is_null());
            (gif.is_some() || sticker.is_some()).then(|| {
                json!({
                    "id": str_field(message, key),
                    "direction": message.get("direction"),
                    "gif": gif,
                    "sticker": sticker,
                })
            })
        })
        .collect();
    json!({ "items": items })
}

async fn dm_expressions(bot: &Bot, args: &Value) -> CmdResult {
    let page = bot
        .state
        .conversation_page(string(args, "peer")?, None)
        .await?;
    Ok(expression_items(
        &messages_of(&to_json(&page)?),
        "deliveryId",
        None,
    ))
}

async fn space_expressions(bot: &Bot, args: &Value) -> CmdResult {
    let page = bot
        .state
        .scoped_channel_messages(
            string(args, "spaceId")?,
            string(args, "channelId")?,
            None,
            super::view::CHANNEL_PAGE,
        )
        .await?;
    Ok(expression_items(
        &messages_of(&to_json(&page)?),
        "createOperationId",
        Some("content"),
    ))
}

async fn dm_sticker_bytes(bot: &Bot, args: &Value) -> CmdResult {
    let bytes = bot
        .state
        .dm_sticker_bytes(string(args, "peer")?, string(args, "deliveryId")?)
        .await?;
    Ok(json!({ "bytes": bytes.len() }))
}

async fn space_sticker_bytes(bot: &Bot, args: &Value) -> CmdResult {
    let bytes = bot
        .state
        .scoped_sticker_bytes(
            string(args, "spaceId")?,
            string(args, "channelId")?,
            string(args, "createOperationId")?,
        )
        .await?;
    Ok(json!({ "bytes": bytes.len() }))
}

async fn expressions_list(bot: &Bot, args: &Value) -> CmdResult {
    to_json(
        &bot.state
            .scoped_expressions_list(&string(args, "spaceId")?)
            .await?,
    )
}

async fn expressions_add(bot: &Bot, args: &Value) -> CmdResult {
    to_json(
        &bot.state
            .scoped_expressions_add(
                string(args, "spaceId")?,
                string(args, "stickerId")?,
                string(args, "title")?,
            )
            .await?,
    )
}

async fn expressions_remove(bot: &Bot, args: &Value) -> CmdResult {
    let operation = bot
        .state
        .scoped_expressions_remove(string(args, "spaceId")?, string(args, "packItem")?)
        .await?;
    Ok(json!({ "operationId": operation }))
}

async fn giphy_rating(bot: &Bot, args: &Value) -> CmdResult {
    to_json(
        &bot.state
            .scoped_giphy_rating(&string(args, "spaceId")?)
            .await?,
    )
}

async fn giphy_rating_set(bot: &Bot, args: &Value) -> CmdResult {
    let operation = bot
        .state
        .scoped_giphy_rating_set(string(args, "spaceId")?, string(args, "rating")?)
        .await?;
    Ok(json!({ "operationId": operation }))
}
