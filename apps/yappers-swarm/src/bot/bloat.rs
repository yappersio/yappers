//! The commands the bloat scenario adds (`orch::bloat`, `--bloat`):
//!
//! - `bloat_send`: a channel message as the composer sends it, a reply when
//!   `replyTo` names an item marker this device shows, with `mentions`, and
//!   with typed files (`files::kinds`) when `files` names some;
//! - `bloat_typing` and `bloat_mark_read`: the typing notice and the read
//!   marker the UI sets;
//! - `store_stats`: every table of the database with its entries and bytes
//!   (`swarm_hooks::table_sizes`) and the data directory's files by part;
//! - `perf_stats`: what this process measured since it started -- what its
//!   start cost up to the ready event, the app's hot paths
//!   (`swarm_hooks::cpu_paths`), the most members a presence tick walked,
//!   the history it received
//!   (`swarm_hooks::catch_up`), the store's writes per site
//!   (`swarm_hooks::write_churn`), the app's big in-memory tables and the
//!   database's page cache (`swarm_hooks::memory_components`), the Windows
//!   heap trims (`swarm_hooks::heap_trim_stats`), the
//!   harness's own busy time ([`super::busy`]) and, unless `memory` is
//!   false, the process's memory map on Windows (`super::mem_map`) and in a
//!   `mem-profile` build the heap by allocation site (`super::mem_profile`);
//! - `space_digest`: what this device shows of one Space, per text channel
//!   (counts, the newest message, a digest over every message's id, state,
//!   text, reactions and files) and its members, so devices compare equal
//!   or not without shipping whole channels.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use hub_desktop_lib::swarm_hooks::{self, ScopedAttachmentSelectionRef};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Bot, CmdError, CmdResult,
    commands::{selection_ref, write_files},
    view::{self, message_text, str_field, to_json},
};
use crate::nonce;

/// Channel pages `space_digest` reads at most per channel (100 each).
const DIGEST_PAGES: usize = 2_000;

/// The bloat commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    Some(match cmd {
        "bloat_send" => send(bot, args).await,
        "bloat_typing" => typing(bot, args),
        "bloat_mark_read" => mark_read(bot, args).await,
        "store_stats" => store_stats(bot).await,
        "perf_stats" => Ok(perf_stats(
            bot,
            args.get("memory").and_then(Value::as_bool).unwrap_or(true),
        )
        .await),
        "space_digest" => space_digest(bot, args).await,
        _ => return None,
    })
}

fn text_arg(args: &Value, key: &str) -> Result<String, CmdError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
}

