//! Notifications while the webview is paused (test round 2026-10-15 #3, Android).
//!
//! In the foreground the webview's watchers decide what notifies (`app/notifications/`). Android
//! pauses the webview when the app leaves the screen, so from the window's `Suspended` to its
//! `Resumed` this module decides instead, from the same events the webview would have heard:
//! a `Conversation` or `SpaceChannel` invalidation, and a DM call that starts ringing here.
//! Nothing polls: it only reads the newest page of the conversation an event names.
//!
//! The rules are the webview's (`notificationDecision.ts`), on a snapshot the webview pushes
//! whenever they or the names change ([`set_background_notify_policy`]): notifications on, Do Not
//! Disturb, muted Spaces, channels and chats, each Space's level (all, only mentions, nothing),
//! whether content shows, the names the reader is mentioned by and the localized wording. While
//! the app is locked every notice is the locked one. A message is news once: the newest one past
//! what this module already told of, and never one older than the moment the app went to the
//! background (the webview told of those).
//!
//! The decision is platform-neutral; only Android shows it (`android_background.rs`), one
//! notification per conversation so the webview's own after a resume replaces it.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use hub_app::{
    ScopedMessageContent, ScopedMessageView, ScopedReplyState, ScopedTextReference,
    ScopedTextReferenceTarget,
};
use hub_core::ids::{AccountId, RoomChannelId, RoomId, RoomOperationId};
use hub_core::sync::LockExt;
use hub_store::{ChatLockTarget, RoomScopedReadMarkerPosition};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::Deserialize;

/// The most entries a list or map of the policy may carry.
const MAX_POLICY_ENTRIES: usize = 4_096;
/// The longest body, in characters, as `MAX_NOTICE_BODY` in `notificationText.ts`.
const MAX_NOTICE_BODY: usize = 160;
/// The newest messages read for an event: what can have arrived since the last one.
const PAGE_MESSAGES: usize = 20;
/// The conversations whose last notified message is remembered.
const MAX_REMEMBERED: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Level {
    All,
    Mentions,
    Nothing,
}

/// The wording, from the catalog: templates with `{space}`, `{channel}`, `{sender}`, `{text}`
/// and `{name}` where the webview's functions take arguments.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NoticeCopy {
    new_message: String,
    new_mention: String,
    /// `{count}` new messages, for a summary whose text does not show.
    new_messages: String,
    /// `{count}` new messages with the newest `{text}`, for a summary that shows it.
    summary_body: String,
    channel_title: String,
    channel_only_title: String,
    channel_body: String,
    mention_body: String,
    call_title: String,
    call_title_hidden: String,
    call_video_title: String,
    call_video_title_hidden: String,
    call_body: String,
    locked_title: String,
    locked_body: String,
    /// The Android `dataSync` notice while files cross in the background.
    transfer_channel: String,
    transfer_title: String,
    /// `{count}` transfers running.
    transfer_body: String,
    /// #173: the content-free notice of a locked chat, one message or several.
    notice_one: String,
    notice_many: String,
    /// A Yapp reminder's title, a fixed host label the Yapp cannot write: `{app}` (its name,
    /// never one posing as the product) and `{chat}` (`webxdc/reminders.rs`).
    #[serde(default)]
    yapp_title: String,
    /// A Yapp reminder's body while message text is hidden.
    #[serde(default)]
    yapp_hidden_body: String,
    /// The one summary of late Yapp reminders: `{count}` and `{apps}`.
    #[serde(default)]
    yapp_missed_title: String,
    #[serde(default)]
    yapp_missed_body: String,
}

/// #173: the localized words a locked chat's content-free notice uses. Desktop only:
/// the mobile background notice is built by the native code.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatLockNoticeCopy {
    pub notice_one: String,
    pub notice_many: String,
    /// H6: the locked app's notice body, put on every notice while the app is locked; when absent
    /// the content-free `notice_one` stands in.
    #[serde(default)]
    pub app_locked: String,
}

/// What the device knows of a Space or a group: its name, its channels' names, whether it is a
/// group chat (muted as `group:<id>`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpaceFacts {
    #[serde(default)]
    name: String,
    #[serde(default)]
    group: bool,
    #[serde(default)]
    channels: HashMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Policy {
    account_id: String,
    enabled: bool,
    show_content: bool,
    do_not_disturb: bool,
    /// Decisions from the webview's typed event registry; this is local policy, never wire data.
    events_enabled: HashMap<String, bool>,
    #[serde(default)]
    muted_spaces: Vec<String>,
    /// `<space>/<channel>`, as `channelMuteKey`.
    #[serde(default)]
    muted_channels: Vec<String>,
    /// `dm:<peer>` and `group:<space>`, as the chat preferences.
    #[serde(default)]
    muted_chats: Vec<String>,
    /// The level of each Space the webview knows; a Space it does not know notifies of mentions.
    #[serde(default)]
    levels: HashMap<String, Level>,
    #[serde(default)]
    own_names: Vec<String>,
    /// Accepted friends and the names the device shows for them.
    #[serde(default)]
    contacts: HashMap<String, String>,
    #[serde(default)]
    spaces: HashMap<String, SpaceFacts>,
    copy: NoticeCopy,
}

impl Policy {
    fn bounded(&self) -> bool {
        [
            self.muted_spaces.len(),
            self.muted_channels.len(),
            self.muted_chats.len(),
            self.levels.len(),
            self.own_names.len(),
            self.contacts.len(),
            self.spaces.len(),
        ]
        .into_iter()
        .all(|count| count <= MAX_POLICY_ENTRIES)
            && self.events_enabled.len() <= 64
            && self
                .spaces
                .values()
                .all(|space| space.channels.len() <= MAX_POLICY_ENTRIES)
    }

    /// Whether anything can notify at all.
    fn open(&self) -> bool {
        self.enabled && !self.do_not_disturb
    }

    fn event_enabled(&self, kind: &str) -> bool {
        self.events_enabled.get(kind).copied().unwrap_or(false)
    }

    fn message_wakes_enabled(&self) -> bool {
        [
            "directMessage",
            "channelMessage",
            "mention",
            "reply",
            "roleMention",
        ]
        .iter()
        .any(|kind| self.event_enabled(kind))
    }

    fn chat_muted(&self, key: &str) -> bool {
        self.muted_chats.iter().any(|muted| muted == key)
    }
}

/// One notification: its words and the conversation a tap opens (`noticeTarget.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Notice {
    pub title: String,
    pub body: String,
    pub target: Option<String>,
}

pub(crate) type AndroidNoticeTask = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub(crate) struct AndroidNoticeQueue {
    /// Some while the account's single adapter worker is scheduled or running.
    pending: Mutex<Option<VecDeque<AndroidNoticeTask>>>,
    privacy: Mutex<AndroidNoticePrivacy>,
    displayed: Mutex<HashMap<AndroidNoticeChannel, RoomScopedReadMarkerPosition>>,
}

#[derive(Default)]
struct AndroidNoticePrivacy {
    generation: u64,
    changes: usize,
}

impl AndroidNoticeQueue {
    pub(crate) fn submit(
        self: &Arc<Self>,
        work: impl FnOnce() + Send + 'static,
        schedule: impl FnOnce(AndroidNoticeTask),
    ) {
        {
            let mut pending = self.pending.lock_unpoisoned();
            if let Some(pending) = pending.as_mut() {
                pending.push_back(Box::new(work));
                return;
            }
            *pending = Some(VecDeque::from([Box::new(work) as AndroidNoticeTask]));
        }
        let queue = Arc::clone(self);
        schedule(Box::new(move || {
            loop {
                let next = {
                    let mut pending = queue.pending.lock_unpoisoned();
                    let next = pending.as_mut().and_then(VecDeque::pop_front);
                    if next.is_none() {
                        *pending = None;
                    }
                    next
                };
                let Some(next) = next else { return };
                // The adapter answers after the Android UI action completes.
                next();
            }
        }));
    }

