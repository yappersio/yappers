//! The commands the moderation step adds (`orch::moderation`): a Space's
//! word filter and its review queue as the UI drives them -- the rule set
//! and read, the held messages read, a held revision approved, an Admin
//! appointed -- and a send or an edit the filter may refuse, which answers a
//! typed outcome naming the entries instead of an error. Every command is
//! the `DesktopState` call the matching Tauri command makes. The step's
//! messages carry a marker of their own (`[m:<12 hex>]`), which the main
//! verification does not read, and are found by it here.

use std::{collections::BTreeSet, sync::Arc};

use hub_desktop_lib::swarm_hooks::{ScopedWordFilterEntryInput, ScopedWordFilterPresetInput};
use serde_json::{Value, json};

use super::{
    Bot, CmdError, CmdResult,
    view::{self, message_text, str_field, to_json},
};

/// The code the app refuses a send or an edit with when the Space's word
/// filter blocks its text.
const BLOCKED: &str = "scoped_word_filter_blocked";

/// Channel pages `mod_find` reads at most per channel by default.
const FIND_PAGES: u64 = 10;

/// The moderation commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    let get = |key: &str| -> Result<String, CmdError> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
    };
    Some(match cmd {
        "word_filter_set" => word_filter_set(bot, args).await,
        "word_filter" => {
            async { to_json(&bot.state.scoped_word_filter(get("spaceId")?).await?) }.await
        }
        "check_text" => {
            async {
                to_json(
                    &bot.state
                        .scoped_check_outgoing_text(get("spaceId")?, get("text")?, None)
                        .await?,
                )
            }
            .await
        }
        "held_messages" => {
            async { to_json(&bot.state.scoped_held_messages(get("spaceId")?).await?) }.await
        }
        "approve_held" | "reject_held" => approve_held(bot, args, cmd == "reject_held").await,
        // ADR 0061: category permissions as the channel list and settings
        // drive them.
        "create_category" => {
            async {
                to_json(
                    &bot.state
                        .scoped_create_category(get("spaceId")?, get("name")?)
                        .await?,
                )
            }
            .await
        }
        "move_channel" => {
            async {
                let category = args
                    .get("categoryId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                to_json(
                    &bot.state
                        .scoped_move_channel(
                            get("spaceId")?,
                            get("channelId")?,
                            category,
                            None,
                            None,
                        )
                        .await?,
                )
            }
            .await
        }
        "channel_permissions" => {
            async {
                to_json(
                    &bot.state
                        .scoped_channel_permissions(get("spaceId")?, get("channelId")?)
                        .await?,
                )
            }
            .await
        }
        "category_permissions" => {
            async {
                to_json(
                    &bot.state
                        .scoped_category_permissions(get("spaceId")?, get("categoryId")?)
                        .await?,
                )
            }
            .await
        }
        "set_channel_override" | "set_category_override" => {
            async {
                let target = serde_json::from_value(args["target"].clone())
                    .map_err(|e| CmdError::bad_args(e.to_string()))?;
                let list = |key: &str| -> Vec<String> {
                    args[key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                };
                let done = if cmd == "set_channel_override" {
                    bot.state
                        .scoped_set_channel_permission_override(
                            get("spaceId")?,
                            get("channelId")?,
                            target,
                            list("allow"),
                            list("deny"),
                        )
                        .await?
                } else {
                    bot.state
                        .scoped_set_category_permission_override(
                            get("spaceId")?,
                            get("categoryId")?,
                            target,
                            list("allow"),
                            list("deny"),
                        )
                        .await?
                };
                to_json(&done)
            }
            .await
        }
        "move_channel_and_sync" => {
            async {
                to_json(
                    &bot.state
                        .scoped_move_channel_and_sync(
                            get("spaceId")?,
                            get("channelId")?,
                            get("categoryId")?,
                            None,
                            None,
                        )
                        .await?,
                )
            }
            .await
        }
        "keep_own_channel" => {
            async {
                to_json(
                    &bot.state
                        .scoped_keep_own_channel_permissions(get("spaceId")?, get("channelId")?)
                        .await?,
                )
            }
            .await
        }
        "sync_channel" => {
            async {
                to_json(
                    &bot.state
                        .scoped_sync_channel_permissions(get("spaceId")?, get("channelId")?)
                        .await?,
                )
            }
            .await
        }
        "appoint_admin" => {
            async {
                to_json(
                    &bot.state
                        .scoped_appoint_admin(get("spaceId")?, get("accountId")?)
                        .await?,
                )
            }
            .await
        }
        "mod_send" => mod_send(bot, args).await,
        "mod_edit" => mod_edit(bot, args).await,
        "mod_find" => mod_find(bot, args).await,
        _ => return None,
    })
}