fn strings(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

async fn send(bot: &Bot, args: &Value) -> CmdResult {
    let space = text_arg(args, "spaceId")?;
    let channel = text_arg(args, "channelId")?;
    let text = text_arg(args, "text")?;
    let mentions = strings(args, "mentions");
    // A reply names the target's item marker; a target this device does not
    // show (yet) sends a plain message, as a person would.
    let mut reply_to = None;
    if let Some(target) = args.get("replyTo").and_then(Value::as_str)
        && let Ok(message) = view::find_space_message(bot, &space, &channel, target).await
    {
        reply_to = str_field(&message, "createOperationId").map(str::to_owned);
    }
    let replied = reply_to.is_some();
    let has_files = args
        .get("files")
        .and_then(Value::as_array)
        .is_some_and(|files| !files.is_empty());
    if !has_files {
        let sent = to_json(
            &bot.state
                .scoped_send_text_for_request(
                    space, channel, text, reply_to, None, mentions, None, None,
                )
                .await?,
        )?;
        return Ok(json!({
            "messageId": sent["messageId"],
            "operationId": sent["operationId"],
            "replied": replied,
            "files": [],
        }));
    }
    let (folder, paths, summaries) = write_files(bot, args).await?;
    let result = async {
        let selection = to_json(&bot.state.register_space_attachment_selection(
            space.clone(),
            channel.clone(),
            paths,
        )?)?;
        let token = selection["selectionToken"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let selection: ScopedAttachmentSelectionRef =
            serde_json::from_value(selection_ref(&selection))
                .map_err(|error| CmdError::new("selection", error.to_string()))?;
        let sent = bot
            .state
            .scoped_send_attachments(
                space.clone(),
                channel.clone(),
                Some(text),
                reply_to,
                None,
                mentions,
                None,
                selection,
            )
            .await;
        if sent.is_err() {
            // A failed send keeps its selection for the user's retry; the
            // harness retries with a new one, so it lets the old one go.
            let _ = bot
                .state
                .discard_space_attachment_selection(space, channel, token);
        }
        to_json(&sent?)
    }
    .await;
    // The generated files never outlive their send.
    let _ = std::fs::remove_dir_all(&folder);
    let sent = result?;
    Ok(json!({
        "messageId": sent["messageId"],
        "operationId": sent["operationId"],
        "replied": replied,
        "files": summaries,
    }))
}

fn typing(bot: &Bot, args: &Value) -> CmdResult {
    bot.state.scoped_set_typing(
        text_arg(args, "spaceId")?,
        text_arg(args, "channelId")?,
        None,
        args.get("typing").and_then(Value::as_bool).unwrap_or(true),
    )?;
    Ok(json!({}))
}

async fn mark_read(bot: &Bot, args: &Value) -> CmdResult {
    let space = text_arg(args, "spaceId")?;
    let channel = text_arg(args, "channelId")?;
    let page = to_json(
        &bot.state
            .scoped_channel_messages(space.clone(), channel.clone(), None, 1)
            .await?,
    )?;
    let Some(newest) = view::messages_of(&page)
        .first()
        .and_then(|message| str_field(message, "createOperationId").map(str::to_owned))
    else {
        return Ok(json!({ "marked": false }));
    };
    let marked = to_json(
        &bot.state
            .scoped_mark_channel_read(space, channel, newest)
            .await?,
    )?;
    Ok(json!({ "marked": true, "answer": marked }))
}

/// The bytes under `path`, every file by its own length.
fn tree_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return std::fs::metadata(path).map_or(0, |metadata| metadata.len());
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => tree_bytes(&entry.path()),
            Ok(_) => entry.metadata().map_or(0, |metadata| metadata.len()),
            Err(_) => 0,
        })
        .sum()
}

/// `content-blobs/` by part: the blob store's own database, its complete
/// data files, their outboards, partial downloads, and the rest.
fn blob_parts(root: &Path, parts: &mut BTreeMap<String, u64>, files: &mut u64) {
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_) => {
                    let bytes = entry.metadata().map_or(0, |metadata| metadata.len());
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let under_temp = path
                        .strip_prefix(root)
                        .ok()
                        .and_then(|relative| relative.components().next())
                        .is_some_and(|first| first.as_os_str() == "temp");
                    let part = if name.starts_with("blobs.db") {
                        "blobs.blobsDb"
                    } else if under_temp {
                        "blobs.temp"
                    } else if name.ends_with(".data") {
                        *files += 1;
                        "blobs.data"
                    } else if name.ends_with(".obao4") {
                        "blobs.outboard"
                    } else {
                        "blobs.other"
                    };
                    *parts.entry(part.to_owned()).or_default() += bytes;
                }
                Err(_) => {}
            }
        }
    }
}