    pub(crate) fn generation(&self) -> Option<u64> {
        let privacy = self.privacy.lock_unpoisoned();
        (privacy.changes == 0).then_some(privacy.generation)
    }

    pub(crate) fn begin_privacy_change(&self) {
        let mut privacy = self.privacy.lock_unpoisoned();
        privacy.generation = privacy.generation.wrapping_add(1);
        privacy.changes += 1;
    }

    pub(crate) fn end_privacy_change(&self) {
        self.privacy.lock_unpoisoned().changes -= 1;
    }

    pub(crate) fn can_display(
        &self,
        target: &AndroidWarmTarget,
        marker: impl FnOnce(AndroidNoticeChannel) -> Option<Option<RoomScopedReadMarkerPosition>>,
    ) -> bool {
        self.generation() == Some(target.generation)
            && target.channel().is_ok_and(|channel| {
                channel.is_none_or(|(channel, position)| {
                    marker(channel).is_some_and(|read| read < Some(position))
                })
            })
            && self.generation() == Some(target.generation)
    }

    pub(crate) fn display_if_current(
        &self,
        target: &AndroidWarmTarget,
        marker: impl FnOnce(AndroidNoticeChannel) -> Option<Option<RoomScopedReadMarkerPosition>>,
        display: impl FnOnce() -> bool,
    ) -> bool {
        if !self.can_display(target, marker) {
            return false;
        }
        // The UI commits the receipt and notification synchronously while this
        // generation is valid. A chat-lock command enters the same gate before
        // it changes the lock or the hidden setting.
        let privacy = self.privacy.lock_unpoisoned();
        privacy.changes == 0 && privacy.generation == target.generation && display()
    }

    pub(crate) fn displayed(
        &self,
        channel: AndroidNoticeChannel,
        position: RoomScopedReadMarkerPosition,
    ) {
        self.displayed.lock_unpoisoned().insert(channel, position);
    }

    pub(crate) fn may_dismiss(
        &self,
        channel: AndroidNoticeChannel,
        through: Option<RoomScopedReadMarkerPosition>,
    ) -> bool {
        self.displayed
            .lock_unpoisoned()
            .get(&channel)
            .is_none_or(|position| Some(*position) <= through)
    }

    pub(crate) fn dismissed(&self, channel: AndroidNoticeChannel) {
        self.displayed.lock_unpoisoned().remove(&channel);
    }

