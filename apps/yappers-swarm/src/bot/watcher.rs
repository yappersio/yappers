//! First-seen detection: the device rereads a conversation or channel when
//! the app's invalidation events name it (what would make the UI repaint),
//! and every conversation and channel on a fixed poll, and reports each item
//! or edit marker the first time it reads it. The cost is bounded: a reread
//! resumes its history cursor up to a page budget. Only the real end resets
//! it to newest; errors retain progress for the next event or existing poll.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use super::{
    Bot,
    view::{self, message_text, str_field},
};
use crate::{
    nonce::{self, Marker},
    now_ms, protocol,
};

/// Pages one reread takes at most; a target read for the first time takes
/// more.
const PAGES_PER_SCAN: usize = 3;
const PAGES_FIRST_SCAN: usize = 12;
const DEBOUNCE: Duration = Duration::from_millis(200);

/// Where an item was read.
#[derive(Clone, Debug)]
pub enum Location {
    Dm {
        peer: String,
        delivery_id: String,
        outgoing: bool,
    },
    Space {
        space: String,
        channel: String,
        message_id: String,
        create_operation_id: String,
    },
}

#[derive(Default)]
struct Dirty {
    all: bool,
    contacts: bool,
    spaces: bool,
    peers: BTreeSet<String>,
    channels: BTreeSet<(String, String)>,
}

#[derive(Default)]
struct Targets {
    peers: BTreeSet<String>,
    channels: BTreeSet<(String, String)>,
    scanned_peers: HashMap<String, Option<String>>,
    scanned_channels: HashMap<(String, String), Option<String>>,
}

pub struct Watcher {
    poll: Duration,
    seen: Mutex<HashMap<String, u64>>,
    index: Mutex<HashMap<String, Location>>,
    dirty: Mutex<Dirty>,
    targets: Mutex<Targets>,
    /// The delivery ids a `delivery` invalidation named: what makes the UI reread a tick (m12).
    deliveries: Mutex<std::collections::HashSet<String>>,
    wake: Notify,
}

impl Watcher {
    pub fn new(poll: Duration) -> Self {
        Self {
            poll,
            seen: Mutex::new(HashMap::new()),
            index: Mutex::new(HashMap::new()),
            dirty: Mutex::new(Dirty {
                all: true,
                ..Dirty::default()
            }),
            targets: Mutex::new(Targets::default()),
            deliveries: Mutex::new(std::collections::HashSet::new()),
            wake: Notify::new(),
        }
    }

    pub fn location(&self, nonce: &str) -> Option<Location> {
        self.index
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(nonce)
            .cloned()
    }

    /// Every marker read so far, with when.
    pub fn seen(&self) -> HashMap<String, u64> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether a `delivery` invalidation named `delivery_id`.
    pub fn delivery_invalidated(&self, delivery_id: &str) -> bool {
        self.deliveries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(delivery_id)
    }

    pub fn mark_all(&self) {
        self.dirty
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .all = true;
        self.wake.notify_one();
    }

