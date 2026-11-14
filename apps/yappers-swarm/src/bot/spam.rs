//! The commands the spam vectors add (P-SPAM-DEFENSE-2 section 5): the
//! modified-client switches a spammer bot turns on, the settings and
//! moderation the honest bots use against it, and compact reads of what a
//! device shows. Every command is the `DesktopState` call the matching
//! Tauri command makes, except `spam_modified_client`, which sets hub-app's
//! test-only switches (`swarm_hooks::modified_client`).

use std::sync::Arc;

use hub_desktop_lib::swarm_hooks::{FriendRequestSourcesDto, modified_client};
use serde_json::{Value, json};

use super::{
    Bot, CmdError, CmdResult,
    view::{self, message_text, str_field, to_json},
};
use crate::nonce;

/// The spam commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    let get = |key: &str| -> Result<String, CmdError> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
    };
    let number = |key: &str, default: u64| args.get(key).and_then(Value::as_u64).unwrap_or(default);
    Some(match cmd {
        "spam_modified_client" => {
            let flags = u8::try_from(number("flags", 0)).unwrap_or(0);
            modified_client::set_modified_client(flags);
            tracing::warn!(target: "swarm", flags, "modified-client switches set");
            Ok(json!({ "flags": modified_client::modified_client() }))
        }
        "spam_request_sources" => request_sources(bot, args),
        "spam_join_guard" => {
            async { to_json(&bot.state.scoped_join_guard(get("spaceId")?).await?) }.await
        }
        "spam_new_member_wait" => {
            async {
                let minutes = u32::try_from(number("minutes", 0)).unwrap_or(u32::MAX);
                to_json(
                    &bot.state
                        .scoped_set_new_member_wait(get("spaceId")?, minutes)
                        .await?,
                )
            }
            .await
        }
        "spam_slow_mode" => {
            async {
                let seconds = u32::try_from(number("seconds", 0)).unwrap_or(u32::MAX);
                to_json(
                    &bot.state
                        .scoped_set_slow_mode(get("spaceId")?, get("channelId")?, seconds)
                        .await?,
                )
            }
            .await
        }
        "spam_ban" => {
            async {
                let purge = args.get("purge").and_then(Value::as_str).map(str::to_owned);
                to_json(
                    &bot.state
                        .scoped_ban_member(get("spaceId")?, get("accountId")?, purge)
                        .await?,
                )
            }
            .await
        }
        "spam_deny_request" => {
            async {
                to_json(
                    &bot.state
                        .scoped_deny_join_request(get("spaceId")?, get("requester")?)
                        .await?,
                )
            }
            .await
        }
        "spam_request_from_space" => {
            async {
                let response = bot
                    .state
                    .request_friend_from_space(
                        get("spaceId")?,
                        get("accountId")?,
                        get("displayName")?,
                    )
                    .await?;
                let response = to_json(&response)?;
                Ok(json!({
                    "requestId": response["requestId"],
                    "deliveryPath": response["deliveryPath"],
                    "receiptVerified": response["receiptVerified"],
                }))
            }
            .await
        }
        "spam_channel_tail" => channel_tail(bot, args).await,
        "spam_conversation" => conversation(bot, args).await,
        _ => return None,
    })
}

fn request_sources(bot: &Bot, args: &Value) -> CmdResult {
    let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(true);
    let kept = bot
        .state
        .set_friend_request_sources(FriendRequestSourcesDto {
            with_code: flag("withCode"),
            from_spaces: flag("fromSpaces"),
        })?;
    to_json(&kept)
}

/// Whether `text` holds a web address, as probation reads one.
fn carries_link(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["http://", "https://", "www."]
        .iter()
        .any(|marker| lower.contains(marker))
}

/// The newest messages of a channel this device shows, compact: each
/// marked message's item nonce, author, signed time, content kind, the
/// `newcomer` flag, its attachment count and whether its text carries a
/// link. `limit` caps the messages read (newest first, pages of 100).
async fn channel_tail(bot: &Bot, args: &Value) -> CmdResult {
    let space = args
        .get("spaceId")
        .and_then(Value::as_str)
        .ok_or_else(|| CmdError::bad_args("missing string `spaceId`"))?;
    let channel = args
        .get("channelId")
        .and_then(Value::as_str)
        .ok_or_else(|| CmdError::bad_args("missing string `channelId`"))?;
    let limit = usize::try_from(args.get("limit").and_then(Value::as_u64).unwrap_or(200))
        .unwrap_or(200)
        .max(1);
    let pages = limit.div_ceil(view::CHANNEL_PAGE).max(1);
    let (messages, complete) = view::channel_pages(bot, space, channel, pages, |_| false).await?;
    let mut items = Vec::new();
    let mut unmarked = 0_u64;
    for message in messages.iter().take(limit) {
        let text = message_text(message).unwrap_or_default();
        let Some(item) = nonce::item_of(text) else {
            unmarked += 1;
            continue;
        };
        items.push(json!({
            "nonce": item,
            "author": message["authorAccountId"],
            "createdAtMs": message["createdAtMs"],
            "kind": message["content"]["kind"],
            "newcomer": message["newcomer"],
            "attachments": message["content"]["attachments"].as_array().map_or(0, Vec::len),
            "link": carries_link(text),
            "operation": message["createOperationId"],
        }));
    }
    Ok(json!({ "items": items, "unmarked": unmarked, "complete": complete }))
}

/// The marked DMs this device shows in the conversation with `peer`,
/// compact: item nonce, direction, signed and admitted times.
async fn conversation(bot: &Bot, args: &Value) -> CmdResult {
    let peer = args
        .get("peer")
        .and_then(Value::as_str)
        .ok_or_else(|| CmdError::bad_args("missing string `peer`"))?;
    let pages = usize::try_from(args.get("pages").and_then(Value::as_u64).unwrap_or(20))
        .unwrap_or(20)
        .max(1);
    let (messages, complete) = view::conversation_pages(bot, peer, pages, |_| false).await?;
    let items: Vec<Value> = messages
        .iter()
        .filter_map(|message| {
            let item = nonce::item_of(message_text(message)?)?;
            Some(json!({
                "nonce": item,
                "direction": message["direction"],
                "createdAtMs": message["createdAtMs"],
                "admittedAtMs": message["admittedAtMs"],
                "deliveryId": str_field(message, "deliveryId"),
            }))
        })
        .collect();
    Ok(json!({ "items": items, "complete": complete }))
}