    pub(crate) fn cleared(&self) {
        self.displayed.lock_unpoisoned().clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AndroidNoticeChannel {
    pub room: RoomId,
    pub channel: RoomChannelId,
}

impl AndroidNoticeChannel {
    fn tag(self) -> String {
        use crate::state::encode_id;
        format!(
            "channel:{}/{}",
            encode_id(self.room.as_bytes()),
            encode_id(self.channel.as_bytes())
        )
    }

    pub(crate) fn from_tag(tag: &str) -> Option<Self> {
        let (room, channel) = tag.strip_prefix("channel:")?.split_once('/')?;
        let room = data_encoding::HEXLOWER
            .decode(room.as_bytes())
            .ok()?
            .try_into()
            .ok()?;
        let channel = data_encoding::HEXLOWER
            .decode(channel.as_bytes())
            .ok()?
            .try_into()
            .ok()?;
        Some(Self {
            room: RoomId::from_bytes(room),
            channel: RoomChannelId::from_bytes(channel),
        })
    }
}

/// The existing Android plugin forwards this private envelope in its target argument.
/// Only navigation, never the envelope, is saved in a tap receipt.
#[derive(serde::Serialize, Deserialize)]
pub(crate) struct AndroidWarmTarget {
    pub session: u64,
    pub generation: u64,
    pub tag: Option<String>,
    position: Option<String>,
    pub navigation: Option<String>,
}

impl AndroidWarmTarget {
    pub(crate) fn new(
        notice: &Notice,
        session: u64,
        generation: u64,
        channel: Option<(AndroidNoticeChannel, RoomScopedReadMarkerPosition)>,
    ) -> Self {
        let (tag, position) = channel.map_or((None, None), |(channel, position)| {
            let mut key = [0; 40];
            key[..8].copy_from_slice(&position.created_at_ms.to_be_bytes());
            key[8..].copy_from_slice(position.operation_id.as_bytes());
            (Some(channel.tag()), Some(crate::state::encode_id(&key)))
        });
        Self {
            session,
            generation,
            tag,
            position,
            navigation: notice.target.clone(),
        }
    }

    fn channel(&self) -> Result<Option<(AndroidNoticeChannel, RoomScopedReadMarkerPosition)>, ()> {
        match (&self.tag, &self.position) {
            (None, None) => Ok(None),
            (Some(tag), Some(position)) => {
                let channel = AndroidNoticeChannel::from_tag(tag).ok_or(())?;
                let decoded = data_encoding::HEXLOWER
                    .decode(position.as_bytes())
                    .map_err(|_| ())?;
                let key: [u8; 40] = decoded.try_into().map_err(|_| ())?;
                let (time, operation) = key.split_at(8);
                Ok(Some((
                    channel,
                    RoomScopedReadMarkerPosition::new(
                        u64::from_be_bytes(time.try_into().map_err(|_| ())?),
                        RoomOperationId::from_bytes(operation.try_into().map_err(|_| ())?),
                    ),
                )))
            }
            _ => Err(()),
        }
    }
}

type ReportedChannels = HashMap<(AccountId, RoomId, RoomChannelId), ReportedChannel>;

struct ReportedChannel {
    read_through: RoomScopedReadMarkerPosition,
    operations: HashSet<RoomOperationId>,
    // Ordered by the highest bit that differs from read_through in the fixed-width cursor.
    by_position: BTreeMap<u32, Vec<RoomScopedReadMarkerPosition>>,
}

impl Default for ReportedChannel {
    fn default() -> Self {
        Self {
            read_through: RoomScopedReadMarkerPosition::new(
                0,
                RoomOperationId::from_bytes([0; 32]),
            ),
            operations: HashSet::new(),
            by_position: BTreeMap::new(),
        }
    }
}

impl ReportedChannel {
    fn bucket(&self, position: RoomScopedReadMarkerPosition) -> u32 {
        const OPERATION_BITS: u32 = 256;
        let time_difference = self.read_through.created_at_ms ^ position.created_at_ms;
        if time_difference != 0 {
            return OPERATION_BITS + u64::BITS - time_difference.leading_zeros();
        }
        let mut bits = OPERATION_BITS;
        for (&read, &message) in self
            .read_through
            .operation_id
            .as_bytes()
            .iter()
            .zip(position.operation_id.as_bytes())
        {
            let difference = read ^ message;
            if difference != 0 {
                return bits - difference.leading_zeros();
            }
            bits -= u8::BITS;
        }
        0
    }

    fn record(&mut self, position: RoomScopedReadMarkerPosition) {
        if self.operations.insert(position.operation_id) {
            let bucket = self.bucket(position);
            self.by_position.entry(bucket).or_default().push(position);
        }
    }

    fn reconcile(&mut self, marker: RoomScopedReadMarkerPosition) {
        if marker <= self.read_through {
            return;
        }
        let boundary = self.bucket(marker);
        self.read_through = marker;
        let remaining = self.by_position.split_off(&boundary);
        let read = std::mem::replace(&mut self.by_position, remaining);
        for position in read.into_values().flatten() {
            self.operations.remove(&position.operation_id);
        }
        // Only the boundary bucket overlaps the marker. Its survivors move to lower buckets,
        // so each position is revisited at most once per bit over the entire suspension.
        if let Some(overlap) = self.by_position.remove(&boundary) {
            for position in overlap {
                if position <= marker {
                    self.operations.remove(&position.operation_id);
                } else {
                    let bucket = self.bucket(position);
                    self.by_position.entry(bucket).or_default().push(position);
                }
            }
        }
    }
}

/// The installed policy and the messages reported during the current background stay.
struct BackgroundNoticeSession {
    policy: Mutex<Option<Arc<Policy>>>,
    /// The suspension time in Unix milliseconds. Zero while the window is shown.
    since: AtomicU64,
    channels: Mutex<Option<ReportedChannels>>,
    #[cfg(test)]
    before_dispatch: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_lock_sample: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_reconcile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    before_handoff: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    receipt_at: Option<u64>,
}

static SESSION: BackgroundNoticeSession = BackgroundNoticeSession {
    policy: Mutex::new(None),
    since: AtomicU64::new(0),
    channels: Mutex::new(None),
    #[cfg(test)]
    before_dispatch: Mutex::new(None),
    #[cfg(test)]
    after_lock_sample: Mutex::new(None),
    #[cfg(test)]
    after_reconcile: Mutex::new(None),
    #[cfg(test)]
    before_handoff: Mutex::new(None),
    #[cfg(test)]
    receipt_at: None,
};
/// The newest message told of per conversation key, by the time it reached this device.
static TOLD: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
/// How many messages each conversation's notice tells of since the app went to the background:
/// a catch-up updates one notice per conversation ("3 new messages") instead of one each (m12).
static TOLD_COUNTS: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

/// Forgets the policy and every "told" mark: they belong to the account that
/// just ended, and the next account installs its own policy.
pub(crate) fn forget_process_state() {
    #[cfg(target_os = "android")]
    crate::android_background::forget_notice_session();
    let mut policy = SESSION.policy.lock_unpoisoned();
    let mut channels = SESSION.channels.lock_unpoisoned();
    *policy = None;
    *channels = None;
    SESSION.since.store(0, Ordering::Release);
    *TOLD.lock_unpoisoned() = None;
    *TOLD_COUNTS.lock_unpoisoned() = None;
}

#[cfg(test)]
pub(crate) fn poison_process_state_for_test() {
    SESSION.since.store(1, Ordering::Release);
    *TOLD.lock_unpoisoned() = Some(HashMap::new());
    *TOLD_COUNTS.lock_unpoisoned() = Some(HashMap::new());
}

#[cfg(test)]
pub(crate) fn process_state_is_empty_for_test() -> bool {
    SESSION.policy.lock_unpoisoned().is_none()
        && SESSION.since.load(Ordering::Acquire) == 0
        && SESSION.channels.lock_unpoisoned().is_none()
        && TOLD.lock_unpoisoned().is_none()
        && TOLD_COUNTS.lock_unpoisoned().is_none()
}

#[cfg(feature = "gui")]
/// The webview's snapshot of the rules (see the module doc); `null` forgets it, and nothing
/// notifies from here until the next one. Keep the local policy even if its wake interests
/// cannot be published yet so the webview can retry publication.
#[tauri::command]
pub fn set_background_notify_policy(
    state: crate::account_host::Active,
    policy: Option<Policy>,
) -> Result<(), String> {
    apply_background_notify_policy(&SESSION, &state, policy, |interests, allowed| {
        state.sibling_wake_interests(interests, allowed)
    })
}

#[cfg(feature = "gui")]
fn apply_background_notify_policy(
    session: &BackgroundNoticeSession,
    state: &crate::state::DesktopState,
    policy: Option<Policy>,
    publish: impl FnOnce(WakeInterests, bool) -> Result<(), String>,
) -> Result<(), String> {
    let policy = match policy {
        Some(policy) if !policy.bounded() => return Err("background_policy_too_large".to_owned()),
        Some(policy) if !state.background_policy_account_matches(&policy.account_id) => {
            return Err("account_mismatch".to_owned());
        }
        other => other,
    };
    let policy = {
        let mut installed = session.policy.lock_unpoisoned();
        if installed.as_deref() != policy.as_ref() {
            *installed = policy.map(Arc::new);
        }
        installed.clone()
    };
    let interests = policy.as_deref().map(wake_interests);
    let notifications_allowed = policy.as_deref().is_some_and(Policy::open);
    if let Some(interests) = interests {
        publish(interests, notifications_allowed)?;
    }
    Ok(())
}

/// What this device's sibling-woken notifications follow, mirrored into its account core.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WakeInterests {
    pub account_id: String,
    pub enabled: bool,
    /// All-messages Spaces; Rust expands their channels from native metadata.
    pub all_spaces: Vec<String>,
    /// Only explicit choices: muted channels, and All channels outside `all_spaces`.
    pub channels: Vec<(String, String, bool)>,
    /// Muted and "Nothing" Spaces and muted groups; they need no channel entries.
    pub muted: Vec<String>,
}

#[cfg(test)]
thread_local! {
    static MUTE_SELECTOR_VISITS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

fn channel_mute_selector(key: &str) -> Option<(&str, &str)> {
    #[cfg(test)]
    MUTE_SELECTOR_VISITS.with(|visits| visits.set(visits.get().map(|count| count + 1)));
    key.split_once('/')
}

pub(crate) fn wake_interests(policy: &Policy) -> WakeInterests {
    use std::collections::{BTreeMap, BTreeSet};
    let muted: BTreeSet<String> = policy
        .muted_spaces
        .iter()
        .cloned()
        .chain(
            policy
                .levels
                .iter()
                .filter(|(_, level)| **level == Level::Nothing)
                .map(|(room, _)| room.clone()),
        )
        .chain(
            policy
                .muted_chats
                .iter()
                .filter_map(|key| key.strip_prefix("group:").map(str::to_owned)),
        )
        .collect();
    let all_spaces: BTreeSet<String> = policy
        .levels
        .iter()
        .filter(|(room, level)| **level == Level::All && !muted.contains(*room))
        .map(|(room, _)| room.clone())
        .collect();
    let mut channels = BTreeMap::new();
    for key in &policy.muted_channels {
        if let Some((room, channel)) = channel_mute_selector(key)
            && !muted.contains(room)
        {
            channels.insert((room.to_owned(), channel.to_owned()), false);
        }
    }
    // Only groups with an implicit level need per-channel All overrides. Explicit All
    // spaces use all_spaces, and the selector map already indexes the channel mutes.
    if channel_events_open(policy) {
        for (room, space) in &policy.spaces {
            if !space.group || policy.levels.contains_key(room) || muted.contains(room) {
                continue;
            }
            for channel in space.channels.keys() {
                channels
                    .entry((room.clone(), channel.clone()))
                    .or_insert(true);
            }
        }
    }
    WakeInterests {
        account_id: policy.account_id.clone(),
        enabled: policy.open() && policy.message_wakes_enabled(),
        all_spaces: all_spaces.into_iter().collect(),
        channels: channels
            .into_iter()
            .map(|((room, channel), all)| (room, channel, all))
            .collect(),
        muted: muted.into_iter().collect(),
    }
}

fn policy() -> Option<Arc<Policy>> {
    SESSION.policy.lock_unpoisoned().clone()
}

/// The words of Android's `dataSync` notice for `count` running transfers.
pub(crate) struct TransferNotice {
    pub channel: String,
    pub title: String,
    pub body: String,
}

/// The Android transfer notice's wording; none until the webview pushed its policy.
pub(crate) fn transfer_notice(count: usize) -> Option<TransferNotice> {
    Some(transfer_notice_for(policy()?.as_ref(), count))
}

fn transfer_notice_for(policy: &Policy, count: usize) -> TransferNotice {
    let copy = &policy.copy;
    TransferNotice {
        channel: copy.transfer_channel.clone(),
        title: copy.transfer_title.clone(),
        body: render(&copy.transfer_body, &[("count", &count.to_string())]),
    }
}

/// The caller's name a call notice or call screen may show: only while the user's setting
/// shows content and the app is unlocked. A cold process has no policy until the webview
/// pushes one, so its call screens stay generic.
pub(crate) fn shown_caller<'p>(
    policy: Option<&'p Policy>,
    peer: &str,
    locked: bool,
) -> Option<&'p String> {
    policy
        .filter(|policy| policy.show_content && !locked)
        .and_then(|policy| policy.contacts.get(peer))
}

