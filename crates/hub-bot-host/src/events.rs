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
/// A4: the open-poll map is bounded; entries outside the last read window are dropped.
const MAX_POLLS: usize = 512;

/// A poll on one message as last seen: open or closed, and its result card.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PollSeen {
    message_id: String,
    closed: bool,
    results: Value,
}

/// One message as last seen.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    message_id: String,
    text: Option<String>,
    deleted: bool,
    reactions: BTreeMap<String, u64>,
    thread: Option<String>,
    poll: Option<PollSeen>,
}

/// What was seen in one channel (or thread) at its last read.
#[derive(Debug, Default)]
pub struct View {
    primed_at_ms: Option<u64>,
    messages: HashMap<String, Seen>,
    /// The oldest creation time on the last read when it was a full page: a message not seen
    /// before that is not newer than it is older history scrolling back into the page (a purge
    /// or prune removed the newer ones), not an event.
    floor_ms: Option<u64>,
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
        /// How many reactions of `emoji` were added since the last read (one for a removal):
        /// a read may find several, and a new message may arrive with some already.
        count: u64,
    },
    ThreadCreated {
        thread: String,
        title: String,
        anchor: String,
    },
    PollClosed {
        poll: String,
        results: Value,
    },
}

/// The poll card on `message` as this read sees it, and whether it is closed now.
fn poll_seen(message: &Value, now_ms: u64) -> Option<PollSeen> {
    let poll = &message["poll"];
    if !poll.is_object() {
        return None;
    }
    let ended_at_ms = poll["endedAtMs"].as_u64();
    let ends_at_ms = poll["endsAtMs"].as_u64();
    let closed = ended_at_ms.is_some() || ends_at_ms.is_some_and(|end| now_ms > end);
    let options: Vec<Value> = poll["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|option| json!({"text": option["text"], "count": option["count"]}))
        .collect();
    Some(PollSeen {
        message_id: message["messageId"].as_str().unwrap_or_default().to_owned(),
        closed,
        results: json!({
            "question": poll["question"],
            "options": options,
            "multiple": poll["multiple"],
            "total_votes": poll["totalVotes"],
            "ended_at_ms": ended_at_ms.or(ends_at_ms),
        }),
    })
}

fn seen(message: &Value, now_ms: u64) -> Seen {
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
        poll: poll_seen(message, now_ms),
    }
}

impl View {
    /// A channel first seen after its Space's prime: it is primed at the Space's prime time,
    /// so a message that arrived after the bot started is not mistaken for pre-start history.
    fn at_space_prime(primed_at_ms: Option<u64>) -> Self {
        Self {
            primed_at_ms,
            ..Self::default()
        }
    }

