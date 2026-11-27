//! Turns the account's state changes into bot events.
//!
//! hub-app publishes what changed (`StateInvalidation` scopes), not the change itself. A changed
//! channel is read once per batch (its newest [`PAGE`] messages, and its [`THREADS`] most recent
//! threads) and compared with what was seen there last: a new message, an edit, a deletion, a
//! reaction count change or a new thread becomes an event. A member change reads that one
//! member. So the cost follows what changed, never the Space's size, and only Spaces a bot
//! watches are read. The first look at a channel only records it: a bot sees what happens
//! after it starts, not the backlog.
use crate::account::{AccountCall, BotAccount};
use crate::protocol;
use hub_app::{StateInvalidation, StateInvalidationScope};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tokio::sync::broadcast::error::RecvError;

/// Messages read per changed channel.
pub const PAGE: usize = 50;
/// Threads of a channel whose newest messages are read with it.
pub const THREADS: usize = 10;
/// A message older than this when first seen is history arriving late, not a new message.
const BACKFILL_MS: u64 = 10 * 60 * 1000;
const MAX_NAMES: usize = 20_000;
/// Reactors read to name who added a reaction.
const REACTORS: usize = 100;
const MAX_MEMBER_STATES: usize = 50_000;

/// One message as last seen.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    message_id: String,
    text: Option<String>,
    deleted: bool,
    reactions: BTreeMap<String, u64>,
    thread: Option<String>,
}

/// What was seen in one channel (or thread) at its last read.
#[derive(Debug, Default)]
pub struct View {
    primed_at_ms: Option<u64>,
    messages: HashMap<String, Seen>,
    /// The most recent threads started here, newest first.
    threads: Vec<String>,
}

/// One change a read found.
#[derive(Debug, PartialEq)]
pub enum Change {
    Created(Value),
    Edited(Value),
    Deleted(String),
    Reaction {
        id: String,
        message_id: String,
        emoji: String,
        added: bool,
    },
    ThreadCreated {
        thread: String,
        title: String,
        anchor: String,
    },
}