/// CallKit follows the same locked/content-hidden caller policy as native Android calls.
#[cfg(target_os = "ios")]
pub(crate) fn ios_caller(peer: &str, locked: bool) -> Option<String> {
    shown_caller(policy().as_deref(), peer, locked).cloned()
}

/// Whether the window is in the background now (Android pauses its webview there).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn in_background() -> bool {
    background_since().is_some()
}

/// A Yapp reminder may notify: notifications on, no Do Not Disturb, and its chat, channel and
/// Space not muted. A Space's level does not apply: the person asked for the reminder.
pub(crate) fn yapp_reminder_open(
    policy: &Policy,
    target: &crate::yapp_notify::ReminderTarget,
) -> bool {
    use crate::yapp_notify::ReminderTarget;
    if !policy.open() {
        return false;
    }
    match target {
        ReminderTarget::Direct {
            peer_account_id, ..
        } => !policy.chat_muted(&format!("dm:{peer_account_id}")),
        ReminderTarget::Channel {
            space_id,
            channel_id,
            ..
        } => {
            !policy.muted_spaces.iter().any(|muted| muted == space_id)
                && !policy
                    .muted_channels
                    .iter()
                    .any(|muted| muted.split_once('/') == Some((space_id, channel_id)))
                && !policy.chat_muted(&format!("group:{space_id}"))
        }
    }
}

/// The chat a Yapp reminder belongs to, as this device names it: the friend, the group, or
/// "Space › #channel"; the app's name when the device has none yet.
fn yapp_chat_name(policy: &Policy, target: &crate::yapp_notify::ReminderTarget) -> String {
    use crate::yapp_notify::ReminderTarget;
    match target {
        ReminderTarget::Direct {
            peer_account_id, ..
        } => policy
            .contacts
            .get(peer_account_id)
            .cloned()
            .unwrap_or_else(|| policy.copy.locked_title.clone()),
        ReminderTarget::Channel {
            space_id,
            channel_id,
            ..
        } => {
            let Some(space) = policy.spaces.get(space_id) else {
                return policy.copy.locked_title.clone();
            };
            match space.channels.get(channel_id) {
                Some(channel) if !space.group => render(
                    &policy.copy.channel_title,
                    &[("space", &space.name), ("channel", channel)],
                ),
                _ => space.name.clone(),
            }
        }
    }
}

/// A reminder's own words as one body: its title, then its text when it has one.
pub(crate) fn yapp_reminder_body(title: &str, body: &str) -> String {
    if body.is_empty() {
        title.to_owned()
    } else {
        format!("{title} — {body}")
    }
}

/// The tap target of a Yapp reminder, as `noticeTarget.ts` reads it (the conversation, plus
/// the Yapp to open there).
pub(crate) fn yapp_target(target: &crate::yapp_notify::ReminderTarget, instance: &str) -> String {
    let mut value = serde_json::to_value(target).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        object.insert("yapp".to_owned(), serde_json::Value::from(instance));
    }
    value.to_string()
}

/// The notices of `due` while the webview is paused: each fired reminder that may notify, then
/// at most one summary of the late ones. `chat_locked` names a locked chat's reminders, which
/// show the content-free notice; while the app is locked every notice is the locked one.
pub(crate) fn yapp_reminder_notices(
    policy: &Policy,
    due: &crate::yapp_notify::Due,
    app_locked: bool,
    entry_hidden: bool,
    chat_locked: impl Fn(&crate::yapp_notify::ReminderTarget) -> bool,
) -> Vec<Notice> {
    let copy = &policy.copy;
    let mut notices = Vec::new();
    for reminder in &due.fire {
        if !yapp_reminder_open(policy, &reminder.target) {
            continue;
        }
        let target = yapp_target(&reminder.target, &reminder.instance);
        notices.push(if app_locked {
            locked_notice(policy)
        } else if chat_locked(&reminder.target) {
            chat_locked_notice(policy, (!entry_hidden).then_some(target), 1)
        } else {
            Notice {
                title: render(
                    &copy.yapp_title,
                    &[
                        ("app", &reminder.app),
                        ("chat", &yapp_chat_name(policy, &reminder.target)),
                    ],
                ),
                // The Yapp's own words only where message text may show.
                body: if policy.show_content {
                    yapp_reminder_body(&reminder.title, &reminder.body)
                } else {
                    copy.yapp_hidden_body.clone()
                },
                target: Some(target),
            }
        });
    }
    let open: Vec<_> = due
        .missed
        .iter()
        .filter(|reminder| yapp_reminder_open(policy, &reminder.target))
        .cloned()
        .collect();
    if let Some(summary) = crate::yapp_notify::missed_summary(&open) {
        notices.push(if app_locked {
            locked_notice(policy)
        } else {
            let locked_chat = open.iter().any(|reminder| chat_locked(&reminder.target));
            Notice {
                title: copy.yapp_missed_title.clone(),
                body: render(
                    &copy.yapp_missed_body,
                    &[
                        ("count", &summary.count().to_string()),
                        // A locked chat's Yapp is not named.
                        (
                            "apps",
                            &if locked_chat {
                                String::new()
                            } else {
                                summary.apps().join(", ")
                            },
                        ),
                    ],
                ),
                target: if locked_chat && entry_hidden {
                    None
                } else {
                    summary.target_text()
                },
            }
        });
    }
    notices
}

/// Shows `due` natively while the webview is paused (`webxdc/reminders.rs`).
#[cfg(target_os = "android")]
pub(crate) fn tell_yapp_reminders(
    state: &crate::state::DesktopState,
    due: &crate::yapp_notify::Due,
) {
    let Some(generation) = crate::android_background::notice_generation(state) else {
        return;
    };
    let Some(account) = state.event_account_id() else {
        return;
    };
    let account = crate::state::encode_id(account.as_bytes());
    let Some(policy) = policy().filter(|policy| policy.account_id == account) else {
        tracing::info!("Yapp reminder: suppressed, no notification policy from the app");
        return;
    };
    let app_locked = state
        .app_lock_status()
        .map_or(true, |status| status.locked());
    let chat_locked = |target: &crate::yapp_notify::ReminderTarget| {
        let key = match target {
            crate::yapp_notify::ReminderTarget::Direct {
                peer_account_id, ..
            } => format!("dm:{peer_account_id}"),
            crate::yapp_notify::ReminderTarget::Channel { space_id, .. } => {
                format!("group:{space_id}")
            }
        };
        crate::state::parse_chat_key(&key).is_some_and(|target| state.chat_lock_is_locked(target))
    };
    for notice in yapp_reminder_notices(
        &policy,
        due,
        app_locked,
        state.chat_lock_entry_hidden(),
        chat_locked,
    ) {
        crate::android_background::notify(&account, &notice, generation, None);
    }
}

/// The window went to the background (`now_ms`) or came back (`None`).
pub(crate) fn set_background(now_ms: Option<u64>) {
    let mut channels = SESSION.channels.lock_unpoisoned();
    SESSION.since.store(now_ms.unwrap_or(0), Ordering::Release);
    *channels = None;
    // Each background stay starts its own counts; on screen the app shows what is unread.
    TOLD_COUNTS.lock_unpoisoned().take();
}