async fn store_stats(bot: &Arc<Bot>) -> CmdResult {
    let started = crate::now_ms();
    let bot_for_tables = Arc::clone(bot);
    let (tables, spent) = tokio::task::spawn_blocking(super::busy::timing(move || {
        swarm_hooks::table_sizes(&bot_for_tables.state)
    }))
    .await
    .map_err(|error| CmdError::new("store_stats", error.to_string()))?;
    bot.busy.add(&super::busy::command("store_stats"), spent);
    let tables = tables.map_err(|error| CmdError::new("store_stats", error))?;
    let table_ms = crate::now_ms().saturating_sub(started);
    let data_dir = bot.data_dir.clone();
    let ((parts, blob_files), spent) =
        tokio::task::spawn_blocking(super::busy::timing(move || {
            let mut parts: BTreeMap<String, u64> = BTreeMap::new();
            let mut blob_files = 0_u64;
            if let Ok(entries) = std::fs::read_dir(&data_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let path = entry.path();
                    if name == "content-blobs" {
                        blob_parts(&path, &mut parts, &mut blob_files);
                    } else if name.starts_with("hub.redb") {
                        *parts.entry("hubRedb".to_owned()).or_default() += tree_bytes(&path);
                    } else {
                        let part = match name.as_str() {
                            "embedded-mailbox" => "embeddedMailbox",
                            "scoped-content-staging" => "contentStaging",
                            "vault" => "vault",
                            "profile-photos" => "profilePhotos",
                            _ => "other",
                        };
                        *parts.entry(part.to_owned()).or_default() += tree_bytes(&path);
                    }
                }
            }
            (parts, blob_files)
        }))
        .await
        .map_err(|error| CmdError::new("store_stats", error.to_string()))?;
    bot.busy.add(&super::busy::command("store_stats"), spent);
    let total: u64 = parts.values().sum();
    Ok(json!({
        "tableMs": table_ms,
        "tables": tables.iter().map(|table| json!({
            "name": table.name,
            "multimap": table.multimap,
            "entries": table.entries,
            "stored": table.stored_bytes,
            "metadata": table.metadata_bytes,
            "fragmented": table.fragmented_bytes,
            "leafPages": table.leaf_pages,
            "branchPages": table.branch_pages,
        })).collect::<Vec<_>>(),
        "parts": parts,
        "blobFiles": blob_files,
        "total": total,
    }))
}

/// The app's hot paths since the process started, as `perf_stats` lists
/// them.
pub(super) fn paths_json() -> Value {
    Value::Array(
        swarm_hooks::cpu_paths()
            .iter()
            .map(|path| {
                json!({
                    "name": path.name,
                    "calls": path.calls,
                    "totalNs": path.total_nanos,
                    "maxNs": path.max_nanos,
                })
            })
            .collect(),
    )
}

/// The heap by allocation site (`super::mem_profile`).
#[cfg(feature = "mem-profile")]
fn heap_sites() -> Value {
    super::mem_profile::report()
}

/// No heap by allocation site without the profiler.
#[cfg(not(feature = "mem-profile"))]
fn heap_sites() -> Value {
    Value::Null
}

/// What this process measured since it started (see the module doc); the
/// memory map and the heap's allocation sites only with `memory`: the map
/// locks every heap for its walk, and the heap's first report resolves
/// every live sample's stack.
async fn perf_stats(bot: &Bot, memory: bool) -> Value {
    let catch_up = swarm_hooks::catch_up();
    let (components, cache) = swarm_hooks::memory_components(&bot.state);
    let components: BTreeMap<&str, u64> = components.into_iter().collect();
    let (heap_trims, last_heap_trim_micros) = swarm_hooks::heap_trim_stats();
    // Off the workers, as this command's own time; the map first, so the
    // heap report's own allocations stay out of it.
    let (heap, map) = if memory {
        let (reports, spent) = tokio::task::spawn_blocking(super::busy::timing(|| {
            let map = super::mem_map::report();
            (heap_sites(), map)
        }))
        .await
        .unwrap_or_default();
        bot.busy.add(&super::busy::command("perf_stats"), spent);
        reports
    } else {
        (Value::Null, Value::Null)
    };
    json!({
        "startup": bot.startup.get().cloned().unwrap_or(Value::Null),
        "paths": paths_json(),
        "presenceMembers": swarm_hooks::presence_members(),
        "writeChurn": write_churn_json(),
        "attachments": attachments_json(bot),
        "catchUp": {
            "historyPages": catch_up.history_pages,
            "historyPageBytes": catch_up.history_page_bytes,
            "firstHistoryPageMs": catch_up.first_history_page_ms,
            "lastHistoryPageMs": catch_up.last_history_page_ms,
            "pullAnswers": catch_up.pull_answers,
            "pullOperations": catch_up.pull_operations,
            "pullBytes": catch_up.pull_bytes,
            "firstPullAnswerMs": catch_up.first_pull_answer_ms,
            "lastPullAnswerMs": catch_up.last_pull_answer_ms,
        },
        "busy": bot.busy.snapshot(),
        "memory": {
            "components": components,
            "redbCache": {
                "usedBytes": cache.used_bytes,
                "evictions": cache.evictions,
                "readHits": cache.read_hits,
                "readMisses": cache.read_misses,
            },
            "heapTrim": {
                "trims": heap_trims,
                "lastMicros": last_heap_trim_micros,
            },
            "heap": heap,
            "map": map,
        },
    })
}

