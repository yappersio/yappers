//! The commands the mirror step adds (`orch::mirror`): the mirror settings
//! as the settings switch drives them, hub-app's mirror switch and the
//! revocations the app's revocation task tells, a Space's channels as the
//! mirror device and the newcomer show them (texts and each file's state,
//! never opened), the read markers and the unread counts the dashboard
//! shows, the members' live presence and this device's presence settings,
//! and a role taken from a member. Every command is the `DesktopState` call
//! the matching Tauri command makes.

use std::sync::{Arc, Mutex, PoisonError};

use hub_desktop_lib::swarm_hooks;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::{
    Bot, CmdError, CmdResult,
    view::{self, message_text, str_field, to_json},
};
use crate::now_ms;

/// Channel pages `mirror_view` reads at most per channel.
const VIEW_PAGES: usize = 50;

/// The revocations the app's revocation task told this process, as
/// `(space id, when)`, in order.
#[derive(Default)]
pub struct Revocations(Mutex<Vec<(String, u64)>>);

impl Revocations {
    fn note(&self, space_id: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((space_id, now_ms()));
    }

    fn of(&self, space_id: &str) -> Vec<u64> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(space, _)| space == space_id)
            .map(|(_, at)| *at)
            .collect()
    }
}

/// Starts the app's mirror revocation task (`swarm_hooks`), whose
/// revocations the bot keeps for `mirror_state`; it ends with the bot.
pub fn spawn_revocations(bot: &Arc<Bot>) {
    let (sender, mut revoked) = mpsc::unbounded_channel();
    swarm_hooks::spawn_mirror_revocations(Arc::clone(&bot.state), sender);
    let bot = Arc::clone(bot);
    tokio::spawn(async move {
        while let Some(space_id) = revoked.recv().await {
            tracing::info!(target: "swarm", space = %space_id, "mirror revoked");
            bot.mirror_revocations.note(space_id);
        }
    });
}

/// The mirror commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    Some(match cmd {
        "mirror_set" => mirror_set(bot, args).await,
        "mirror_state" => mirror_state(bot, args).await,
        "mirror_view" => mirror_view(bot, args).await,
        "mark_read" => mark_read(bot, args).await,
        "dashboard" => dashboard(bot, args).await,
        "presence" => {
            async {
                to_json(
                    &bot.state
                        .scoped_space_presence(string(args, "spaceId")?, None)
                        .await?,
                )
            }
            .await
        }
        "presence_settings" => presence_settings(bot, args).await,
        "unassign_role" => {
            async {
                to_json(
                    &bot.state
                        .scoped_unassign_role(
                            string(args, "spaceId")?,
                            string(args, "roleId")?,
                            string(args, "accountId")?,
                        )
                        .await?,
                )
            }
            .await
        }
        _ => return None,
    })
}

fn string(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

/// Turns mirroring of `spaceId` on or off (`enabled`) as the settings
/// switch does: `{ spaceIds, saved, status: [{ spaceId, heldBytes,
/// pausedForDisk }], diskPauses, ... }`, or the app's refusal
/// (`scoped_mirror_not_permitted` without the standing).
async fn mirror_set(bot: &Bot, args: &Value) -> CmdResult {
    let enabled = args
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| CmdError::bad_args("missing `enabled`"))?;
    to_json(&swarm_hooks::set_mirror_space(&bot.state, string(args, "spaceId")?, enabled).await?)
}

/// The mirror settings (`scoped_mirror_spaces`), hub-app's switch for
/// `spaceId` and the revocations told for it: `{ settings, mirrored,
/// revokedAt: [ms] }`.
async fn mirror_state(bot: &Bot, args: &Value) -> CmdResult {
    let space = string(args, "spaceId")?;
    let settings = to_json(&swarm_hooks::mirror_spaces(&bot.state).await?)?;
    let mirrored = swarm_hooks::is_mirrored(&bot.state, &space)?;
    Ok(json!({
        "settings": settings,
        "mirrored": mirrored,
        "revokedAt": bot.mirror_revocations.of(&space),
    }))
}