    /// Records the markers of a DM read by a command (no event).
    pub fn note_dm(&self, peer: &str, message: &Value) {
        if let Some(text) = message_text(message)
            && let Some(item) = nonce::item_of(text)
            && let Some(delivery_id) = str_field(message, "deliveryId")
        {
            self.index
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    item,
                    Location::Dm {
                        peer: peer.to_owned(),
                        delivery_id: delivery_id.to_owned(),
                        outgoing: str_field(message, "direction") == Some("outgoing"),
                    },
                );
        }
    }

    pub fn note_space(&self, space: &str, channel: &str, message: &Value) {
        if let Some(text) = message_text(message)
            && let Some(item) = nonce::item_of(text)
            && let (Some(message_id), Some(create_operation_id)) = (
                str_field(message, "messageId"),
                str_field(message, "createOperationId"),
            )
        {
            self.index
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    item,
                    Location::Space {
                        space: space.to_owned(),
                        channel: channel.to_owned(),
                        message_id: message_id.to_owned(),
                        create_operation_id: create_operation_id.to_owned(),
                    },
                );
        }
    }

    /// Notes the markers of `text`, answering those never seen before.
    fn observe(&self, text: &str) -> Vec<Marker> {
        let markers = nonce::markers(text);
        if markers.is_empty() {
            return markers;
        }
        let now = now_ms();
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        markers
            .into_iter()
            .filter(|marker| {
                if seen.contains_key(marker.nonce()) {
                    false
                } else {
                    seen.insert(marker.nonce().to_owned(), now);
                    true
                }
            })
            .collect()
    }

    fn apply_event(&self, event: &Value) {
        let mut dirty = self.dirty.lock().unwrap_or_else(PoisonError::into_inner);
        if event.get("full").and_then(Value::as_bool) == Some(true) {
            dirty.all = true;
        }
        for scope in event
            .get("scopes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            match str_field(scope, "kind") {
                Some("conversation") => {
                    if let Some(peer) = str_field(scope, "peerAccountId") {
                        dirty.peers.insert(peer.to_owned());
                    }
                }
                Some("spaceChannel") => {
                    if let (Some(space), Some(channel)) =
                        (str_field(scope, "spaceId"), str_field(scope, "channelId"))
                    {
                        dirty
                            .channels
                            .insert((space.to_owned(), channel.to_owned()));
                    }
                }
                Some("delivery") => {
                    if let Some(delivery) = str_field(scope, "deliveryId") {
                        let mut deliveries = self
                            .deliveries
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if deliveries.len() >= 4_096 {
                            deliveries.clear();
                        }
                        deliveries.insert(delivery.to_owned());
                    }
                }
                Some("spaceList" | "space") => dirty.spaces = true,
                Some("account") => dirty.contacts = true,
                Some("dmHistory") => {
                    dirty.contacts = true;
                    let targets = self.targets.lock().unwrap_or_else(PoisonError::into_inner);
                    dirty.peers.extend(targets.peers.iter().cloned());
                }
                _ => {}
            }
        }
        drop(dirty);
        self.wake.notify_one();
    }
}

pub fn spawn(bot: Arc<Bot>, mut events: mpsc::UnboundedReceiver<Value>) {
    let watcher = Arc::clone(&bot.watcher);
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            watcher.apply_event(&event);
        }
    });
    tokio::spawn(async move {
        let poll = bot.watcher.poll;
        let mut ticker = tokio::time::interval(poll);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Ends on the bot's shutdown, so no timer of it is polled while the
        // runtime shuts down.
        let mut stopping = bot.stopping.subscribe();
        loop {
            tokio::select! {
                biased;
                _ = stopping.wait_for(|stopping| *stopping) => return,
                () = bot.watcher.wake.notified() => {}
                _ = ticker.tick() => bot.watcher.mark_all(),
            }
            tokio::select! {
                biased;
                _ = stopping.wait_for(|stopping| *stopping) => return,
                () = tokio::time::sleep(DEBOUNCE) => {}
            }
            bot.busy.timed(super::busy::WATCHER, scan_round(&bot)).await;
        }
    });
}

/// One pass over what is dirty.
pub async fn scan_round(bot: &Bot) -> usize {
    let watcher = &bot.watcher;
    let dirty = std::mem::take(&mut *watcher.dirty.lock().unwrap_or_else(PoisonError::into_inner));
    let via = if dirty.all { "poll" } else { "event" };
    if dirty.all || dirty.contacts {
        refresh_peers(bot).await;
    }
    if dirty.all || dirty.spaces {
        refresh_channels(bot).await;
    }
    let (peers, channels) = {
        let targets = watcher
            .targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let peers: Vec<String> = if dirty.all || dirty.contacts {
            targets.peers.iter().cloned().collect()
        } else {
            dirty.peers.iter().cloned().collect()
        };
        let mut channels: Vec<(String, String)> = if dirty.all || dirty.spaces {
            targets.channels.iter().cloned().collect()
        } else {
            Vec::new()
        };
        channels.extend(dirty.channels.iter().cloned());
        channels.sort();
        channels.dedup();
        (peers, channels)
    };
    let mut found = 0;
    for peer in peers {
        found += scan_peer(bot, &peer, via).await;
    }
    for (space, channel) in channels {
        found += scan_channel(bot, &space, &channel, via).await;
    }
    found
}