/// Adds `fresh` newly told messages to `key`'s count; the conversation's count so far.
fn count_told(key: &str, fresh: usize) -> u32 {
    let mut counts = TOLD_COUNTS.lock_unpoisoned();
    let counts = counts.get_or_insert_with(HashMap::new);
    if counts.len() >= MAX_REMEMBERED && !counts.contains_key(key) {
        counts.clear();
    }
    let count = counts.entry(key.to_owned()).or_default();
    *count = count.saturating_add(u32::try_from(fresh.max(1)).unwrap_or(u32::MAX));
    *count
}

/// `notice` as a summary of `count` messages: the count, with the newest text when it shows.
/// A locked notice and a single message stay as they are.
pub(crate) fn summarized(policy: &Policy, notice: Notice, count: u32) -> Notice {
    if count <= 1 || notice.target.is_none() {
        return notice;
    }
    let copy = &policy.copy;
    let count = count.to_string();
    let generic = notice.body == copy.new_message || notice.body == copy.new_mention;
    let body = if generic {
        render(&copy.new_messages, &[("count", &count)])
    } else {
        render(
            &copy.summary_body,
            &[("count", &count), ("text", &notice.body)],
        )
    };
    Notice { body, ..notice }
}

/// Since when the app is in the background; `None` while the webview decides.
fn background_since() -> Option<u64> {
    match SESSION.since.load(Ordering::Acquire) {
        0 => None,
        since => Some(since),
    }
}

/// The earliest time a message of `key` that reached this device then is still news: not before
/// the app went to the background, and after the last one told of. A subject is chosen only
/// among those, so traffic after a told mention never brings that mention back (D4-04).
fn news_from(key: &str, background_since_ms: u64) -> u64 {
    TOLD.lock_unpoisoned()
        .as_ref()
        .and_then(|told| told.get(key))
        .map_or(background_since_ms, |last| {
            background_since_ms.max(last.saturating_add(1))
        })
}

/// Whether the message of `key` that reached this device at `received_ms` is news: after the
/// app went to the background and after the last one told of. Marks it told when it is.
fn first_tell(key: &str, received_ms: u64, background_since_ms: u64) -> bool {
    let mut told = TOLD.lock_unpoisoned();
    let told = told.get_or_insert_with(HashMap::new);
    if received_ms < background_since_ms || told.get(key).is_some_and(|last| received_ms <= *last) {
        return false;
    }
    if told.len() >= MAX_REMEMBERED && !told.contains_key(key) {
        told.clear();
    }
    told.insert(key.to_owned(), received_ms);
    true
}

// -- The rules --

fn channel_events_open(policy: &Policy) -> bool {
    policy.open()
        && ["channelMessage", "mention", "reply", "roleMention"]
            .iter()
            .any(|kind| policy.event_enabled(kind))
}

/// The level a channel message is weighed at, or `None` when nothing of it can notify.
fn channel_level(policy: &Policy, space_id: &str, channel_id: &str) -> Option<Level> {
    if !channel_events_open(policy)
        || policy.muted_spaces.iter().any(|muted| muted == space_id)
        || policy
            .muted_channels
            .iter()
            .any(|muted| channel_mute_selector(muted) == Some((space_id, channel_id)))
    {
        return None;
    }
    let group = policy.spaces.get(space_id).is_some_and(|space| space.group);
    if group && policy.chat_muted(&format!("group:{space_id}")) {
        return None;
    }
    let level = policy.levels.get(space_id).copied().unwrap_or(if group {
        Level::All
    } else {
        Level::Mentions
    });
    (level != Level::Nothing).then_some(level)
}

fn level_admits(level: Level, mention: bool) -> bool {
    match level {
        Level::All => true,
        Level::Mentions => mention,
        Level::Nothing => false,
    }
}

/// Whether a DM or a call from `peer` can notify: not muted. Native admission stores DMs and
/// rings calls only from accepted contacts, so the policy's names never gate it: they are the
/// webview's snapshot, which misses a friend accepted on a sibling while it was paused (D4-05).
fn direct_open(policy: &Policy, peer: &str) -> bool {
    policy.open() && !policy.chat_muted(&format!("dm:{peer}"))
}

/// Classify only existing, locally decoded links. Parsing never dials their endpoint hints.
fn direct_event_kind(text: &str) -> &'static str {
    let valid = |candidate: &str| {
        hub_app::ScopedInviteLink::parse(candidate).is_ok()
            || hub_app::ScopedJoinLink::parse(candidate).is_ok()
    };
    for prefix in [
        hub_app::SCOPED_INVITE_LINK_PREFIX,
        hub_app::SCOPED_JOIN_LINK_PREFIX,
    ] {
        for (start, _) in text.match_indices(prefix).take(64) {
            if text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let body = start + prefix.len();
            let end = text[body..]
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .map_or(text.len(), |end| body + end);
            if valid(&text[start..end]) {
                return "spaceInvite";
            }
        }
    }
    for (start, _) in text.match_indices("yappers://spaces/join?").take(64) {
        let tail = &text[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '`' | '"'))
            .unwrap_or(tail.len());
        let candidate = tail[..end].trim_end_matches(['.', ',', ';', '!', '?', ')', ']', '}']);
        if let Ok(url) = url::Url::parse(candidate) {
            let pairs: Vec<_> = url.query_pairs().collect();
            if pairs.len() == 1 && pairs[0].0 == "link" && valid(&pairs[0].1) {
                return "spaceInvite";
            }
        }
    }
    "directMessage"
}

fn direct_message_open(policy: &Policy, peer: &str, text: &str) -> bool {
    direct_open(policy, peer) && policy.event_enabled(direct_event_kind(text))
}

// -- The words --