/// Every text channel of `spaceId` as this device shows it, read through
/// without opening a file: `{ channels: [{ channelId, name, complete,
/// messages: [{ createOperationId, authorAccountId, createdAtMs, kind, text,
/// attachments: [{ fileName, ciphertextBytes, plaintextBytes, state }] }] }]
/// }`.
async fn mirror_view(bot: &Bot, args: &Value) -> CmdResult {
    let space = string(args, "spaceId")?;
    let mut channels = Vec::new();
    for (channel, name) in view::text_channels(bot, &space).await? {
        let (messages, complete) =
            view::channel_pages(bot, &space, &channel, VIEW_PAGES, |_| false).await?;
        let messages: Vec<Value> = messages
            .iter()
            .map(|message| {
                let attachments: Vec<Value> = message["content"]["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|attachment| {
                        json!({
                            "fileName": attachment["fileName"],
                            "ciphertextBytes": attachment["ciphertextBytes"],
                            "plaintextBytes": attachment["plaintextBytes"],
                            "state": attachment["state"],
                        })
                    })
                    .collect();
                json!({
                    "createOperationId": message["createOperationId"],
                    "authorAccountId": message["authorAccountId"],
                    "createdAtMs": message["createdAtMs"],
                    "kind": message["content"]["kind"],
                    "text": message_text(message),
                    "attachments": attachments,
                })
            })
            .collect();
        channels.push(json!({
            "channelId": channel,
            "name": name,
            "complete": complete,
            "messages": messages,
        }));
    }
    Ok(json!({ "channels": channels }))
}

/// Marks every text channel of `spaceId` read up to its newest message, as
/// opening the channel does: `{ channels: [{ channelId, operationId }] }`
/// (`operationId` null for an empty channel).
async fn mark_read(bot: &Bot, args: &Value) -> CmdResult {
    let space = string(args, "spaceId")?;
    let mut marked = Vec::new();
    for (channel, _) in view::text_channels(bot, &space).await? {
        let (messages, _) = view::channel_pages(bot, &space, &channel, 1, |_| true).await?;
        let newest = messages
            .iter()
            .max_by_key(|message| message["createdAtMs"].as_u64().unwrap_or(0))
            .and_then(|message| str_field(message, "createOperationId"))
            .map(str::to_owned);
        if let Some(operation) = &newest {
            bot.state
                .scoped_mark_channel_read(space.clone(), channel.clone(), operation.clone())
                .await?;
        }
        marked.push(json!({ "channelId": channel, "operationId": newest }));
    }
    Ok(json!({ "channels": marked }))
}

/// The Spaces dashboard's row of `spaceId`: `{ unreadCount, mentionCount,
/// channels: [{ channelId, unreadCount, mentionCount, mentionsPartial }] }`,
/// `null` when the dashboard lists no such Space.
async fn dashboard(bot: &Bot, args: &Value) -> CmdResult {
    let space = string(args, "spaceId")?;
    let dashboard = to_json(&bot.state.scoped_spaces_dashboard().await?)?;
    Ok(dashboard["spaces"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["spaceId"] == space.as_str())
        .cloned()
        .unwrap_or(Value::Null))
}

/// Sets this device's presence settings (`shareStatus`, `typingIndicators`)
/// as the privacy settings do, and answers them.
async fn presence_settings(bot: &Bot, args: &Value) -> CmdResult {
    let current = to_json(&bot.state.presence_settings())?;
    let flag = |key: &str| {
        args.get(key)
            .and_then(Value::as_bool)
            .or_else(|| current[key].as_bool())
            .unwrap_or(true)
    };
    let settings = serde_json::from_value(json!({
        "shareStatus": flag("shareStatus"),
        "typingIndicators": flag("typingIndicators"),
    }))
    .map_err(|error| CmdError::bad_args(error.to_string()))?;
    to_json(&bot.state.set_presence_settings(settings).await?)
}
