//! The commands the threads probe adds (`orch::coverage::threads`, rank 64):
//! threads and forum channels through the same `DesktopState` calls the
//! Tauri commands make.
//!
//! - `create_forum_channel { spaceId, name }`: an open forum channel: `{ channelId }`.
//! - `thread_create { spaceId, channelId, anchor, title }`: `{ operationId }`.
//! - `thread_send { spaceId, channelId, anchor, text }`: one message into the thread.
//! - `thread_start { spaceId, channelId, title, text, tags }`: a standalone thread or a forum
//!   post: `{ threadId, anchor }`.
//! - `thread_list { spaceId, channelId }`: `{ threads }`, the channel's thread summaries.
//! - `thread_texts { spaceId, channelId, anchor }`: `{ texts }`, the thread's message texts,
//!   newest first.
//! - `main_texts { spaceId, channelId }`: `{ texts }`, the newest main-timeline page's texts.
//! - `forum_tags_set { spaceId, channelId, tags, requireTag }`: `{ operationId }`.

use std::sync::Arc;

use hub_desktop_lib::swarm_hooks::{ScopedChannelAccessChoice, ScopedForumTagsDto};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult, view::to_json};

fn string(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

/// The thread commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    Some(match cmd {
        "create_forum_channel" => {
            async {
                to_json(
                    &bot.state
                        .scoped_create_forum_channel(
                            string(args, "spaceId")?,
                            string(args, "name")?,
                            ScopedChannelAccessChoice::Open,
                            None,
                        )
                        .await?,
                )
            }
            .await
        }
        "thread_create" => {
            async {
                to_json(
                    &bot.state
                        .scoped_create_thread(
                            string(args, "spaceId")?,
                            string(args, "channelId")?,
                            string(args, "anchor")?,
                            string(args, "title")?,
                        )
                        .await?,
                )
            }
            .await
        }
        "thread_send" => {
            async {
                to_json(
                    &bot.state
                        .scoped_send_text_for_request(
                            string(args, "spaceId")?,
                            string(args, "channelId")?,
                            string(args, "text")?,
                            None,
                            Some(string(args, "anchor")?),
                            Vec::new(),
                            None,
                            None,
                        )
                        .await?,
                )
            }
            .await
        }
        "thread_start" => {
            async {
                let tags = args
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|tags| {
                        tags.iter()
                            .filter_map(Value::as_u64)
                            .filter_map(|tag| u16::try_from(tag).ok())
                            .collect()
                    })
                    .unwrap_or_default();
                to_json(
                    &bot.state
                        .scoped_start_thread(
                            string(args, "spaceId")?,
                            string(args, "channelId")?,
                            string(args, "title")?,
                            string(args, "text")?,
                            None,
                            tags,
                        )
                        .await?,
                )
            }
            .await
        }
        "thread_list" => {
            async {
                let threads = bot
                    .state
                    .scoped_channel_threads(string(args, "spaceId")?, string(args, "channelId")?)
                    .await?;
                Ok(json!({ "threads": to_json(&threads)? }))
            }
            .await
        }
        "thread_texts" => {
            async {
                let page = bot
                    .state
                    .scoped_thread_messages(
                        string(args, "spaceId")?,
                        string(args, "channelId")?,
                        string(args, "anchor")?,
                        None,
                        50,
                    )
                    .await?;
                Ok(json!({ "texts": texts(&to_json(&page)?) }))
            }
            .await
        }
        "main_texts" => {
            async {
                let page = bot
                    .state
                    .scoped_channel_messages(
                        string(args, "spaceId")?,
                        string(args, "channelId")?,
                        None,
                        50,
                    )
                    .await?;
                Ok(json!({ "texts": texts(&to_json(&page)?) }))
            }
            .await
        }
        "forum_tags_set" => {
            async {
                let tags: ScopedForumTagsDto = serde_json::from_value(json!({
                    "tags": args.get("tags").cloned().unwrap_or(json!([])),
                    "requireTag": args.get("requireTag").and_then(Value::as_bool).unwrap_or(false),
                }))
                .map_err(|error| CmdError::bad_args(error.to_string()))?;
                to_json(
                    &bot.state
                        .scoped_set_forum_tags(
                            string(args, "spaceId")?,
                            string(args, "channelId")?,
                            tags,
                        )
                        .await?,
                )
            }
            .await
        }
        _ => return None,
    })
}

/// The texts of a page's messages, newest first; a message without text is
/// left out.
fn texts(page: &Value) -> Vec<Value> {
    page["messages"]
        .as_array()
        .map(|messages| {
            messages
                .iter()
                .filter_map(|message| message["content"]["text"].as_str())
                .map(|text| json!(text))
                .collect()
        })
        .unwrap_or_default()
}