fn string(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

/// Makes `{ entries: [{ text, matchMode, action }], presets: [{ list,
/// action }], holdDays }` the Space's word filter, as the settings page
/// saves it: only the parts that change are written.
async fn word_filter_set(bot: &Bot, args: &Value) -> CmdResult {
    let entries: Vec<ScopedWordFilterEntryInput> =
        serde_json::from_value(args.get("entries").cloned().unwrap_or(json!([])))
            .map_err(|error| CmdError::bad_args(format!("entries: {error}")))?;
    let presets: Vec<ScopedWordFilterPresetInput> =
        serde_json::from_value(args.get("presets").cloned().unwrap_or(json!([])))
            .map_err(|error| CmdError::bad_args(format!("presets: {error}")))?;
    let hold_days = args
        .get("holdDays")
        .and_then(Value::as_u64)
        .and_then(|days| u8::try_from(days).ok())
        .ok_or_else(|| CmdError::bad_args("missing `holdDays`"))?;
    to_json(
        &bot.state
            .scoped_set_word_filter(string(args, "spaceId")?, entries, presets, hold_days)
            .await?,
    )
}

/// What the review queue shows of the message carrying `marker`, approved
/// as a moderator approves it there: the revision the queue names. With
/// `revisionOperationId`, only that revision is approved: a queue that holds
/// another one (edited meanwhile) answers `held_revision_changed`.
async fn approve_held(bot: &Bot, args: &Value, reject: bool) -> CmdResult {
    let space = string(args, "spaceId")?;
    let marker = string(args, "marker")?;
    let held = to_json(&bot.state.scoped_held_messages(space.clone()).await?)?;
    let found = held["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| message_text(&entry["message"]).is_some_and(|text| text.contains(&marker)))
        .cloned()
        .ok_or_else(|| CmdError::new("held_not_found", marker.clone()))?;
    let message = &found["message"];
    let revision = message["review"]["revisionOperationId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    if let Some(wanted) = args.get("revisionOperationId").and_then(Value::as_str)
        && wanted != revision
    {
        return Err(CmdError::new(
            "held_revision_changed",
            format!("the queue holds {revision}, not {wanted}"),
        ));
    }
    let channel = str_field(&found, "channelId")
        .unwrap_or_default()
        .to_owned();
    let create = str_field(message, "createOperationId")
        .unwrap_or_default()
        .to_owned();
    if reject {
        return to_json(
            &bot.state
                .scoped_delete_message(space, channel, create)
                .await?,
        );
    }
    let approved = to_json(
        &bot.state
            .scoped_approve_message(space, channel.clone(), create.clone(), revision.clone())
            .await?,
    )?;
    Ok(json!({
        "approvalOperationId": approved["operationId"],
        "channelId": channel,
        "createOperationId": create,
        "revisionOperationId": revision,
        "entries": message["review"]["entries"],
        "queued": held["messages"].as_array().map_or(0, Vec::len),
    }))
}

/// The composer's check of `text` before a send (`scoped_check_outgoing_text`):
/// `{ blocked, held }`, or `{ error }` when it could not be made, which the
/// UI ignores (the send's own answer decides).
async fn screen(bot: &Bot, space: &str, text: &str) -> Value {
    match bot
        .state
        .scoped_check_outgoing_text(space.to_owned(), text.to_owned(), None)
        .await
    {
        Ok(check) => to_json(&check).unwrap_or(Value::Null),
        Err(error) => json!({ "error": CmdError::from(error).code }),
    }
}

/// A refusal by the word filter as a typed outcome: `blocked`, with the
/// entries the app names for the text (`scoped_check_outgoing_text`, read
/// after the refusal, as the composer names them) and the screen before.
async fn blocked(bot: &Bot, space: &str, text: &str, before: Value) -> Value {
    let named = screen(bot, space, text).await;
    json!({
        "outcome": "blocked",
        "entries": named.get("blocked").cloned().unwrap_or(json!([])),
        "namedError": named.get("error").cloned().unwrap_or(Value::Null),
        "screen": before,
    })
}

/// A channel message as the composer sends it: the filter's check first,
/// then the send, which the app refuses when a block entry matches (the
/// backend is the authority, so the send is made whatever the check said).
/// Answers `{ outcome: "sent", messageId, operationId, screen }` or the
/// typed `blocked` outcome.
async fn mod_send(bot: &Bot, args: &Value) -> CmdResult {
    let space = string(args, "spaceId")?;
    let channel = string(args, "channelId")?;
    let text = string(args, "text")?;
    let before = screen(bot, &space, &text).await;
    match bot
        .state
        .scoped_send_text_for_request(
            space.clone(),
            channel,
            text.clone(),
            None,
            None,
            Vec::new(),
            None,
            None,
        )
        .await
    {
        Ok(sent) => {
            let mut answer = to_json(&sent)?;
            answer["outcome"] = json!("sent");
            super::commands::signed_space_time(bot, &space, &mut answer);
            if let Some(revision) = answer["operationId"].as_str() {
                answer["position"] = hub_desktop_lib::swarm_hooks::word_filter_position(
                    &bot.state,
                    space.clone(),
                    revision.to_owned(),
                )
                .map_err(|error| CmdError::new("causal_evidence", error))?;
            }
            answer["screen"] = before;
            Ok(answer)
        }
        Err(error) => {
            let error = CmdError::from(error);
            if error.code == BLOCKED {
                Ok(blocked(bot, &space, &text, before).await)
            } else {
                Err(error)
            }
        }
    }
}

/// An edit of this account's own message carrying `marker` (found on this
/// device, held or not), checked and sent as `mod_send` does: `{ outcome:
/// "sent", operationId, ... }` (the edit's revision) or `blocked`.
async fn mod_edit(bot: &Bot, args: &Value) -> CmdResult {
    let space = string(args, "spaceId")?;
    let channel = string(args, "channelId")?;
    let marker = string(args, "marker")?;
    let text = string(args, "text")?;
    let own = to_json(&bot.state.snapshot()?)?["account"]["accountId"]
        .as_str()
        .map(str::to_owned);
    let (messages, _) = view::channel_pages(bot, &space, &channel, 40, |batch| {
        batch.iter().any(|message| carries(message, &marker))
    })
    .await?;
    let message = messages
        .into_iter()
        .find(|message| carries(message, &marker))
        .ok_or_else(|| CmdError::new("marker_not_found", marker.clone()))?;
    if own.as_deref() != str_field(&message, "authorAccountId") {
        return Err(CmdError::new("not_own_message", marker));
    }
    let create = str_field(&message, "createOperationId")
        .unwrap_or_default()
        .to_owned();
    let before = screen(bot, &space, &text).await;
    match bot
        .state
        .scoped_edit_message(space.clone(), channel, create.clone(), text.clone(), None)
        .await
    {
        Ok(sent) => {
            let mut answer = to_json(&sent)?;
            answer["outcome"] = json!("sent");
            answer["createOperationId"] = json!(create);
            super::commands::signed_space_time(bot, &space, &mut answer);
            if let Some(revision) = answer["operationId"].as_str() {
                answer["position"] = hub_desktop_lib::swarm_hooks::word_filter_position(
                    &bot.state,
                    space.clone(),
                    revision.to_owned(),
                )
                .map_err(|error| CmdError::new("causal_evidence", error))?;
            }
            answer["screen"] = before;
            Ok(answer)
        }
        Err(error) => {
            let error = CmdError::from(error);
            if error.code == BLOCKED {
                Ok(blocked(bot, &space, &text, before).await)
            } else {
                Err(error)
            }
        }
    }
}

fn carries(message: &Value, marker: &str) -> bool {
    message_text(message).is_some_and(|text| text.contains(marker))
}

/// Where this device shows each of `markers` in the Space's text channels
/// (newest pages first, up to `maxPages` per channel, fewer once every
/// marker was found), and the word filter as this device reads it:
/// `{ filter | filterError, found: { marker: [{ channelId,
/// createOperationId, kind, text, review, edited }] } }`.
async fn mod_find(bot: &Bot, args: &Value) -> CmdResult {
    let space = string(args, "spaceId")?;
    let markers: Vec<String> = args
        .get("markers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let pages = usize::try_from(
        args.get("maxPages")
            .and_then(Value::as_u64)
            .unwrap_or(FIND_PAGES),
    )
    .unwrap_or(10);
    let mut answer = json!({ "found": {} });
    match bot.state.scoped_word_filter(space.clone()).await {
        Ok(filter) => answer["filter"] = to_json(&filter)?,
        Err(error) => answer["filterError"] = json!(CmdError::from(error).code),
    }
    let mut found: serde_json::Map<String, Value> = serde_json::Map::new();
    for (channel, _) in view::text_channels(bot, &space).await? {
        let mut seen: BTreeSet<String> = found.keys().cloned().collect();
        let (messages, _) = view::channel_pages(bot, &space, &channel, pages, |batch| {
            for message in batch {
                for marker in &markers {
                    if carries(message, marker) {
                        seen.insert(marker.clone());
                    }
                }
            }
            seen.len() >= markers.len()
        })
        .await?;
        for message in &messages {
            for marker in markers.iter().filter(|marker| carries(message, marker)) {
                let shown = json!({
                    "channelId": channel,
                    "createOperationId": message["createOperationId"],
                    "kind": message["content"]["kind"],
                    "text": message_text(message),
                    "review": message["review"],
                    "edited": message["edited"],
                });
                match found.get_mut(marker).and_then(Value::as_array_mut) {
                    Some(list) => list.push(shown),
                    None => {
                        found.insert(marker.clone(), json!([shown]));
                    }
                }
            }
        }
    }
    answer["found"] = Value::Object(found);
    if answer["filter"]["canModerate"] == true {
        answer["heldMessages"] = to_json(&bot.state.scoped_held_messages(space).await?)?;
    }
    Ok(answer)
}