fn seen(message: &Value) -> Seen {
    let content = &message["content"];
    Seen {
        message_id: message["messageId"].as_str().unwrap_or_default().to_owned(),
        text: content["text"].as_str().map(str::to_owned),
        deleted: content["kind"] == "deleted",
        reactions: message["reactions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r["emoji"].as_str()?.to_owned(), r["count"].as_u64()?)))
            .collect(),
        thread: message["thread"]["threadId"].as_str().map(str::to_owned),
    }
}

impl View {
    /// Compares `page` (newest first, as the app reads it) with the last read, at `now_ms`.
    pub fn diff(&mut self, page: &[Value], now_ms: u64) -> Vec<Change> {
        let primed = self.primed_at_ms;
        let mut changes = Vec::new();
        let mut next = HashMap::with_capacity(page.len());
        // Oldest first, so events keep the channel's order.
        for message in page.iter().rev() {
            let Some(id) = message["createOperationId"].as_str() else {
                continue;
            };
            let now = seen(message);
            if let Some(primed_at) = primed {
                match self.messages.get(id) {
                    None => {
                        let created = message["createdAtMs"].as_u64().unwrap_or(0);
                        if !now.deleted && created.saturating_add(BACKFILL_MS) >= primed_at {
                            changes.push(Change::Created(message.clone()));
                        }
                    }
                    Some(before) => {
                        if now.deleted && !before.deleted {
                            changes.push(Change::Deleted(id.to_owned()));
                        } else if !now.deleted
                            && message["edited"] == true
                            && now.text != before.text
                        {
                            changes.push(Change::Edited(message.clone()));
                        }
                        for (emoji, count) in &now.reactions {
                            let old = before.reactions.get(emoji).copied().unwrap_or(0);
                            if *count != old {
                                changes.push(Change::Reaction {
                                    id: id.to_owned(),
                                    message_id: now.message_id.clone(),
                                    emoji: emoji.clone(),
                                    added: *count > old,
                                });
                            }
                        }
                        for emoji in before.reactions.keys() {
                            if !now.reactions.contains_key(emoji) {
                                changes.push(Change::Reaction {
                                    id: id.to_owned(),
                                    message_id: now.message_id.clone(),
                                    emoji: emoji.clone(),
                                    added: false,
                                });
                            }
                        }
                    }
                }
                if let Some(thread) = &now.thread
                    && self
                        .messages
                        .get(id)
                        .is_none_or(|before| before.thread.is_none())
                {
                    changes.push(Change::ThreadCreated {
                        thread: thread.clone(),
                        title: message["thread"]["title"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        anchor: id.to_owned(),
                    });
                }
            }
            if now.thread.is_some() {
                self.threads.retain(|t| t != id);
                self.threads.insert(0, id.to_owned());
            }
            next.insert(id.to_owned(), now);
        }
        self.threads.truncate(THREADS);
        self.messages = next;
        if primed.is_none() {
            self.primed_at_ms = Some(now_ms);
        }
        changes
    }

    /// The anchors of the threads read with this channel.
    pub fn threads(&self) -> &[String] {
        &self.threads
    }

    /// The message id of a message seen here, by its create operation.
    #[cfg(test)]
    pub fn message_id(&self, id: &str) -> Option<&str> {
        self.messages.get(id).map(|seen| seen.message_id.as_str())
    }
}

/// A message in the protocol's shape.
pub fn message(dto: &Value, name: &str, own: Option<&str>) -> Value {
    let author = dto["authorAccountId"].as_str().unwrap_or_default();
    let content = &dto["content"];
    let attachments: Vec<Value> = content["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(
            |a| json!({"name": a["fileName"], "size": a["plaintextBytes"], "mime": a["mediaType"]}),
        )
        .collect();
    json!({
        "id": dto["createOperationId"],
        "author": {"account": author, "name": name, "bot": own == Some(author)},
        "text": content["text"].as_str().unwrap_or_default(),
        "reply_to": dto["replyTo"]["targetOperationId"],
        "attachments": attachments,
        "created_at_ms": dto["createdAtMs"],
    })
}

/// An event for the bots of one Space, with what fan-out needs to route it.
#[derive(Debug, Clone)]
pub struct Routed {
    pub space: String,
    /// The account whose action it was; events of the server's own account reach no bot, so
    /// two bots never answer each other in a loop.
    pub actor: Option<String>,
    /// For a new message: its text, read for slash commands.
    pub text: Option<String>,
    pub event: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemberState {
    Present,
    Gone,
    Banned,
}

/// Reads changes for the watched Spaces and answers their events.
pub struct EventSource {
    views: HashMap<(String, String, Option<String>), View>,
    members: HashMap<(String, String), MemberState>,
    names: HashMap<(String, String), String>,
    own: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

impl EventSource {
    pub fn new(own: Option<String>) -> Self {
        Self {
            views: HashMap::new(),
            members: HashMap::new(),
            names: HashMap::new(),
            own,
        }
    }

    /// Reads the first page of every text channel of `spaces` without events.
    pub async fn prime(&mut self, account: &dyn BotAccount, spaces: &BTreeSet<String>) {
        for space in spaces {
            let Ok(channels) = account
                .call(AccountCall::Channels {
                    space: space.clone(),
                })
                .await
            else {
                continue;
            };
            for channel in channels["channels"].as_array().into_iter().flatten() {
                if let Some(channel) = channel["channelId"].as_str() {
                    let _ = self.read(account, space, channel, None).await;
                }
            }
        }
    }

    /// Waits for the next batch of changes and answers its events for `watched` (`None` is
    /// every Space). A lagged subscription loses nothing a later read still shows.
    pub async fn next(
        &mut self,
        account: &dyn BotAccount,
        changes: &mut tokio::sync::broadcast::Receiver<StateInvalidation>,
        watched: Option<&BTreeSet<String>>,
    ) -> Option<Vec<Routed>> {
        let first = loop {
            match changes.recv().await {
                Ok(change) => break change,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return None,
            }
        };
        let mut batch = vec![first];
        while let Ok(change) = changes.try_recv() {
            batch.push(change);
        }
        let watches = |space: &str| watched.is_none_or(|spaces| spaces.contains(space));
        let mut channels = BTreeSet::new();
        let mut members = BTreeSet::new();
        for change in &batch {
            for scope in change.scopes.as_slice() {
                match scope {
                    StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id,
                    }
                    | StateInvalidationScope::SpaceThreadActivity {
                        room_id,
                        channel_id,
                        ..
                    } => {
                        channels.insert((hex(room_id.as_bytes()), hex(channel_id.as_bytes())));
                    }
                    StateInvalidationScope::SpaceMember {
                        room_id,
                        account_id,
                    } => {
                        members.insert((hex(room_id.as_bytes()), hex(account_id.as_bytes())));
                    }
                    _ => {}
                }
            }
        }
        let mut routed = Vec::new();
        for (space, channel) in channels.into_iter().filter(|(s, _)| watches(s)) {
            routed.extend(self.read_with_threads(account, &space, &channel).await);
        }
        for (space, member) in members.into_iter().filter(|(s, _)| watches(s)) {
            if let Some(event) = self.member(account, &space, &member).await {
                routed.push(event);
            }
        }
        Some(routed)
    }

    async fn read_with_threads(
        &mut self,
        account: &dyn BotAccount,
        space: &str,
        channel: &str,
    ) -> Vec<Routed> {
        let mut routed = self.read(account, space, channel, None).await;
        let threads = self
            .views
            .get(&(space.to_owned(), channel.to_owned(), None))
            .map(|view| view.threads().to_vec())
            .unwrap_or_default();
        for anchor in threads {
            routed.extend(self.read(account, space, channel, Some(anchor)).await);
        }
        routed
    }

    async fn read(
        &mut self,
        account: &dyn BotAccount,
        space: &str,
        channel: &str,
        thread: Option<String>,
    ) -> Vec<Routed> {
        let Ok(page) = account
            .call(AccountCall::Messages {
                space: space.to_owned(),
                channel: channel.to_owned(),
                thread: thread.clone(),
                limit: PAGE,
            })
            .await
        else {
            return Vec::new();
        };
        let messages = page["messages"].as_array().cloned().unwrap_or_default();
        let key = (space.to_owned(), channel.to_owned(), thread.clone());
        let now_ms = hub_core_now_ms();
        let changes = self.views.entry(key).or_default().diff(&messages, now_ms);
        let mut routed = Vec::new();
        for change in changes {
            let (created, dto) = match change {
                Change::Created(dto) => (true, dto),
                Change::Edited(dto) => (false, dto),
                other => {
                    if let Some(event) = self
                        .other_change(account, space, channel, &thread, other)
                        .await
                    {
                        routed.push(event);
                    }
                    continue;
                }
            };
            let author = dto["authorAccountId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let name = self.name(account, space, &author).await;
            let fields = json!({"channel": channel, "thread": thread,
                "message": message(&dto, &name, self.own.as_deref())});
            let mut event = protocol::event(
                if created {
                    "message_created"
                } else {
                    "message_edited"
                },
                fields,
            );
            event["space"] = json!(space);
            routed.push(Routed {
                space: space.to_owned(),
                actor: Some(author),
                text: created
                    .then(|| dto["content"]["text"].as_str().map(str::to_owned))
                    .flatten(),
                event,
            });
        }
        routed
    }

    async fn other_change(
        &mut self,
        account: &dyn BotAccount,
        space: &str,
        channel: &str,
        thread: &Option<String>,
        change: Change,
    ) -> Option<Routed> {
        {
            let (name, fields, actor) = match change {
                Change::Created(_) | Change::Edited(_) => return None,
                Change::Deleted(id) => (
                    "message_deleted",
                    json!({"channel": channel, "thread": thread, "message_id": id}),
                    None,
                ),
                Change::Reaction {
                    id,
                    message_id,
                    emoji,
                    added,
                } => {
                    // Reactors are listed in the order they reacted: an addition is the
                    // newest of them. Who took a reaction back is no longer listed.
                    let reactor = if added {
                        account
                            .call(AccountCall::Reactors {
                                space: space.to_owned(),
                                channel: channel.to_owned(),
                                message_id,
                                emoji: emoji.clone(),
                                limit: REACTORS,
                            })
                            .await
                            .ok()
                            .and_then(|r| {
                                r["accountIds"]
                                    .as_array()?
                                    .last()?
                                    .as_str()
                                    .map(str::to_owned)
                            })
                    } else {
                        None
                    };
                    (
                        if added {
                            "reaction_added"
                        } else {
                            "reaction_removed"
                        },
                        json!({"channel": channel, "thread": thread, "message_id": id,
                            "emoji": emoji, "account": reactor}),
                        reactor.clone(),
                    )
                }
                Change::ThreadCreated {
                    thread: id,
                    title,
                    anchor,
                } => (
                    "thread_created",
                    json!({"channel": channel, "thread": id, "title": title, "anchor": anchor}),
                    None,
                ),
            };
            let mut event = protocol::event(name, fields);
            event["space"] = json!(space);
            Some(Routed {
                space: space.to_owned(),
                actor,
                text: None,
                event,
            })
        }
    }

    async fn name(&mut self, account: &dyn BotAccount, space: &str, member: &str) -> String {
        let key = (space.to_owned(), member.to_owned());
        if let Some(name) = self.names.get(&key) {
            return name.clone();
        }
        let name = account
            .call(AccountCall::MembersById {
                space: space.to_owned(),
                accounts: vec![member.to_owned()],
            })
            .await
            .ok()
            .and_then(|m| m["members"][0]["displayName"].as_str().map(str::to_owned))
            .unwrap_or_default();
        if self.names.len() >= MAX_NAMES {
            self.names.clear();
        }
        self.names.insert(key, name.clone());
        name
    }

    async fn member(
        &mut self,
        account: &dyn BotAccount,
        space: &str,
        member: &str,
    ) -> Option<Routed> {
        let found = account
            .call(AccountCall::MembersById {
                space: space.to_owned(),
                accounts: vec![member.to_owned()],
            })
            .await
            .ok()?;
        let row = &found["members"][0];
        let state = if row.is_object() {
            MemberState::Present
        } else {
            let bans = account
                .call(AccountCall::Bans {
                    space: space.to_owned(),
                })
                .await
                .ok()?;
            let banned = bans["bans"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|ban| ban["accountId"].as_str() == Some(member));
            if banned {
                MemberState::Banned
            } else {
                MemberState::Gone
            }
        };
        let key = (space.to_owned(), member.to_owned());
        let before = self.members.get(&key).copied();
        if self.members.len() >= MAX_MEMBER_STATES {
            self.members.clear();
        }
        self.members.insert(key.clone(), state);
        if before == Some(state) {
            return None;
        }
        let name = match row["displayName"].as_str() {
            Some(name) => {
                self.names.insert(key, name.to_owned());
                name.to_owned()
            }
            None => self.names.get(&key).cloned().unwrap_or_default(),
        };
        let event = match state {
            MemberState::Present => "member_joined",
            MemberState::Banned => "member_banned",
            // The app tells a removal from a leave only to the moderators who did it.
            MemberState::Gone => "member_left",
        };
        let mut event = protocol::event(event, json!({"account": member, "name": name}));
        event["space"] = json!(space);
        Some(Routed {
            space: space.to_owned(),
            actor: Some(member.to_owned()),
            text: None,
            event,
        })
    }
}

fn hub_core_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dto(id: &str, text: &str, created: u64) -> Value {
        json!({"createOperationId": id, "messageId": format!("m-{id}"), "authorAccountId": "aa",
            "createdAtMs": created, "edited": false,
            "content": {"kind": "available", "text": text, "attachments": [
                {"fileName": "a.png", "plaintextBytes": 10, "mediaType": "image/png"}]},
            "reactions": [], "replyTo": null})
    }

    #[test]
    fn the_first_read_primes_and_later_reads_find_each_change() {
        let now = 1_000_000_000;
        let mut view = View::default();
        assert!(view.diff(&[dto("a", "hi", now - 5)], now).is_empty());

        let mut edited = dto("a", "hello", now - 5);
        edited["edited"] = json!(true);
        edited["reactions"] = json!([{"emoji": "👍", "count": 1}]);
        let new = dto("b", "/roll 20", now + 1);
        let late_history = dto("c", "old", now - BACKFILL_MS - 1);
        let changes = view.diff(&[new.clone(), late_history, edited.clone()], now + 2);
        assert_eq!(changes.len(), 3, "{changes:?}");
        assert!(matches!(&changes[0], Change::Edited(m) if m["content"]["text"] == "hello"));
        assert!(
            matches!(&changes[1], Change::Reaction { emoji, added: true, message_id, .. }
            if emoji == "👍" && message_id == "m-a")
        );
        assert!(matches!(&changes[2], Change::Created(m) if m["createOperationId"] == "b"));
        assert_eq!(view.message_id("b"), Some("m-b"));

        let mut deleted = edited;
        deleted["content"] = json!({"kind": "deleted"});
        deleted["reactions"] = json!([]);
        let mut threaded = new;
        threaded["thread"] = json!({"threadId": "t1", "title": "Dice"});
        let changes = view.diff(&[threaded, deleted], now + 3);
        assert!(changes.contains(&Change::Deleted("a".into())));
        assert!(changes.contains(&Change::ThreadCreated {
            thread: "t1".into(),
            title: "Dice".into(),
            anchor: "b".into()
        }));
        assert_eq!(view.threads(), ["b".to_owned()]);
        // Nothing changed: nothing found.
        let again = view.diff(&[], now + 4);
        assert!(again.is_empty());
    }

    #[test]
    fn messages_take_the_protocol_shape() {
        let shaped = message(&dto("a", "hi", 5), "Ada", Some("aa"));
        assert_eq!(shaped["id"], "a");
        assert_eq!(shaped["author"]["name"], "Ada");
        assert_eq!(shaped["author"]["bot"], true);
        assert_eq!(shaped["attachments"][0]["mime"], "image/png");
        assert_eq!(shaped["reply_to"], Value::Null);
        assert_eq!(shaped["created_at_ms"], 5);
    }
}
