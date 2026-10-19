//! First-seen detection: the device rereads a conversation or channel when
//! the app's invalidation events name it (what would make the UI repaint),
//! and every conversation and channel on a fixed poll, and reports each item
//! or edit marker the first time it reads it. The cost is bounded: a reread
//! takes the newest pages only, and pages further back only while a whole
//! page was new to it.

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
    scanned_peers: BTreeSet<String>,
    scanned_channels: BTreeSet<(String, String)>,
}

pub struct Watcher {
    poll: Duration,
    seen: Mutex<HashMap<String, u64>>,
    index: Mutex<HashMap<String, Location>>,
    dirty: Mutex<Dirty>,
    targets: Mutex<Targets>,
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
        loop {
            tokio::select! {
                () = bot.watcher.wake.notified() => {}
                _ = ticker.tick() => bot.watcher.mark_all(),
            }
            tokio::time::sleep(DEBOUNCE).await;
            scan_round(&bot).await;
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
    let first = !bot
        .watcher
        .targets
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .scanned_peers
        .contains(peer);
    let pages = if first {
        PAGES_FIRST_SCAN
    } else {
        PAGES_PER_SCAN
    };
    let mut found = 0;
    let result = view::conversation_pages(bot, peer, pages, |batch| {
        let mut all_new = !batch.is_empty();
        for message in batch {
            bot.watcher.note_dm(peer, message);
            let new = message_text(message)
                .map(|text| bot.watcher.observe(text))
                .unwrap_or_default();
            if new.is_empty() {
                all_new = false;
            }
            found += report(bot, new, "dm", via);
        }
        !all_new
    })
    .await;
    if result.is_ok() {
        bot.watcher
            .targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .scanned_peers
            .insert(peer.to_owned());
    }
    found
}

async fn scan_channel(bot: &Bot, space: &str, channel: &str, via: &str) -> usize {
    let key = (space.to_owned(), channel.to_owned());
    let first = !bot
        .watcher
        .targets
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .scanned_channels
        .contains(&key);
    let pages = if first {
        PAGES_FIRST_SCAN
    } else {
        PAGES_PER_SCAN
    };
    let mut found = 0;
    let result = view::channel_pages(bot, space, channel, pages, |batch| {
        let mut all_new = !batch.is_empty();
        for message in batch {
            bot.watcher.note_space(space, channel, message);
            let new = message_text(message)
                .map(|text| bot.watcher.observe(text))
                .unwrap_or_default();
            if new.is_empty() {
                all_new = false;
            }
            found += report(bot, new, "space", via);
        }
        !all_new
    })
    .await;
    if result.is_ok() {
        let mut targets = bot
            .watcher
            .targets
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        targets.scanned_channels.insert(key.clone());
        targets.channels.insert(key);
    }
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
        state.create_account().await.unwrap();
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
            voice,
        };

        // Accumulate more than one page while the observer is offline.
        // Do not spawn the background watcher or network services.
        for index in 0..view::CHANNEL_PAGE + 2 {
            bot.state
                .scoped_send_text(
                    space.clone(),
                    channel.clone(),
                    format!("[n:{index:012x}] missed while offline"),
                    None,
                    Vec::new(),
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
        bot.state.shutdown_network().await;
        assert!(
            seen.contains_key(&oldest),
            "the older page was never observed"
        );
        assert_eq!(
            seen.len(),
            available,
            "every available marker must be observed"
        );
    }
}