async fn refresh_peers(bot: &Bot) {
    let Ok(snapshot) = bot.state.snapshot() else {
        return;
    };
    let Ok(snapshot) = view::to_json(&snapshot) else {
        return;
    };
    let peers: BTreeSet<String> = snapshot
        .pointer("/account/contacts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|contact| str_field(contact, "accountId").map(str::to_owned))
        .collect();
    bot.watcher
        .targets
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .peers
        .extend(peers);
}

async fn refresh_channels(bot: &Bot) {
    let Ok(spaces) = bot.state.scoped_list_spaces().await else {
        return;
    };
    let Ok(spaces) = view::to_json(&spaces) else {
        return;
    };
    let ids: Vec<String> = spaces
        .get("spaces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|space| space.get("isMember").and_then(Value::as_bool) == Some(true))
        .filter_map(|space| str_field(space, "spaceId").map(str::to_owned))
        .collect();
    let mut channels = BTreeSet::new();
    for space in ids {
        if let Ok(list) = view::text_channels(bot, &space).await {
            for (channel, _) in list {
                channels.insert((space.clone(), channel));
            }
        }
    }
    bot.watcher
        .targets
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .channels = channels;
}

fn report(bot: &Bot, markers: Vec<Marker>, kind: &str, via: &str) -> usize {
    let at = now_ms();
    let count = markers.len();
    for marker in markers {
        let (nonce, edit) = match marker {
            Marker::Item(nonce) => (nonce, false),
            Marker::Edit(nonce) => (nonce, true),
        };
        bot.out.event(&json!({
            "event": protocol::EVENT_SEEN,
            "nonce": nonce,
            "at": at,
            "kind": kind,
            "edit": edit,
            "via": via,
        }));
    }
    count
}

async fn scan_peer(bot: &Bot, peer: &str, via: &str) -> usize {
    let cursor = bot
        .watcher
        .targets
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .scanned_peers
        .get(peer)
        .cloned();
    let pages = if cursor.is_none() {
        PAGES_FIRST_SCAN
    } else {
        PAGES_PER_SCAN
    };
    let mut before = cursor.flatten();
    let mut found = 0;
    let _ = view::conversation_pages_from(bot, peer, pages, &mut before, |batch| {
        for message in batch {
            bot.watcher.note_dm(peer, message);
            let new = message_text(message)
                .map(|text| bot.watcher.observe(text))
                .unwrap_or_default();
            found += report(bot, new, "dm", via);
        }
        false
    })
    .await;
    bot.watcher
        .targets
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .scanned_peers
        .insert(peer.to_owned(), before);
    found
}

async fn scan_channel(bot: &Bot, space: &str, channel: &str, via: &str) -> usize {
    let key = (space.to_owned(), channel.to_owned());
    let cursor = bot
        .watcher
        .targets
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .scanned_channels
        .get(&key)
        .cloned();
    let pages = if cursor.is_none() {
        PAGES_FIRST_SCAN
    } else {
        PAGES_PER_SCAN
    };
    let mut before = cursor.flatten();
    let mut found = 0;
    let _ = view::channel_pages_from(bot, space, channel, pages, &mut before, |batch| {
        for message in batch {
            bot.watcher.note_space(space, channel, message);
            let new = message_text(message)
                .map(|text| bot.watcher.observe(text))
                .unwrap_or_default();
            found += report(bot, new, "space", via);
        }
        false
    })
    .await;
    let mut targets = bot
        .watcher
        .targets
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    targets.scanned_channels.insert(key.clone(), before);
    targets.channels.insert(key);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_desktop_lib::swarm_hooks::{self, ScopedChannelAccessChoice};
    use std::{path::PathBuf, time::SystemTime};

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn long_offline_scan_reaches_older_messages_past_a_deleted_first_page() {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = Scratch(std::env::temp_dir().join(format!(
            "yappers-watcher-long-offline-{}-{unique}",
            std::process::id()
        )));
        std::fs::create_dir(&directory.0).unwrap();
        let state = swarm_hooks::open(directory.0.join("data"), None)
            .await
            .unwrap();
        state.create_account_with_password(None).await.unwrap();
        let space = view::to_json(
            &state
                .scoped_create_space("long offline observer".to_owned())
                .await
                .unwrap(),
        )
        .unwrap()["spaceId"]
            .as_str()
            .unwrap()
            .to_owned();
        let channel = view::to_json(
            &state
                .scoped_create_channel(
                    space.clone(),
                    "history".to_owned(),
                    ScopedChannelAccessChoice::Open,
                    None,
                )
                .await
                .unwrap(),
        )
        .unwrap()["channelId"]
            .as_str()
            .unwrap()
            .to_owned();
        let voice = swarm_hooks::SyntheticVoice::install(&state, directory.0.join("voice.jsonl"));
        let bot = Bot {
            name: "long-offline-regression".to_owned(),
            state,
            out: super::super::Output::new(),
            data_dir: directory.0.join("data"),
            work_dir: directory.0.clone(),
            watcher: Arc::new(Watcher::new(Duration::from_secs(15))),
            quit: Notify::new(),
            stopping: tokio::sync::watch::Sender::new(false),
            voice,
            mirror_revocations: super::super::mirror::Revocations::default(),
            seeders: super::super::seeder::Seeders::default(),
            hosted: super::super::hosted::Hosted::default(),
            busy: super::super::busy::Busy::default(),
            startup: std::sync::OnceLock::new(),
        };

        // Accumulate more than one page while the observer is offline.
        // Do not spawn the background watcher or network services.
        for index in 0..view::CHANNEL_PAGE + 2 {
            bot.state
                .scoped_send_text_for_request(
                    space.clone(),
                    channel.clone(),
                    format!("[n:{index:012x}] missed while offline"),
                    None,
                    None,
                    Vec::new(),
                    None,
                    None,
                )
                .await
                .unwrap();
        }
        let (before, complete) = view::channel_pages(&bot, &space, &channel, 3, |_| false)
            .await
            .unwrap();
        assert!(complete);
        assert_eq!(before.len(), view::CHANNEL_PAGE + 2);
        let oldest = nonce::item_of(message_text(before.last().unwrap()).unwrap()).unwrap();
        bot.state
            .scoped_delete_message(
                space.clone(),
                channel.clone(),
                str_field(&before[0], "createOperationId")
                    .unwrap()
                    .to_owned(),
            )
            .await
            .unwrap();
        let (visible, complete) = view::channel_pages(&bot, &space, &channel, 3, |_| false)
            .await
            .unwrap();
        assert!(complete);
        assert_eq!(visible[0]["content"]["kind"], "deleted");
        let available = visible
            .iter()
            .filter(|row| message_text(row).is_some())
            .count();
        assert_eq!(available, view::CHANNEL_PAGE + 1);

        // A repeated real scan must reach the older available messages,
        // even though the newest page contains a tombstone and known text.
        scan_channel(&bot, &space, &channel, "event").await;
        scan_channel(&bot, &space, &channel, "event").await;
        let seen = bot.watcher.seen();
        assert!(
            seen.contains_key(&oldest),
            "the older page was never observed"
        );
        assert_eq!(
            seen.len(),
            available,
            "every available marker must be observed"
        );

        // A budget stop keeps the next page, including after a failed read.
        let mut cursor = None;
        let (page, complete) =
            view::channel_pages_from(&bot, &space, &channel, 1, &mut cursor, |_| false)
                .await
                .unwrap();
        assert_eq!(page.len(), view::CHANNEL_PAGE);
        assert!(!complete);
        let checkpoint = cursor.clone();
        assert!(checkpoint.is_some());
        assert!(
            view::channel_pages_from(&bot, &space, "invalid", 1, &mut cursor, |_| false)
                .await
                .is_err()
        );
        assert_eq!(cursor, checkpoint);

        bot.watcher.seen.lock().unwrap().clear();
        let key = (space.clone(), channel.clone());
        bot.watcher
            .targets
            .lock()
            .unwrap()
            .scanned_channels
            .insert(key.clone(), cursor);
        scan_channel(&bot, &space, &channel, "event").await;
        assert_eq!(bot.watcher.seen().len(), 2, "resume at the older page");
        assert!(bot.watcher.seen().contains_key(&oldest));
        assert_eq!(
            bot.watcher.targets.lock().unwrap().scanned_channels[&key],
            None
        );
        scan_channel(&bot, &space, &channel, "poll").await;
        assert_eq!(
            bot.watcher.seen().len(),
            available,
            "restart after real end"
        );

        let invalid_key = (space.clone(), "invalid".to_owned());
        bot.watcher
            .targets
            .lock()
            .unwrap()
            .scanned_channels
            .insert(invalid_key.clone(), checkpoint.clone());
        scan_channel(&bot, &space, "invalid", "event").await;
        assert_eq!(
            bot.watcher.targets.lock().unwrap().scanned_channels[&invalid_key],
            checkpoint
        );
        for peer in ["invalid-peer", "another-invalid-peer"] {
            bot.watcher
                .targets
                .lock()
                .unwrap()
                .scanned_peers
                .insert(peer.to_owned(), Some("42".to_owned()));
            scan_peer(&bot, peer, "event").await;
            assert_eq!(
                bot.watcher.targets.lock().unwrap().scanned_peers[peer].as_deref(),
                Some("42")
            );
        }
        bot.state.shutdown_network().await;
    }
}