/// `template` with each `{key}` of `values` replaced, in one pass: a value is never read again
/// as a template.
fn render(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 64);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').and_then(|close| {
            let key = &after[..close];
            values
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (close, *value))
        }) {
            Some((close, value)) => {
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `text` on one line, cut at [`MAX_NOTICE_BODY`] characters with an ellipsis.
fn excerpt(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX_NOTICE_BODY {
        return line;
    }
    let cut: String = line.chars().take(MAX_NOTICE_BODY - 1).collect();
    format!("{}\u{2026}", cut.trim_end())
}

fn locked_notice(policy: &Policy) -> Notice {
    Notice {
        title: policy.copy.locked_title.clone(),
        body: policy.copy.locked_body.clone(),
        target: None,
    }
}

/// #173: the fixed notice a chat-locked conversation shows, whatever the session's state. `target`
/// is kept only when the Locked chats entry is visible, so a hidden entry leaves nothing to open.
pub(crate) fn chat_locked_notice(policy: &Policy, target: Option<String>, count: u32) -> Notice {
    Notice {
        title: policy.copy.locked_title.clone(),
        body: if count <= 1 {
            policy.copy.notice_one.clone()
        } else {
            render(&policy.copy.notice_many, &[("count", &count.to_string())])
        },
        target,
    }
}

fn direct_target(peer: &str) -> String {
    serde_json::json!({ "kind": "direct", "peerAccountId": peer }).to_string()
}

pub(crate) fn direct_notice(policy: &Policy, peer: &str, text: &str, locked: bool) -> Notice {
    if locked {
        return locked_notice(policy);
    }
    let text = if policy.show_content {
        excerpt(text)
    } else {
        String::new()
    };
    Notice {
        // A friend the webview has no name for yet is told of under the app's name.
        title: policy
            .contacts
            .get(peer)
            .cloned()
            .unwrap_or_else(|| policy.copy.locked_title.clone()),
        body: if text.is_empty() {
            policy.copy.new_message.clone()
        } else {
            text
        },
        target: Some(direct_target(peer)),
    }
}

pub(crate) struct ChannelMessage<'a> {
    pub sender: Option<&'a str>,
    pub text: &'a str,
    pub mention: bool,
}

pub(crate) fn channel_notice(
    policy: &Policy,
    space_id: &str,
    channel_id: &str,
    message: &ChannelMessage<'_>,
    locked: bool,
) -> Notice {
    if locked {
        return locked_notice(policy);
    }
    let copy = &policy.copy;
    let space = policy.spaces.get(space_id);
    let channel_name = space
        .and_then(|space| space.channels.get(channel_id))
        .map_or("", String::as_str);
    let title = match space.filter(|space| !space.name.trim().is_empty()) {
        // A group chat is named by itself, as the webview's `channelNotice` is given it; so is a
        // Space whose channel the device has no name for yet.
        Some(space) if space.group || channel_name.is_empty() => space.name.clone(),
        None if channel_name.is_empty() => copy.locked_title.clone(),
        Some(space) => render(
            &copy.channel_title,
            &[("space", &space.name), ("channel", channel_name)],
        ),
        None => render(&copy.channel_only_title, &[("channel", channel_name)]),
    };
    let text = if policy.show_content {
        excerpt(message.text)
    } else {
        String::new()
    };
    let body = match message
        .sender
        .map(str::trim)
        .filter(|sender| !sender.is_empty())
    {
        _ if text.is_empty() => {
            if message.mention {
                copy.new_mention.clone()
            } else {
                copy.new_message.clone()
            }
        }
        None => text,
        Some(sender) => render(
            if message.mention {
                &copy.mention_body
            } else {
                &copy.channel_body
            },
            &[("sender", sender), ("text", &text)],
        ),
    };
    Notice {
        title,
        body,
        target: Some(
            serde_json::json!({ "kind": "channel", "spaceId": space_id, "channelId": channel_id })
                .to_string(),
        ),
    }
}

/// docs/design/threads.md: a new message of a thread the reader follows, or
/// one mentioning it, as the channel's notice says it, opening that thread.
pub(crate) fn thread_notice(
    policy: &Policy,
    space_id: &str,
    channel_id: &str,
    thread: &str,
    message: &ChannelMessage<'_>,
    locked: bool,
) -> Notice {
    let mut notice = channel_notice(policy, space_id, channel_id, message, locked);
    if notice.target.is_some() {
        notice.target = Some(
            serde_json::json!({
                "kind": "channel",
                "spaceId": space_id,
                "channelId": channel_id,
                "thread": thread,
            })
            .to_string(),
        );
    }
    notice
}

/// Whether a thread activity at `level` notifies: every followed thread's
/// message under "all", only a mention under "mentions".
pub(crate) fn thread_level_admits(level: Level, mention: bool) -> bool {
    level_admits(level, mention)
}

pub(crate) fn call_notice(policy: &Policy, peer: &str, locked: bool, video: bool) -> Notice {
    let copy = &policy.copy;
    let name = shown_caller(Some(policy), peer, locked);
    let (title, hidden) = if video {
        (&copy.call_video_title, &copy.call_video_title_hidden)
    } else {
        (&copy.call_title, &copy.call_title_hidden)
    };
    Notice {
        title: name.map_or_else(
            || hidden.clone(),
            |name| {
                if video {
                    // Keep the kind visible within Android's 120 UTF-16-unit title bound.
                    let short: String = name.chars().take(40).collect();
                    render(title, &[("name", &short)])
                } else {
                    render(title, &[("name", name)])
                }
            },
        ),
        body: copy.call_body.clone(),
        target: (!locked).then(|| direct_target(peer)),
    }
}

// -- Mentions (`mentions.ts`) --

use hub_app::sibling_wake::mentions_name;

fn mentions_any(text: &str, names: &[String]) -> bool {
    names.iter().any(|name| mentions_name(text, name))
}

/// Native notification facts from one admitted channel message.
struct ChannelNoticeView<'a> {
    author: AccountId,
    blocked_author: bool,
    /// The content is available here (not pending, deleted or malformed).
    available: bool,
    text: &'a str,
    references: &'a [ScopedTextReference],
    /// The channel's creation position, shared with the synchronized read marker.
    position: RoomScopedReadMarkerPosition,
    /// When it was received here, else when it was written.
    received_at_ms: u64,
    newcomer: bool,
    role_eligible: bool,
    plain_role_mention: bool,
    /// An admitted mention or a reply to one of the reader's own messages.
    mentions_reader: bool,
}

impl<'a> ChannelNoticeView<'a> {
    fn from_message(message: &'a ScopedMessageView, account: AccountId) -> Self {
        let (available, text) = match &message.content {
            ScopedMessageContent::Available { text, .. } => {
                (true, text.as_deref().unwrap_or_default())
            }
            _ => (false, ""),
        };
        let reply_mentions_reader = message.reply_to.as_ref().is_some_and(|reply| {
            matches!(
                &reply.state,
                ScopedReplyState::Available {
                    mentions_reader: true,
                    ..
                } | ScopedReplyState::Deleted {
                    mentions_reader: true,
                    ..
                }
            )
        });
        let member_mention = message.references.iter().any(|reference| {
            matches!(&reference.target, ScopedTextReferenceTarget::Member { account_id, .. } if *account_id == account)
        });
        Self {
            author: message.author_account_id,
            blocked_author: message.blocked_author,
            available,
            text,
            references: &message.references,
            position: RoomScopedReadMarkerPosition::new(
                message.created_at_ms,
                message.create_operation_id,
            ),
            received_at_ms: message.received_at_ms.unwrap_or(message.created_at_ms),
            newcomer: message.newcomer,
            role_eligible: message.review.is_none(),
            // With no reference spans, the governance projection already matched
            // assigned names against precisely the unreferenced text.
            plain_role_mention: message.references.is_empty() && message.role_mention,
            mentions_reader: reply_mentions_reader || member_mention,
        }
    }

    fn mentions(&self, own_names: &[String], roles: &NoticeRoles) -> bool {
        if self.newcomer {
            return false;
        }
        if self.mentions_reader
            || self.role_eligible && (self.plain_role_mention || self.references.iter().any(|reference| {
                matches!(&reference.target, ScopedTextReferenceTarget::Role { role_id } if roles.ids.contains(role_id))
            }))
        {
            return true;
        }
        self.any_unreferenced_text(|text| {
            mentions_any(text, own_names)
                || (self.role_eligible
                    && !self.references.is_empty()
                    && mentions_any(text, &roles.names))
        })
    }

    fn any_unreferenced_text(&self, matches: impl Fn(&str) -> bool) -> bool {
        let mut end = 0;
        for reference in self.references {
            if self.text.get(end..reference.start).is_some_and(&matches) {
                return true;
            }
            end = end.max(reference.end);
        }
        self.text.get(end..).is_some_and(matches)
    }

    fn eligible(&self, account: AccountId, since: u64) -> bool {
        self.author != account
            && !self.blocked_author
            && self.available
            && self.received_at_ms >= since
    }
}

#[derive(Default)]
struct NoticeRoles {
    ids: HashSet<RoomOperationId>,
    names: Vec<String>,
}