fn sha_hex(bytes: &[u8]) -> String {
    let digest: Vec<u8> = Sha256::digest(bytes).into_iter().collect();
    crate::hex(&digest)
}

/// One message as the digest reads it: what every member device must show
/// the same (its own read state and delivery ticks left out).
fn message_line(message: &Value) -> String {
    let id = str_field(message, "messageId").unwrap_or_default();
    let kind = message["content"]["kind"].as_str().unwrap_or("?");
    let text = message_text(message).unwrap_or_default();
    let mut reactions: Vec<String> = message["reactions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|reaction| {
            format!(
                "{}:{}",
                reaction["emoji"].as_str().unwrap_or_default(),
                reaction["count"].as_u64().unwrap_or(0)
            )
        })
        .collect();
    reactions.sort();
    let files = message["content"]["attachments"]
        .as_array()
        .map_or(0, Vec::len);
    let reply = message["replyTo"]
        .get("targetMessageId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    format!(
        "{id}|{kind}|{}|{}|{}|{files}|{reply}",
        message["edited"].as_bool().unwrap_or(false),
        sha_hex(text.as_bytes()),
        reactions.join(","),
    )
}

async fn space_digest(bot: &Bot, args: &Value) -> CmdResult {
    let started = crate::now_ms();
    let space = text_arg(args, "spaceId")?;
    let max_pages = args
        .get("maxPages")
        .and_then(Value::as_u64)
        .and_then(|pages| usize::try_from(pages).ok())
        .unwrap_or(DIGEST_PAGES);
    // `knownAccounts` is the swarm's own account ids: an account it did not
    // create (a person who joined from the real app) is an outside member and
    // stays out of the governance digest, which every device must match.
    let known: Option<BTreeSet<String>> =
        args.get("knownAccounts")
            .and_then(Value::as_array)
            .map(|accounts| {
                accounts
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
    let spaces = to_json(&bot.state.scoped_list_spaces().await?)?;
    let listed = spaces["spaces"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|listed| listed["spaceId"] == space.as_str())
        .cloned();
    let Some(listed) = listed else {
        return Ok(json!({ "listed": false, "ms": crate::now_ms().saturating_sub(started) }));
    };
    let is_member = listed["isMember"] == true;
    let mut channels = Vec::new();
    let mut items = 0_u64;
    if is_member {
        let mut names = view::text_channels(bot, &space).await?;
        names.sort();
        for (channel, name) in names {
            let (messages, complete) =
                match view::channel_pages(bot, &space, &channel, max_pages, |_| false).await {
                    Ok(read) => read,
                    Err(error) => {
                        channels.push(json!({
                            "channelId": channel, "name": name, "error": error.code,
                        }));
                        continue;
                    }
                };
            let mut lines: Vec<String> = messages.iter().map(message_line).collect();
            lines.sort();
            let mut counts: BTreeMap<String, u64> = BTreeMap::new();
            for message in &messages {
                let kind = message["content"]["kind"]
                    .as_str()
                    .unwrap_or("?")
                    .to_owned();
                *counts.entry(kind).or_default() += 1;
                if message_text(message).and_then(nonce::item_of).is_some() {
                    items += 1;
                }
            }
            let newest = messages.first();
            channels.push(json!({
                "channelId": channel,
                "name": name,
                "messages": messages.len(),
                "complete": complete,
                "byKind": counts,
                "newestId": newest.and_then(|message| str_field(message, "messageId")),
                "newestAt": newest.and_then(|message| message["createdAtMs"].as_u64()),
                "digest": sha_hex(lines.join("\n").as_bytes()),
            }));
        }
    }
    let mut members = Vec::new();
    let mut outside = BTreeSet::new();
    if is_member {
        let mut after = None;
        for _ in 0..100 {
            let page = to_json(
                &bot.state
                    .scoped_space_members_page(space.clone(), after.clone(), 500)
                    .await?,
            )?;
            for member in page["members"].as_array().into_iter().flatten() {
                let account_id = member["accountId"].as_str().unwrap_or_default();
                if let Some(known) = &known
                    && !known.contains(account_id)
                {
                    outside.insert(account_id.to_owned());
                    continue;
                }
                members.push(format!(
                    "{}|{}|{}|{}",
                    account_id,
                    member["isOwner"].as_bool().unwrap_or(false),
                    member["isAdmin"].as_bool().unwrap_or(false),
                    member["roleIds"]
                        .as_array()
                        .map(|roles| roles
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(","))
                        .unwrap_or_default(),
                ));
            }
            after = page["next"].as_str().map(str::to_owned);
            if after.is_none() {
                break;
            }
        }
        members.sort();
    }
    let governance = format!(
        "{}|{}|{}|{}",
        listed["name"].as_str().unwrap_or_default(),
        listed["ownerAccountId"].as_str().unwrap_or_default(),
        listed["channelCount"].as_u64().unwrap_or(0),
        members.join("\n"),
    );
    Ok(json!({
        "listed": true,
        "isMember": is_member,
        "archived": listed["archived"],
        "channels": channels,
        "items": items,
        "members": members.len(),
        "memberAccounts": members
            .iter()
            .filter_map(|line| line.split('|').next())
            .collect::<Vec<_>>(),
        "outsideMembers": outside,
        "governanceDigest": sha_hex(governance.as_bytes()),
        "ms": crate::now_ms().saturating_sub(started),
    }))
}

/// How this device answered the Space file permits it served and what its
/// downloads waiting for a holder did, since the process started.
fn attachments_json(bot: &Bot) -> Value {
    let (serve, retry) = swarm_hooks::attachment_stats(&bot.state);
    json!({
        "serve": {
            "granted": serve.granted,
            "notHeld": serve.not_held,
            "endpointFull": serve.endpoint_full,
            "accountFull": serve.account_full,
            "roomFull": serve.room_full,
            "globalFull": serve.global_full,
            "otherRefusals": serve.other_refusals,
        },
        "retry": {
            "waiting": retry.waiting,
            "queued": retry.queued,
            "refusedFull": retry.refused_full,
            "displaced": retry.displaced,
            "attempts": retry.attempts,
            "recovered": retry.recovered,
            "gaveUp": retry.gave_up,
            "failed": retry.failed,
            "cancelled": retry.cancelled,
            "wokenEarly": retry.woken_early,
        },
    })
}

/// What this process wrote to its database by call site (`file:line`), plus
/// the writes no counted site began, for the bloat report's write churn; its
/// pages are its bytes in whole database pages.
fn write_churn_json() -> Vec<Value> {
    let churn = swarm_hooks::write_churn();
    let row = |site: String, counters: &swarm_hooks::WriteCounters| {
        json!({
            "site": site,
            "transactions": counters.transactions,
            "writes": counters.backend_writes,
            "bytes": counters.bytes_written,
            "pages": counters.bytes_written / swarm_hooks::PAGE_BYTES,
        })
    };
    let mut rows: Vec<Value> = churn
        .sites
        .iter()
        .map(|site| row(format!("{}:{}", site.file, site.line), &site.counters))
        .collect();
    rows.push(row("unattributed".to_owned(), &churn.unattributed));
    rows
}