    /// Compares `page` (newest first, as the app reads it) with the last read, at `now_ms`.
    pub fn diff(&mut self, page: &[Value], now_ms: u64) -> Vec<Change> {
        let primed = self.primed_at_ms;
        let floor = self.floor_ms;
        let mut changes = Vec::new();
        let mut next = HashMap::with_capacity(page.len());
        // Oldest first, so events keep the channel's order.
        for message in page.iter().rev() {
            let Some(id) = message["createOperationId"].as_str() else {
                continue;
            };
            let now = seen(message, now_ms);
            if let Some(primed_at) = primed {
                match self.messages.get(id) {
                    None => {
                        let created = message["createdAtMs"].as_u64().unwrap_or(0);
                        if !now.deleted
                            && created.saturating_add(BACKFILL_MS) >= primed_at
                            && floor.is_none_or(|floor| created > floor)
                        {
                            changes.push(Change::Created(message.clone()));
                            // Reactions that reached the message before this first read
                            // (rank 66: a member's entry right after the bot's post) are
                            // additions all the same.
                            for (emoji, count) in &now.reactions {
                                if *count > 0 {
                                    changes.push(Change::Reaction {
                                        id: id.to_owned(),
                                        message_id: now.message_id.clone(),
                                        emoji: emoji.clone(),
                                        added: true,
                                        count: *count,
                                    });
                                }
                            }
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
                                    count: count.abs_diff(old),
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
                                    count: before.reactions.get(emoji).copied().unwrap_or(1),
                                });
                            }
                        }
                        if let Some(poll) = &now.poll
                            && poll.closed
                            && before.poll.as_ref().is_none_or(|before| !before.closed)
                        {
                            changes.push(Change::PollClosed {
                                poll: poll.message_id.clone(),
                                results: poll.results.clone(),
                            });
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
        self.floor_ms = (page.len() >= PAGE)
            .then(|| {
                page.iter()
                    .filter_map(|message| message["createdAtMs"].as_u64())
                    .min()
            })
            .flatten();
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

/// The message's parsed mentions (`ScopedMessageView::references`, the same data the
/// app draws): member and role ids, plus the Everyone flag a future host may add.
pub fn mentions(dto: &Value) -> Value {
    let mut users = Vec::new();
    let mut roles = Vec::new();
    for reference in dto["references"].as_array().into_iter().flatten() {
        let Some(id) = reference["id"].as_str() else {
            continue;
        };
        match reference["kind"].as_str() {
            Some("member") if !users.iter().any(|seen| seen == id) => users.push(id.to_owned()),
            Some("role") if !roles.iter().any(|seen| seen == id) => roles.push(id.to_owned()),
            _ => {}
        }
    }
    json!({
        "users": users,
        "roles": roles,
        "everyone": dto["mentionsEveryone"].as_bool().unwrap_or(false),
    })
}

/// Whether `dto` mentions the bot: by a parsed member reference to its account, or by the
/// host's own role-mention flag (it resolved the roles this reader holds).
pub fn mentions_bot(dto: &Value, own: Option<&str>) -> bool {
    own.is_some_and(|own| {
        dto["references"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|reference| {
                reference["kind"].as_str() == Some("member")
                    && reference["id"].as_str() == Some(own)
            })
    }) || dto["roleMention"] == true
        || dto["mentionsEveryone"] == true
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

/// An open poll whose scheduled end has not been seen by a read yet.
#[derive(Debug)]
struct PollDue {
    thread: Option<String>,
    poll: PollSeen,
    ends_at_ms: Option<u64>,
}

/// Reads changes for the watched Spaces and answers their events.
pub struct EventSource {
    views: HashMap<(String, String, Option<String>), View>,
    /// When each Space was primed; a channel first seen later starts from it.
    space_primed_at: BTreeMap<String, u64>,
    members: HashMap<(String, String), MemberState>,
    names: HashMap<(String, String), String>,
    polls: HashMap<(String, String, String), PollDue>,
    own: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

impl EventSource {
    pub fn new(own: Option<String>) -> Self {
        Self {
            views: HashMap::new(),
            space_primed_at: BTreeMap::new(),
            members: HashMap::new(),
            names: HashMap::new(),
            polls: HashMap::new(),
            own,
        }
    }

    /// `poll_closed` events whose scheduled end has passed since the last read, answered
    /// from the poll card the last read stored (no channel read of its own).
    pub fn close_due_polls(&mut self, now_ms: u64) -> Vec<Routed> {
        let mut routed = Vec::new();
        for ((space, channel, _), due) in &mut self.polls {
            if due.poll.closed {
                continue;
            }
            let Some(end) = due.ends_at_ms else {
                continue;
            };
            if now_ms <= end {
                continue;
            }
            due.poll.closed = true;
            due.poll.results["ended_at_ms"] = json!(end);
            let mut event = protocol::event(
                "poll_closed",
                json!({"channel": channel, "thread": due.thread, "poll": due.poll.message_id,
                    "results": due.poll.results}),
            );
            event["space"] = json!(space);
            routed.push(Routed {
                space: space.clone(),
                actor: None,
                text: None,
                event,
            });
        }
        routed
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
            let primed_at = hub_core_now_ms();
            self.space_primed_at.insert(space.clone(), primed_at);
            for channel in channels["channels"].as_array().into_iter().flatten() {
                if let Some(channel) = channel["channelId"].as_str() {
                    let _ = self.read(account, space, channel, None, true).await;
                }
            }
        }
    }

    /// Waits for the next batch of changes; `None` once they end. Cancellation-safe (it only
    /// waits on the subscription, then takes what is queued without waiting), so it may race
    /// other wake-ups in a `select!`; the batch is then read with [`Self::read_batch`] outside it,
    /// never cut short. A lagged subscription loses nothing a later read still shows.
    pub async fn next_batch(
        changes: &mut tokio::sync::broadcast::Receiver<StateInvalidation>,
    ) -> Option<Vec<StateInvalidation>> {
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
        Some(batch)
    }

    /// Answers the events of `batch` for `watched` (`None` is every Space).
    pub async fn read_batch(
        &mut self,
        account: &dyn BotAccount,
        batch: &[StateInvalidation],
        watched: Option<&BTreeSet<String>>,
    ) -> Vec<Routed> {
        let watches = |space: &str| watched.is_none_or(|spaces| spaces.contains(space));
        let mut channels = BTreeSet::new();
        let mut members = BTreeSet::new();
        for change in batch {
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
        routed
    }

    /// A4: records the open polls of one read and bounds the map to its read window.
    fn track_polls(
        &mut self,
        space: &str,
        channel: &str,
        thread: &Option<String>,
        messages: &[Value],
        now_ms: u64,
    ) {
        for message in messages {
            let Some(message_id) = message["messageId"].as_str() else {
                continue;
            };
            let key = (space.to_owned(), channel.to_owned(), message_id.to_owned());
            let Some(poll) = poll_seen(message, now_ms) else {
                self.polls.remove(&key);
                continue;
            };
            if poll.closed {
                self.polls.remove(&key);
                continue;
            }
            self.polls.insert(
                key,
                PollDue {
                    thread: thread.clone(),
                    poll,
                    ends_at_ms: message["poll"]["endsAtMs"].as_u64(),
                },
            );
        }
        let window: BTreeSet<&str> = messages
            .iter()
            .filter_map(|message| message["messageId"].as_str())
            .collect();
        self.polls
            .retain(|(held_space, held_channel, message_id), due| {
                let same_lane =
                    held_space == space && held_channel == channel && due.thread == *thread;
                !same_lane || window.contains(message_id.as_str())
            });
        if self.polls.len() > MAX_POLLS {
            let excess = self.polls.len() - MAX_POLLS;
            for key in self.polls.keys().take(excess).cloned().collect::<Vec<_>>() {
                self.polls.remove(&key);
            }
        }
    }

    async fn read_with_threads(
        &mut self,
        account: &dyn BotAccount,
        space: &str,
        channel: &str,
    ) -> Vec<Routed> {
        let mut routed = self.read(account, space, channel, None, false).await;
        let threads = self
            .views
            .get(&(space.to_owned(), channel.to_owned(), None))
            .map(|view| view.threads().to_vec())
            .unwrap_or_default();
        for anchor in threads {
            routed.extend(
                self.read(account, space, channel, Some(anchor), false)
                    .await,
            );
        }
        routed
    }

    async fn read(
        &mut self,
        account: &dyn BotAccount,
        space: &str,
        channel: &str,
        thread: Option<String>,
        priming: bool,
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
        let late_prime = (!priming)
            .then(|| self.space_primed_at.get(space).copied())
            .flatten();
        let view = self
            .views
            .entry(key)
            .or_insert_with(|| View::at_space_prime(late_prime));
        let changes = view.diff(&messages, now_ms);
        self.track_polls(space, channel, &thread, &messages, now_ms);
        let mut routed = Vec::new();
        for change in changes {
            let (created, dto) = match change {
                Change::Created(dto) => (true, dto),
                Change::Edited(dto) => (false, dto),
                other => {
                    routed.extend(
                        self.other_change(account, space, channel, &thread, other)
                            .await,
                    );
                    continue;
                }
            };
            let author = dto["authorAccountId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let name = self.name(account, space, &author).await;
            let fields = json!({"channel": channel, "thread": thread,
                "mentions": mentions(&dto),
                "mentions_bot": mentions_bot(&dto, self.own.as_deref()),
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
    ) -> Vec<Routed> {
        let routed = |name: &str, fields: Value, actor: Option<String>| {
            let mut event = protocol::event(name, fields);
            event["space"] = json!(space);
            Routed {
                space: space.to_owned(),
                actor,
                text: None,
                event,
            }
        };
        match change {
            Change::Created(_) | Change::Edited(_) => Vec::new(),
            Change::Deleted(id) => vec![routed(
                "message_deleted",
                json!({"channel": channel, "thread": thread, "message_id": id}),
                None,
            )],
            Change::Reaction {
                id,
                emoji,
                added: false,
                ..
            } => {
                // Who took a reaction back is no longer listed.
                vec![routed(
                    "reaction_removed",
                    json!({"channel": channel, "thread": thread, "message_id": id,
                        "emoji": emoji, "account": Value::Null}),
                    None,
                )]
            }
            Change::Reaction {
                id,
                message_id,
                emoji,
                added: true,
                count,
            } => {
                // Reactors are listed in the order they reacted: the `count` added since the
                // last read are the newest of them, each its own event (rank 66: two entries
                // between reads, or one before the bot first saw its post, are two and one).
                let reactors: Vec<String> = account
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
                        Some(
                            r["accountIds"]
                                .as_array()?
                                .iter()
                                .filter_map(|id| id.as_str().map(str::to_owned))
                                .collect(),
                        )
                    })
                    .unwrap_or_default();
                let added = usize::try_from(count).unwrap_or(usize::MAX).max(1);
                let newest = &reactors[reactors.len().saturating_sub(added)..];
                if newest.is_empty() {
                    return vec![routed(
                        "reaction_added",
                        json!({"channel": channel, "thread": thread, "message_id": id,
                            "emoji": emoji, "account": Value::Null}),
                        None,
                    )];
                }
                newest
                    .iter()
                    .map(|reactor| {
                        routed(
                            "reaction_added",
                            json!({"channel": channel, "thread": thread, "message_id": id,
                                "emoji": emoji, "account": reactor}),
                            Some(reactor.clone()),
                        )
                    })
                    .collect()
            }
            Change::ThreadCreated {
                thread: id,
                title,
                anchor,
            } => vec![routed(
                "thread_created",
                json!({"channel": channel, "thread": id, "title": title, "anchor": anchor}),
                None,
            )],
            Change::PollClosed { poll, results } => vec![routed(
                "poll_closed",
                json!({"channel": channel, "thread": thread, "poll": poll,
                    "results": results}),
                None,
            )],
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

/// The wall clock the event source compares poll ends with.
pub fn now_ms() -> u64 {
    hub_core_now_ms()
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

    /// Rank 66: reactions a new message already holds at its first read are additions, and a
    /// read that finds several more reports how many.
    #[test]
    fn reactions_before_the_first_read_and_between_reads_are_counted() {
        let now = 1_000_000_000;
        let mut view = View::default();
        assert!(view.diff(&[dto("a", "hi", now - 5)], now).is_empty());

        let mut post = dto("b", "giveaway", now + 1);
        post["reactions"] = json!([{"emoji": "🎉", "count": 2}]);
        let changes = view.diff(&[post.clone()], now + 2);
        assert!(matches!(&changes[0], Change::Created(m) if m["createOperationId"] == "b"));
        assert!(
            matches!(&changes[1], Change::Reaction { emoji, added: true, count: 2, message_id, .. }
                if emoji == "🎉" && message_id == "m-b"),
            "{changes:?}"
        );

        post["reactions"] = json!([{"emoji": "🎉", "count": 5}]);
        let changes = view.diff(&[post.clone()], now + 3);
        assert!(
            matches!(
                &changes[..],
                [Change::Reaction {
                    added: true,
                    count: 3,
                    ..
                }]
            ),
            "{changes:?}"
        );
        post["reactions"] = json!([{"emoji": "🎉", "count": 4}]);
        let changes = view.diff(&[post], now + 4);
        assert!(
            matches!(
                &changes[..],
                [Change::Reaction {
                    added: false,
                    count: 1,
                    ..
                }]
            ),
            "{changes:?}"
        );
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

    #[test]
    fn mentions_come_from_the_hosts_parsed_references() {
        let mut mentioned = dto("a", "@Ada @Mods hi", 5);
        mentioned["references"] = json!([
            {"kind": "member", "id": "aa"},
            {"kind": "member", "id": "bb"},
            {"kind": "member", "id": "aa"},
            {"kind": "role", "id": "cc"},
            {"kind": "channel", "id": "dd"}
        ]);
        mentioned["mentionsEveryone"] = json!(true);
        assert_eq!(
            mentions(&mentioned),
            json!({"users": ["aa", "bb"], "roles": ["cc"], "everyone": true})
        );
        assert!(mentions_bot(&mentioned, Some("bb")));
        // Everyone mentions the bot too.
        assert!(mentions_bot(&mentioned, Some("ee")));
        mentioned["mentionsEveryone"] = json!(false);
        assert!(!mentions_bot(&mentioned, Some("ee")));
        // The host's role flag is reader-specific: it is the bot's own role mention.
        mentioned["roleMention"] = json!(true);
        assert!(mentions_bot(&mentioned, Some("ee")));
        // A plain `@Ada` in the text is no mention unless the host parsed it.
        assert_eq!(
            mentions(&dto("b", "@Ada", 5)),
            json!({"users": [], "roles": [], "everyone": false})
        );
    }

    /// A channel created after the bot started starts from the Space's prime, so its first
    /// fresh message is an event.
    #[test]
    fn a_channel_first_seen_after_start_emits_its_first_fresh_message() {
        let now = 1_000_000_000;
        let mut source = EventSource::new(None);
        source.space_primed_at.insert("s".into(), now);
        let mut late = View::at_space_prime(source.space_primed_at.get("s").copied());
        let changes = late.diff(&[dto("new", "hello", now + 5)], now + 10);
        assert!(matches!(&changes[..], [Change::Created(m)] if m["createOperationId"] == "new"));
    }

    /// A channel present at start still only primes: its recent history is not replayed.
    #[test]
    fn a_channel_present_at_start_only_primes() {
        let now = 1_000_000_000;
        let mut existing = View::default();
        assert!(
            existing
                .diff(&[dto("old", "recent history", now - 5)], now)
                .is_empty()
        );
        let changes = existing.diff(&[dto("new", "after start", now + 5)], now + 10);
        assert_eq!(changes.len(), 1);
        assert!(matches!(&changes[0], Change::Created(m) if m["createOperationId"] == "new"));
    }

    /// A late channel's pre-start history stays history.
    #[test]
    fn an_old_message_in_a_late_channel_is_not_emitted() {
        let now = 1_000_000_000;
        let mut late = View::at_space_prime(Some(now));
        let old = dto("old", "before the bot", now - BACKFILL_MS - 1);
        assert!(late.diff(&[old], now + 60_000).is_empty());
    }

    /// A4: polls outside the read window are dropped, and the map stays capped.
    #[test]
    fn open_polls_stay_inside_the_read_window_and_the_cap() {
        let now = 1_000_000_000;
        let mut source = EventSource::new(None);
        let mut poll = dto("a", "Poll: lunch?", now - 5);
        poll["poll"] = json!({
            "question": "Lunch?",
            "options": [{"text": "Pizza", "count": 0, "chosen": false}],
            "multiple": false,
            "endedAtMs": null,
            "endsAtMs": now + 60_000,
            "totalVotes": 0
        });
        source.track_polls("s", "c", &None, &[poll], now);
        assert_eq!(source.polls.len(), 1);
        // A page without the poll drops it as outside the window.
        source.track_polls("s", "c", &None, &[dto("b", "hi", now)], now);
        assert!(source.polls.is_empty());
        // More open polls than the cap keep only the first MAX_POLLS.
        for index in 0..MAX_POLLS + 5 {
            let mut poll = dto(&format!("p{index}"), "Poll: lunch?", now - 5);
            poll["poll"] = json!({
                "question": "Lunch?",
                "options": [{"text": "Pizza", "count": 0, "chosen": false}],
                "multiple": false,
                "endedAtMs": null,
                "endsAtMs": now + 60_000,
                "totalVotes": 0
            });
            source.track_polls("s", &format!("c{index}"), &None, &[poll], now);
        }
        assert_eq!(source.polls.len(), MAX_POLLS);
    }

    #[test]
    fn a_scheduled_poll_end_needs_no_channel_read() {
        let mut source = EventSource::new(None);
        source.polls.insert(
            ("s".into(), "c".into(), "m".into()),
            PollDue {
                thread: None,
                poll: PollSeen {
                    message_id: "m".into(),
                    closed: false,
                    results: json!({"question": "Lunch?", "total_votes": 2}),
                },
                ends_at_ms: Some(100),
            },
        );
        assert!(source.close_due_polls(100).is_empty());
        let routed = source.close_due_polls(101);
        assert_eq!(routed.len(), 1);
        assert_eq!(routed[0].event["event"], "poll_closed");
        assert_eq!(routed[0].event["poll"], "m");
        assert!(source.close_due_polls(102).is_empty());
    }

    #[test]
    fn a_poll_that_closes_becomes_one_event() {
        let now = 1_000_000_000;
        let mut open = dto("a", "Poll: lunch?", now - 5);
        open["poll"] = json!({
            "question": "Lunch?",
            "options": [{"text": "Pizza", "count": 2, "chosen": false}],
            "multiple": false,
            "endedAtMs": null,
            "endsAtMs": now + 60_000,
            "totalVotes": 2
        });
        let mut view = View::default();
        assert!(view.diff(&[open.clone()], now).is_empty());
        let mut closed = open.clone();
        closed["poll"]["endedAtMs"] = json!(now + 1);
        let changes = view.diff(&[closed.clone()], now + 2);
        assert_eq!(changes.len(), 1);
        assert!(matches!(&changes[0], Change::PollClosed { poll, results }
            if poll == "m-a" && results["total_votes"] == 2 && results["question"] == "Lunch?"));
        assert!(view.diff(&[closed], now + 3).is_empty());
    }

    /// BM-1: a message that scrolls back into the page after newer ones were purged is not new.
    #[test]
    fn a_message_that_reenters_the_page_is_not_created_again() {
        let now = 1_000_000_000;
        let mut view = View::default();
        assert!(view.diff(&[dto("old", "hi", now - 5)], now).is_empty());
        let command = dto("cmd", "/coin transfer @bob 100", now + 1);
        let first = view.diff(&[command.clone(), dto("old", "hi", now - 5)], now + 2);
        assert!(matches!(&first[..], [Change::Created(m)] if m["createOperationId"] == "cmd"));
        // PAGE newer messages of a spammer: the command is outside the page now.
        let spam: Vec<Value> = (0..PAGE)
            .rev()
            .map(|i| dto(&format!("s{i}"), "spam", now + 10 + i as u64))
            .collect();
        view.diff(&spam, now + 100);
        // A moderator purges the spammer: the page shows the command again.
        let after_purge = view.diff(&[command, dto("old", "hi", now - 5)], now + 200);
        assert!(after_purge.is_empty(), "replayed: {after_purge:?}");
    }
}
