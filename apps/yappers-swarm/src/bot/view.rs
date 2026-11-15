//! Reading a device's view: whole conversations and channels page by page,
//! and one item found again by its marker.

use serde_json::{Value, json};

use super::{Bot, CmdError, watcher::Location};
use crate::nonce;

/// Messages per channel page the bot reads.
pub const CHANNEL_PAGE: usize = 100;

pub fn to_json(value: &impl serde::Serialize) -> Result<Value, CmdError> {
    serde_json::to_value(value).map_err(|error| CmdError::new("serialize", error.to_string()))
}

pub fn messages_of(page: &Value) -> Vec<Value> {
    page.get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The text of a DM, or of an available channel message.
pub fn message_text(message: &Value) -> Option<&str> {
    if let Some(content) = message.get("content") {
        if content.get("kind").and_then(Value::as_str) == Some("available") {
            return content.get("text").and_then(Value::as_str);
        }
        return None;
    }
    message.get("text").and_then(Value::as_str)
}

pub fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Up to `max_pages` pages of the conversation with `peer`, newest first.
/// `stop` is asked after each page whether to read on.
pub async fn conversation_pages(
    bot: &Bot,
    peer: &str,
    max_pages: usize,
    stop: impl FnMut(&[Value]) -> bool,
) -> Result<(Vec<Value>, bool), CmdError> {
    conversation_pages_from(bot, peer, max_pages, &mut None, stop).await
}

/// Advances only after a successful page; an error preserves the retry cursor.
pub async fn conversation_pages_from(
    bot: &Bot,
    peer: &str,
    max_pages: usize,
    before: &mut Option<String>,
    mut stop: impl FnMut(&[Value]) -> bool,
) -> Result<(Vec<Value>, bool), CmdError> {
    let mut messages = Vec::new();
    for _ in 0..max_pages {
        let page = bot
            .state
            .conversation_page(peer.to_owned(), before.clone())
            .await?;
        let page = to_json(&page)?;
        let batch = messages_of(&page);
        let done = stop(&batch);
        messages.extend(batch);
        *before = str_field(&page, "nextBeforeSeq").map(str::to_owned);
        if before.is_none() {
            return Ok((messages, true));
        }
        if done {
            return Ok((messages, false));
        }
    }
    Ok((messages, before.is_none()))
}

/// Up to `max_pages` pages of a channel, newest first.
pub async fn channel_pages(
    bot: &Bot,
    space: &str,
    channel: &str,
    max_pages: usize,
    stop: impl FnMut(&[Value]) -> bool,
) -> Result<(Vec<Value>, bool), CmdError> {
    channel_pages_from(bot, space, channel, max_pages, &mut None, stop).await
}

/// Advances only after a successful page; an error preserves the retry cursor.
pub async fn channel_pages_from(
    bot: &Bot,
    space: &str,
    channel: &str,
    max_pages: usize,
    before: &mut Option<String>,
    mut stop: impl FnMut(&[Value]) -> bool,
) -> Result<(Vec<Value>, bool), CmdError> {
    let mut messages = Vec::new();
    for _ in 0..max_pages {
        let page = bot
            .state
            .scoped_channel_messages(
                space.to_owned(),
                channel.to_owned(),
                before.clone(),
                CHANNEL_PAGE,
            )
            .await?;
        let page = to_json(&page)?;
        let batch = messages_of(&page);
        let done = stop(&batch);
        messages.extend(batch);
        *before = str_field(&page, "nextCursor").map(str::to_owned);
        if before.is_none() {
            return Ok((messages, true));
        }
        if done {
            return Ok((messages, false));
        }
    }
    Ok((messages, before.is_none()))
}

fn carries(message: &Value, wanted: &str) -> bool {
    message_text(message)
        .and_then(nonce::item_of)
        .is_some_and(|found| found == wanted)
}

/// The DM carrying `wanted` in the conversation with `peer`, as this device
/// shows it now.
pub async fn find_dm(bot: &Bot, peer: &str, wanted: &str) -> Result<Value, CmdError> {
    if let Some(Location::Dm { delivery_id, .. }) = bot.watcher.location(wanted) {
        let around = bot
            .state
            .conversation_page_around(peer.to_owned(), delivery_id.clone())
            .await;
        if let Ok(around) = around {
            let around = to_json(&around)?;
            if let Some(message) = messages_of(&around).into_iter().find(|message| {
                str_field(message, "deliveryId") == Some(delivery_id.as_str())
                    && carries(message, wanted)
            }) {
                return Ok(message);
            }
        }
    }
    let (messages, _) = conversation_pages(bot, peer, 60, |batch| {
        batch.iter().any(|message| carries(message, wanted))
    })
    .await?;
    let found = messages
        .into_iter()
        .find(|message| carries(message, wanted))
        .ok_or_else(|| CmdError::new("nonce_not_found", format!("no DM carries {wanted}")))?;
    bot.watcher.note_dm(peer, &found);
    Ok(found)
}

/// How many messages in the conversation with `peer` carry `wanted`, so a probe can tell one
/// delivery from a duplicate.
pub async fn count_dm(bot: &Bot, peer: &str, wanted: &str) -> Result<Value, CmdError> {
    let (messages, complete) = conversation_pages(bot, peer, 1_000, |batch| {
        batch.iter().any(|message| carries(message, wanted))
    })
    .await?;
    let count = messages
        .iter()
        .filter(|message| carries(message, wanted))
        .count();
    Ok(json!({ "count": count, "complete": complete }))
}

/// The channel message carrying `wanted`, as this device shows it now.
pub async fn find_space_message(
    bot: &Bot,
    space: &str,
    channel: &str,
    wanted: &str,
) -> Result<Value, CmdError> {
    if let Some(Location::Space {
        create_operation_id,
        ..
    }) = bot.watcher.location(wanted)
    {
        let around = bot
            .state
            .scoped_channel_messages_around(
                space.to_owned(),
                channel.to_owned(),
                create_operation_id.clone(),
                20,
            )
            .await;
        if let Ok(around) = around {
            let around = to_json(&around)?;
            if let Some(message) = messages_of(&around).into_iter().find(|message| {
                str_field(message, "createOperationId") == Some(create_operation_id.as_str())
                    && carries(message, wanted)
            }) {
                return Ok(message);
            }
        }
    }
    let (messages, _) = channel_pages(bot, space, channel, 40, |batch| {
        batch.iter().any(|message| carries(message, wanted))
    })
    .await?;
    let found = messages
        .into_iter()
        .find(|message| carries(message, wanted))
        .ok_or_else(|| {
            CmdError::new(
                "nonce_not_found",
                format!("no channel message carries {wanted}"),
            )
        })?;
    bot.watcher.note_space(space, channel, &found);
    Ok(found)
}

/// The text channels of `space` as `(channel id, name)`.
pub async fn text_channels(bot: &Bot, space: &str) -> Result<Vec<(String, String)>, CmdError> {
    let channels = bot.state.scoped_space_channels(space.to_owned()).await?;
    let channels = to_json(&channels)?;
    Ok(channels
        .get("channels")
        .and_then(Value::as_array)
        .map(|channels| {
            channels
                .iter()
                .filter(|channel| str_field(channel, "channelType") == Some("text"))
                .filter_map(|channel| {
                    Some((
                        str_field(channel, "channelId")?.to_owned(),
                        str_field(channel, "name").unwrap_or_default().to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default())
}