#[cfg(test)]
thread_local! {
    static NOTICE_ROLE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl NoticeRoles {
    fn read(
        state: &crate::state::DesktopState,
        room: RoomId,
        account: AccountId,
        views: &[&ChannelNoticeView<'_>],
    ) -> Self {
        let eligible = || {
            views
                .iter()
                .filter(|view| view.role_eligible && !view.newcomer && !view.references.is_empty())
        };
        let plain = eligible().any(|view| view.any_unreferenced_text(|text| text.contains('@')));
        if !plain
            && !eligible().any(|view| {
                view.references.iter().any(|reference| {
                    matches!(reference.target, ScopedTextReferenceTarget::Role { .. })
                })
            })
        {
            return Self::default();
        }
        hub_app::run_store_work(|| {
            let scoped = state.app().scoped_rooms();
            let ids: HashSet<_> = scoped
                .space_members_by_id(room, &[account])
                .unwrap_or_default()
                .into_iter()
                .flat_map(|member| member.role_ids)
                .collect();
            let names = if plain && !ids.is_empty() {
                let roles = scoped.space_roles(room).unwrap_or_default();
                #[cfg(test)]
                NOTICE_ROLE_READS.with(|reads| reads.set(reads.get() + roles.len()));
                roles
                    .into_iter()
                    .filter(|role| ids.contains(&role.role_id))
                    .map(|role| role.name.as_str().to_owned())
                    .collect()
            } else {
                Vec::new()
            };
            Self { ids, names }
        })
    }
}

type ChannelCandidate<'m, 'a> = (&'m ChannelNoticeView<'a>, bool);

fn channel_candidates<'m, 'a>(
    messages: impl Iterator<Item = &'m ChannelNoticeView<'a>>,
    own_names: &[String],
    roles: &NoticeRoles,
) -> Vec<ChannelCandidate<'m, 'a>> {
    messages
        .map(|message| (message, message.mentions(own_names, roles)))
        .collect()
}

fn channel_subject<'m, 'a>(fresh: &[ChannelCandidate<'m, 'a>]) -> Option<ChannelCandidate<'m, 'a>> {
    fresh
        .iter()
        .copied()
        .find(|(_, mention)| *mention)
        .or_else(|| {
            fresh
                .iter()
                .copied()
                .max_by_key(|(message, _)| (message.received_at_ms, message.position))
        })
}

/// Whether the app is locked; a failed read counts as locked.
fn locked(state: &crate::state::DesktopState) -> bool {
    state
        .app_lock_status()
        .map_or(true, |status| status.locked())
}

async fn channel_message(
    session: &BackgroundNoticeSession,
    state: &crate::state::DesktopState,
    account_id: AccountId,
    room_id: RoomId,
    channel_id: RoomChannelId,
    since: u64,
    post: impl FnOnce(&str, &Notice, RoomScopedReadMarkerPosition) + Send,
) {
    use crate::state::encode_id;

    let account = encode_id(account_id.as_bytes());
    let space = encode_id(room_id.as_bytes());
    let channel = encode_id(channel_id.as_bytes());
    let Some(policy) = session
        .policy
        .lock_unpoisoned()
        .clone()
        .filter(|policy| policy.account_id == account)
    else {
        return;
    };
    if channel_level(&policy, &space, &channel).is_none() {
        return;
    }
    let key = (account_id, room_id, channel_id);
    let _ = state
        .with_background_channel_page(
            account_id,
            room_id,
            channel_id,
            PAGE_MESSAGES,
            |page, read_marker| {
                let views: Vec<_> = page
                    .messages
                    .iter()
                    .map(|message| ChannelNoticeView::from_message(message, account_id))
                    .collect();
                #[cfg(test)]
                let views = match session.receipt_at {
                    Some(at) => views
                        .into_iter()
                        .map(|mut view| {
                            view.received_at_ms = at;
                            view
                        })
                        .collect(),
                    None => views,
                };
                #[cfg(test)]
                {
                    let pause = session.before_dispatch.lock_unpoisoned().take();
                    if let Some(pause) = pause {
                        pause();
                    }
                }
                let active_policy = session.policy.lock_unpoisoned();
                let Some(active) = active_policy
                    .as_ref()
                    .filter(|active| active.account_id == account)
                else {
                    return Ok(());
                };
                let level = channel_level(active, &space, &channel);
                let target = ChatLockTarget::room(room_id);
                let was_chat_locked = state.chat_lock_is_locked(target);
                let was_app_locked = locked(state);
                let was_hidden = was_chat_locked && state.chat_lock_entry_hidden();
                #[cfg(test)]
                run_notice_test_pause(&session.after_lock_sample);
                let mut channels = session.channels.lock_unpoisoned();
                if session.since.load(Ordering::Acquire) != since {
                    return Ok(());
                }
                // Sibling adoption can commit while the page or policy is being prepared.
                // Read it at the point where this pass reconciles and records its subject.
                let marker = read_marker()?;
                if let Some((reported, marker)) = channels
                    .as_mut()
                    .and_then(|channels| channels.get_mut(&key))
                    .zip(marker)
                {
                    reported.reconcile(marker);
                }
                #[cfg(test)]
                run_notice_test_pause(&session.after_reconcile);
                let Some(level) = level else {
                    return Ok(());
                };
                let reported = channels.as_ref().and_then(|channels| channels.get(&key));
                let fresh: Vec<_> = views
                    .iter()
                    .filter(|message| {
                        message.eligible(account_id, since)
                            && marker.is_none_or(|marker| message.position > marker)
                            && reported.is_none_or(|reported| {
                                message.position > reported.read_through
                                    && !reported.operations.contains(&message.position.operation_id)
                            })
                    })
                    .collect();
                if fresh.is_empty() {
                    return Ok(());
                }
                let roles = NoticeRoles::read(state, room_id, account_id, &fresh);
                let mut candidates =
                    channel_candidates(fresh.into_iter(), &active.own_names, &roles);
                candidates.retain(|(_, mention)| level_admits(level, *mention));
                let Some((subject, mention)) = channel_subject(&candidates) else {
                    return Ok(());
                };
                #[cfg(test)]
                run_notice_test_pause(&session.before_handoff);
                // A read can commit while the previous marker's positions are being retired.
                // Leave these candidates unreported and let that read's invalidation recheck.
                if read_marker()? != marker {
                    return Ok(());
                }
                // Keep the subject as facts until handoff. A lock observed during this pass
                // requires generic copy even when the page was originally opened unlocked.
                let chat_locked = state.chat_lock_is_locked(target) || was_chat_locked;
                let app_locked = locked(state) || was_app_locked;
                let hidden = was_hidden || (chat_locked && state.chat_lock_entry_hidden());
                let reported = channels
                    .get_or_insert_with(HashMap::new)
                    .entry(key)
                    .or_default();
                for (message, _) in candidates {
                    reported.record(message.position);
                }
                let count = u32::try_from(reported.operations.len()).unwrap_or(u32::MAX);
                let notice = if chat_locked {
                    let target = (!app_locked && !hidden).then(|| {
                    serde_json::json!({ "kind": "channel", "spaceId": space, "channelId": channel })
                        .to_string()
                });
                    chat_locked_notice(active, target, count)
                } else {
                    let author = encode_id(subject.author.as_bytes());
                    let message = ChannelMessage {
                        sender: active.contacts.get(&author).map(String::as_str),
                        text: subject.text,
                        mention,
                    };
                    summarized(
                        active,
                        channel_notice(active, &space, &channel, &message, app_locked),
                        count,
                    )
                };
                tracing::info!(mention, count, "background notice: channel message posted");
                post(&account, &notice, subject.position);
                Ok(())
            },
        )
        .await;
}

#[cfg(test)]
fn run_notice_test_pause(slot: &Mutex<Option<Box<dyn FnOnce() + Send>>>) {
    let pause = slot.lock_unpoisoned().take();
    if let Some(pause) = pause {
        pause();
    }
}

// -- The watcher (Android) --

#[cfg(target_os = "android")]
pub(crate) use watcher::spawn;

#[cfg(target_os = "android")]
mod watcher {
    use hub_app::{DmCallDirection, DmCallPhase, StateInvalidationScope};
    use tokio::sync::broadcast::error::RecvError;

    use super::{
        AndroidNoticeChannel, ChannelMessage, SESSION, call_notice, channel_level, channel_message,
        chat_locked_notice, count_told, direct_message_open, direct_notice, direct_open,
        direct_target, first_tell, locked, news_from, policy, shown_caller, summarized,
        thread_level_admits, thread_notice,
    };
    use crate::{
        android_background,
        state::{DesktopState, encode_id},
    };

    /// Follows the events of the module doc for as long as the state lives.
    pub(crate) fn spawn(runtime: &std::sync::Arc<crate::account_host::AccountRuntime>) {
        let state = std::sync::Arc::clone(runtime.state());
        android_background::start_notice_session(&state);
        let mut invalidations = state.subscribe_state_invalidations();
        let mut calls = state.subscribe_dm_call();
        // The Lock setting the lock-screen call screen reads; Rust holds the truth.
        android_background::mirror_calls_require_unlock(state.lock_calls_require_unlock());
        runtime.spawn("background-notify", async move {
            let mut ringing: Option<String> = None;
            let mut current: Option<String> = None;
            loop {
                tokio::select! {
                    received = invalidations.recv() => match received {
                        Ok(invalidation) => {
                            let Some(since) = super::background_since() else { continue };
                            let account = encode_id(invalidation.account_id.as_bytes());
                            for scope in invalidation.scopes.as_slice() {
                                match scope {
                                    StateInvalidationScope::Conversation { peer_account_id } => {
                                        let peer = encode_id(peer_account_id.as_bytes());
                                        direct(&state, &account, &peer, since).await;
                                    }
                                    StateInvalidationScope::SpaceChannel { room_id, channel_id } => {
                                        if let Some(generation) = android_background::notice_generation(&state) {
                                            let key = AndroidNoticeChannel { room: *room_id, channel: *channel_id };
                                            channel_message(
                                                &SESSION, &state, invalidation.account_id, *room_id, *channel_id,
                                                since, |account, notice, position| {
                                                    android_background::notify(account, notice, generation, Some((key, position)));
                                                },
                                            ).await;
                                        }
                                    }
                                    StateInvalidationScope::SpaceThreadActivity {
                                        room_id,
                                        channel_id,
                                        thread,
                                        mention,
                                    } => {
                                        let space = encode_id(room_id.as_bytes());
                                        let channel = encode_id(channel_id.as_bytes());
                                        let thread = encode_id(thread.as_bytes());
                                        thread_message(&state, &account, &space, &channel, &thread, *mention, since).await;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => return,
                    },
                    changed = calls.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        let view = *calls.borrow_and_update();
                        let now = view.map(|view| encode_id(view.call_id.as_bytes()));
                        if now != current {
                            if let Some(ended) = current.take() {
                                android_background::call_ended(ended);
                            }
                            current = now;
                        }
                        let ring = view.filter(|view| {
                            view.direction == DmCallDirection::Incoming
                                && view.phase == DmCallPhase::Ringing
                        });
                        let call = ring.map(|view| encode_id(view.call_id.as_bytes()));
                        if call == ringing {
                            continue;
                        }
                        if let Some(ended) = ringing.take() {
                            android_background::cancel_ring(ended);
                        }
                        if let (Some(view), Some(call)) = (ring, call) {
                            let peer = encode_id(view.peer_account_id.as_bytes());
                            if ring_call(&state, &peer, &call, view.video) {
                                ringing = Some(call);
                            }
                        }
                    }
                }
            }
        });
    }

    async fn direct(state: &DesktopState, account: &str, peer: &str, since: u64) {
        let Some(generation) = android_background::notice_generation(state) else {
            return;
        };
        // Never a text or an id in the log (m12).
        let Some(policy) = policy().filter(|policy| policy.account_id == account) else {
            tracing::info!("background notice: suppressed, no notification policy from the app");
            return;
        };
        if !direct_open(&policy, peer) {
            tracing::info!("background notice: suppressed by notification settings");
            return;
        }
        let Ok(page) = state.conversation_page(peer.to_owned(), None).await else {
            return;
        };
        let Some((admitted, text)) = page.newest_unread_incoming() else {
            return;
        };
        if !direct_message_open(&policy, peer, text) {
            tracing::info!("background notice: suppressed by notification settings");
            return;
        }
        let key = format!("dm:{peer}");
        let fresh = page.unread_incoming_since(news_from(&key, since));
        if !first_tell(&key, admitted, since) {
            tracing::debug!("background notice: already told");
            return;
        }
        let count = count_told(&key, fresh);
        tracing::info!(count, "background notice: direct message posted");
        let app_locked = locked(state);
        let chat_locked = crate::state::parse_chat_key(&format!("dm:{peer}"))
            .is_some_and(|target| state.chat_lock_is_locked(target));
        let notice = if chat_locked {
            chat_locked_notice(
                &policy,
                (!app_locked && !state.chat_lock_entry_hidden()).then(|| direct_target(peer)),
                count,
            )
        } else {
            direct_notice(&policy, peer, text, app_locked)
        };
        android_background::notify(
            account,
            &summarized(&policy, notice, count),
            generation,
            None,
        );
    }

    /// docs/design/threads.md: a new message of a followed thread, or one
    /// mentioning the reader, while in the background: the channel's level,
    /// mutes and locks decide, its text is the thread's last message, told
    /// once.
    async fn thread_message(
        state: &DesktopState,
        account: &str,
        space: &str,
        channel: &str,
        thread: &str,
        mention: bool,
        since: u64,
    ) {
        let Some(generation) = android_background::notice_generation(state) else {
            return;
        };
        let Some(policy) = policy().filter(|policy| policy.account_id == account) else {
            return;
        };
        let Some(level) = channel_level(&policy, space, channel) else {
            return;
        };
        if !thread_level_admits(level, mention) {
            return;
        }
        let chat_locked = crate::state::parse_chat_key(&format!("group:{space}"))
            .is_some_and(|target| state.chat_lock_is_locked(target));
        let Ok(Some(summary)) = state
            .scoped_thread_summary(space.to_owned(), channel.to_owned(), thread.to_owned())
            .await
        else {
            return;
        };
        let Some((author, preview, created_at_ms)) = summary.notice_parts() else {
            return;
        };
        let key = format!("{space}/{thread}");
        if author == account || !first_tell(&key, created_at_ms, since) {
            return;
        }
        let count = count_told(&key, 1);
        let app_locked = locked(state);
        let notice = if chat_locked {
            let target = (!app_locked && !state.chat_lock_entry_hidden()).then(|| {
                serde_json::json!({
                    "kind": "channel",
                    "spaceId": space,
                    "channelId": channel,
                    "thread": thread,
                })
                .to_string()
            });
            chat_locked_notice(&policy, target, count)
        } else {
            let message = ChannelMessage {
                sender: policy.contacts.get(author).map(String::as_str),
                text: preview.unwrap_or_default(),
                mention,
            };
            thread_notice(&policy, space, channel, thread, &message, app_locked)
        };
        tracing::info!(mention, count, "background notice: thread message posted");
        android_background::notify(
            account,
            &summarized(&policy, notice, count),
            generation,
            None,
        );
    }

    /// Rings for an incoming DM call while in the background; whether it rang.
    fn ring_call(state: &DesktopState, peer: &str, call: &str, video: bool) -> bool {
        if super::background_since().is_none() {
            return false;
        }
        let Some(policy) = policy() else {
            return false;
        };
        if !direct_open(&policy, peer) {
            return false;
        }
        let locked = locked(state);
        let notice = call_notice(&policy, peer, locked, video);
        // The same rule as the title: a name only while content shows and the app is unlocked.
        let caller = shown_caller(Some(&*policy), peer, locked).map(String::as_str);
        android_background::ring(
            &policy.account_id,
            call,
            &notice,
            caller,
            video,
            &policy.copy.call_video_title_hidden,
        );
        true
    }
}

#[cfg(test)]
#[path = "background_notify_tests.rs"]
mod tests;
